//! The window: header, Today, Reports and Settings views.

use std::{
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, Sender},
    time::{Duration, Instant},
};

use anyhow::{anyhow, Result};
use chrono::{Days, Local, NaiveDate, TimeZone};
use eframe::egui::{self, Color32, RichText, ViewportCommand};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::{
    core::BOOL,
    Win32::{
        Foundation::HWND,
        Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CLOAK},
    },
};

use crate::{
    cleanup::{self, Folders},
    config::Config,
    db::{AudioRow, DayStats, ReportRow, SessionRow},
    export::CsvStyle,
    report::{self, AppEntry, Period},
    startup::{self, Startup},
    tracker::{lock, SharedEngine},
    tray::{self, Tray, TrayCommand},
};

const REFRESH_INTERVAL: Duration = Duration::from_secs(1);
const ACTIVE_COLOR: Color32 = Color32::from_rgb(40, 160, 80);
const WARNING_COLOR: Color32 = Color32::from_rgb(200, 130, 0);

/// Locations of the files the window reads and writes.
#[derive(Clone)]
pub struct Paths {
    pub config: PathBuf,
    pub reports: PathBuf,
    pub exports: PathBuf,
}

/// Choices for deleting old history, in days.
const KEEP_CHOICES: [(u64, &str); 4] = [
    (30, "30 days"),
    (90, "3 months"),
    (180, "6 months"),
    (365, "1 year"),
];

/// A deletion waiting for the user to confirm it.
#[derive(Clone, Copy)]
struct PendingDelete {
    before: NaiveDate,
    days: usize,
    files: bool,
}

/// Editable copy of the settings shown in the Settings view.
pub struct SettingsForm {
    pub afk_minutes: f64,
    pub merge_gap_secs: u64,
    pub blacklist: String,
    pub afk_exempt: String,
}

fn lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

impl SettingsForm {
    pub fn from_config(config: &Config) -> Self {
        Self {
            afk_minutes: config.afk_timeout_secs as f64 / 60.0,
            merge_gap_secs: config.session_merge_gap_secs,
            blacklist: config.blacklist.join("\n"),
            afk_exempt: config.afk_exempt.join("\n"),
        }
    }

    pub fn apply(&self, base: &Config) -> Config {
        Config {
            afk_timeout_secs: (self.afk_minutes * 60.0).round().max(1.0) as u64,
            session_merge_gap_secs: self.merge_gap_secs,
            blacklist: lines(&self.blacklist),
            afk_exempt: lines(&self.afk_exempt),
            aliases: base.aliases.clone(),
            browsers: base.browsers.clone(),
            browser_rules: base.browser_rules.clone(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Today,
    Reports,
    Settings,
}

struct Status {
    text: String,
    is_error: bool,
}

struct TodayRow {
    app: AppEntry,
    last_interval: String,
}

struct TodayView {
    active_secs: i64,
    stats: DayStats,
    rows: Vec<TodayRow>,
    background_audio: Option<String>,
}

fn clock(timestamp: i64) -> String {
    Local
        .timestamp_opt(timestamp, 0)
        .earliest()
        .map(|time| time.format("%H:%M").to_string())
        .unwrap_or_default()
}

fn today_view(
    config: &Config,
    sessions: &[SessionRow],
    stats: DayStats,
    audio: &[AudioRow],
) -> TodayView {
    let rows: Vec<TodayRow> = report::rank_apps(config, sessions)
        .into_iter()
        .map(|app| {
            let last_interval = sessions
                .iter()
                .filter(|session| app.covers(session))
                .max_by_key(|session| session.end_at)
                .map(|session| format!("{} - {}", clock(session.start_at), clock(session.end_at)))
                .unwrap_or_default();
            TodayRow { app, last_interval }
        })
        .collect();
    TodayView {
        active_secs: rows.iter().map(|row| row.app.total_secs).sum(),
        stats,
        rows,
        background_audio: audio_line(config, audio),
    }
}

fn audio_line(config: &Config, audio: &[AudioRow]) -> Option<String> {
    let programs: Vec<String> = report::rank_audio(config, audio)
        .into_iter()
        .map(|entry| format!("{} {}", entry.display_name, entry.total))
        .collect();
    (!programs.is_empty()).then(|| format!("Background audio: {}", programs.join(", ")))
}

/// The full path, so that an `explorer.exe` lying next to ChronoLog is never run instead.
fn explorer_path() -> PathBuf {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    PathBuf::from(windows).join("explorer.exe")
}

/// Hides a window from the screen and the taskbar even while it counts as shown.
fn set_cloaked(window: HWND, cloaked: bool) -> windows::core::Result<()> {
    let value = BOOL::from(cloaked);
    // SAFETY: `value` is a BOOL, as this attribute expects.
    unsafe {
        DwmSetWindowAttribute(
            window,
            DWMWA_CLOAK,
            (&raw const value).cast(),
            size_of::<BOOL>() as u32,
        )
    }
}

fn native_window(creation: &eframe::CreationContext<'_>) -> Option<HWND> {
    match creation.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(HWND(handle.hwnd.get() as *mut _)),
        _ => None,
    }
}

pub struct ChronoApp {
    engine: SharedEngine,
    paths: Paths,
    commands: Receiver<TrayCommand>,
    tray: Option<Tray>,
    quitting: bool,
    /// Set until the first frame of a `--minimized` start has been hidden.
    hide_window: bool,
    /// The window while it is cloaked, from a `--minimized` start until it is first opened.
    cloaked: Option<HWND>,
    tab: Tab,
    status: Option<Status>,
    today: Option<(Instant, TodayView)>,
    reports: Vec<ReportRow>,
    keep_days: u64,
    pending_delete: Option<PendingDelete>,
    past_day: NaiveDate,
    past_week: NaiveDate,
    settings: SettingsForm,
    startup: Option<(Instant, Result<Startup, String>)>,
}

impl ChronoApp {
    fn new(
        context: &egui::Context,
        engine: SharedEngine,
        paths: Paths,
        sender: Sender<TrayCommand>,
        commands: Receiver<TrayCommand>,
    ) -> Self {
        let (tray, status) = match Tray::new(sender, context.clone()) {
            Ok(tray) => (Some(tray), None),
            Err(error) => {
                let text = format!("No tray icon, so closing the window will quit: {error:#}");
                (
                    None,
                    Some(Status {
                        text,
                        is_error: true,
                    }),
                )
            }
        };
        let settings = SettingsForm::from_config(lock(&engine).config());
        let today = Local::now().date_naive();
        Self {
            engine,
            paths,
            commands,
            tray,
            quitting: false,
            hide_window: false,
            cloaked: None,
            tab: Tab::Today,
            status,
            today: None,
            reports: Vec::new(),
            keep_days: 365,
            pending_delete: None,
            past_day: today,
            past_week: today,
            settings,
            startup: None,
        }
    }

    /// Starts in the tray without the window ever appearing.
    ///
    /// eframe always shows the window after painting the first frame, whatever the viewport
    /// asks for, so it is cloaked for that frame and hidden right after it.
    fn start_hidden(&mut self, window: Option<HWND>) {
        // Without a tray icon there would be no way to open the window.
        if self.tray.is_some() {
            self.hide_window = true;
            self.cloaked = window.filter(|&window| set_cloaked(window, true).is_ok());
        }
    }

    fn show_window(&mut self, context: &egui::Context) {
        if let Some(window) = self.cloaked.take() {
            let result = set_cloaked(window, false);
            if let Err(error) = result {
                self.report_result::<()>(Err(error.into()), |()| String::new());
            }
        }
        context.send_viewport_cmd(ViewportCommand::Visible(true));
        context.send_viewport_cmd(ViewportCommand::Minimized(false));
        context.send_viewport_cmd(ViewportCommand::Focus);
    }

    fn report_result<T>(&mut self, result: Result<T>, success: impl FnOnce(T) -> String) {
        self.status = Some(match result {
            Ok(value) => Status {
                text: success(value),
                is_error: false,
            },
            Err(error) => Status {
                text: format!("{error:#}"),
                is_error: true,
            },
        });
    }

    fn toggle_pause(&mut self) {
        let result = {
            let mut engine = lock(&self.engine);
            let paused = !engine.is_paused();
            engine.set_paused(paused)
        };
        if let Err(error) = result {
            self.report_result::<()>(Err(error), |()| String::new());
        }
        self.today = None;
    }

    fn generate(&mut self, period: Period) {
        let result = lock(&self.engine).generate_report(&self.paths.reports, period, Local::now());
        self.report_result(result, |report| {
            format!("Created {} and {}", report.md_file, report.json_file)
        });
        self.load_reports();
    }

    /// Exports CSV files and opens the folder they are in.
    fn export(&mut self, period: Option<Period>) {
        let result = lock(&self.engine).export_csv(&self.paths.exports, period, CsvStyle::system());
        let folder = result.as_ref().ok().cloned();
        self.report_result(result, |folder| {
            format!("Exported CSV files to {}", folder.display())
        });
        if let Some(folder) = folder {
            self.open_folder(&folder);
        }
    }

    fn run_action(&mut self, period: Period, action: PeriodAction) {
        match action {
            PeriodAction::Report => self.generate(period),
            PeriodAction::Csv => self.export(Some(period)),
        }
    }

    fn load_reports(&mut self) {
        let result = lock(&self.engine).db.reports();
        match result {
            Ok(reports) => self.reports = reports,
            Err(error) => self.report_result::<()>(Err(error), |()| String::new()),
        }
    }

    fn save_settings(&mut self) {
        let result = (|| -> Result<()> {
            let mut engine = lock(&self.engine);
            self.settings
                .apply(engine.config())
                .save(&self.paths.config)?;
            // Reloading also picks up aliases and browser rules edited by hand since startup.
            let config = Config::load_or_create(&self.paths.config)?;
            self.settings = SettingsForm::from_config(&config);
            engine.set_config(config);
            Ok(())
        })();
        self.today = None;
        self.report_result(result, |()| "Settings saved".to_owned());
    }

    fn set_startup(&mut self, enabled: bool) {
        self.report_result(startup::set(enabled), |()| {
            if enabled {
                "ChronoLog will start with Windows, hidden in the tray".to_owned()
            } else {
                "ChronoLog will no longer start with Windows".to_owned()
            }
        });
        self.startup = None;
    }

    fn ask_delete(&mut self) {
        let before = cleanup::cutoff(Local::now().date_naive(), self.keep_days);
        let days = cleanup::old_days(&lock(&self.engine).db, before);
        match days {
            Ok(0) => {
                self.pending_delete = None;
                self.report_result(Ok(()), |()| format!("Nothing older than {before}"));
            }
            Ok(days) => {
                self.pending_delete = Some(PendingDelete {
                    before,
                    days,
                    files: true,
                });
            }
            Err(error) => self.report_result::<()>(Err(error), |()| String::new()),
        }
    }

    fn delete_history(&mut self, pending: PendingDelete) {
        let folders = Folders {
            reports: &self.paths.reports,
            exports: &self.paths.exports,
        };
        let result =
            lock(&self.engine).delete_history(pending.before, pending.files.then_some(folders));
        self.today = None;
        self.report_result(result, |()| {
            format!("Deleted the history before {}", pending.before)
        });
        self.load_reports();
    }

    fn cleanup_setting(&mut self, ui: &mut egui::Ui) {
        ui.strong("Delete old history");
        ui.horizontal(|ui| {
            ui.label("Older than");
            let shown = KEEP_CHOICES
                .iter()
                .find(|(days, _)| *days == self.keep_days)
                .map_or("", |(_, name)| name);
            let before = self.keep_days;
            egui::ComboBox::from_id_salt("keep_days")
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    for (days, name) in KEEP_CHOICES {
                        ui.selectable_value(&mut self.keep_days, days, name);
                    }
                });
            // Another choice needs its own confirmation.
            if before != self.keep_days {
                self.pending_delete = None;
            }
            if ui.button("Delete...").clicked() {
                self.ask_delete();
            }
        });
        let Some(mut pending) = self.pending_delete else {
            return;
        };
        ui.colored_label(
            WARNING_COLOR,
            format!(
                "This deletes {} day(s) of history before {}. It cannot be undone.",
                pending.days, pending.before
            ),
        );
        ui.checkbox(
            &mut pending.files,
            "Also delete their reports and CSV exports (including \"Export All\" ones)",
        );
        self.pending_delete = Some(pending);
        ui.horizontal(|ui| {
            if ui.button("Delete permanently").clicked() {
                self.pending_delete = None;
                self.delete_history(pending);
            }
            if ui.button("Cancel").clicked() {
                self.pending_delete = None;
            }
        });
    }

    fn startup_setting(&mut self, ui: &mut egui::Ui) {
        // Read again every second, because Task Manager and the installer change it too.
        let (_, state) = match self.startup.take() {
            Some(known) if known.0.elapsed() < REFRESH_INTERVAL => self.startup.insert(known),
            _ => {
                let state = startup::read().map_err(|error| format!("{error:#}"));
                self.startup.insert((Instant::now(), state))
            }
        };
        let state = state.clone();

        let mut enabled = matches!(state, Ok(Startup::On | Startup::OtherCopy(_)));
        let mut change = None;
        if ui
            .checkbox(&mut enabled, "Start with Windows")
            .on_hover_text("Starts hidden in the tray when you sign in")
            .changed()
        {
            change = Some(enabled);
        }
        match state {
            Ok(Startup::On | Startup::Off) => {}
            Ok(Startup::TurnedOffInWindows) => {
                ui.weak("Turned off in Task Manager. Tick the box to turn it on again.");
            }
            Ok(Startup::OtherCopy(program)) => {
                ui.colored_label(
                    WARNING_COLOR,
                    format!("Windows starts another copy: {program}"),
                );
                if ui.button("Start this copy instead").clicked() {
                    change = Some(true);
                }
            }
            Err(error) => {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
        }
        if let Some(enabled) = change {
            self.set_startup(enabled);
        }
    }

    fn open_folder(&mut self, folder: &Path) {
        let result = std::fs::create_dir_all(folder).and_then(|()| {
            std::process::Command::new(explorer_path())
                .arg(folder)
                .spawn()
        });
        if let Err(error) = result {
            self.report_result::<()>(Err(error.into()), |()| String::new());
        }
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        let (paused, tracking_error, report_error) = {
            let engine = lock(&self.engine);
            (
                engine.is_paused(),
                engine.last_error.clone(),
                engine.report_error.clone(),
            )
        };
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            let (label, color) = if paused {
                ("Paused", WARNING_COLOR)
            } else {
                ("Active", ACTIVE_COLOR)
            };
            // Painted rather than typed: the built-in font has no dot character.
            let (dot, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
            ui.painter().circle_filled(dot.center(), 5.0, color);
            ui.label(RichText::new(label).color(color).strong().size(16.0));
            if ui.button(if paused { "Resume" } else { "Pause" }).clicked() {
                self.toggle_pause();
            }
            ui.separator();
            let today = Local::now().date_naive();
            if ui.button("Generate Daily Report").clicked() {
                self.generate(Period::Day(today));
            }
            if ui.button("Generate Weekly Report").clicked() {
                self.generate(Period::Week(today));
            }
        });
        if let Some(status) = &self.status {
            if status.is_error {
                ui.colored_label(ui.visuals().error_fg_color, &status.text);
            } else {
                ui.label(&status.text);
            }
        }
        if let Some(error) = tracking_error {
            ui.colored_label(
                ui.visuals().error_fg_color,
                format!("Could not save tracking data: {error}"),
            );
        }
        if let Some(error) = report_error {
            ui.colored_label(
                ui.visuals().error_fg_color,
                format!("Could not create automatic reports: {error}"),
            );
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            for (tab, label) in [
                (Tab::Today, "Today"),
                (Tab::Reports, "Reports"),
                (Tab::Settings, "Settings"),
            ] {
                if ui.selectable_value(&mut self.tab, tab, label).clicked() {
                    self.today = None;
                    if tab == Tab::Reports {
                        self.load_reports();
                    }
                }
            }
        });
        ui.add_space(2.0);
    }

    fn today_tab(&mut self, ui: &mut egui::Ui) {
        let stale = self
            .today
            .as_ref()
            .is_none_or(|(loaded, _)| loaded.elapsed() >= REFRESH_INTERVAL);
        if stale {
            let engine = lock(&self.engine);
            let day = Local::now().date_naive();
            let snapshot = engine
                .day_snapshot(day)
                .and_then(|snapshot| Ok((snapshot, engine.day_audio(day)?)));
            match snapshot {
                Ok(((sessions, stats), audio)) => {
                    let view = today_view(engine.config(), &sessions, stats, &audio);
                    self.today = Some((Instant::now(), view));
                }
                Err(error) => {
                    drop(engine);
                    self.report_result::<()>(Err(error), |()| String::new());
                }
            }
        }
        let Some((_, view)) = &self.today else {
            return;
        };

        ui.horizontal(|ui| {
            metric(
                ui,
                "Active time",
                &report::format_duration(view.active_secs),
            );
            metric(
                ui,
                "AFK time",
                &report::format_duration(view.stats.afk_secs),
            );
            metric(ui, "App switches", &view.stats.switch_count.to_string());
        });
        if let Some(line) = &view.background_audio {
            ui.add_space(4.0);
            ui.weak(line);
        }
        ui.add_space(8.0);
        if view.rows.is_empty() {
            ui.label("Nothing tracked yet today.");
            return;
        }
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                egui::Grid::new("today_apps")
                    .striped(true)
                    .num_columns(4)
                    .spacing([24.0, 6.0])
                    .show(ui, |ui| {
                        for title in ["App", "Opens", "Total Time", "Last Interval"] {
                            ui.strong(title);
                        }
                        ui.end_row();
                        for row in &view.rows {
                            ui.label(&row.app.display_name)
                                .on_hover_text(&row.app.app_name);
                            ui.label(row.app.sessions.to_string());
                            ui.label(&row.app.total);
                            ui.label(&row.last_interval);
                            ui.end_row();
                        }
                    });
            });
    }

    fn reports_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button("Open Reports Folder").clicked() {
                self.open_folder(&self.paths.reports.clone());
            }
            if ui
                .button("Export All to CSV")
                .on_hover_text("Everything tracked so far, for Excel, Calc or Google Sheets")
                .clicked()
            {
                self.export(None);
            }
        });
        ui.add_space(8.0);
        ui.strong("Report a past period");
        let today = Local::now().date_naive();
        let day = self.past_day.to_string();
        if let Some((date, action)) = period_picker(ui, "Day", &mut self.past_day, 1, &day, today) {
            self.run_action(Period::Day(date), action);
        }
        let week = report::week_label(self.past_week);
        if let Some((date, action)) =
            period_picker(ui, "Week", &mut self.past_week, 7, &week, today)
        {
            self.run_action(Period::Week(date), action);
        }
        ui.separator();

        if self.reports.is_empty() {
            ui.label("No reports generated yet.");
            return;
        }
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                egui::Grid::new("report_list")
                    .striped(true)
                    .num_columns(4)
                    .spacing([24.0, 6.0])
                    .show(ui, |ui| {
                        for title in ["ID", "Type", "Date / Week", "Created"] {
                            ui.strong(title);
                        }
                        ui.end_row();
                        for row in &self.reports {
                            ui.label(format!("{:04}", row.id));
                            ui.label(if row.kind == "daily" {
                                "Daily"
                            } else {
                                "Weekly"
                            });
                            ui.label(&row.period);
                            let created = Local.timestamp_opt(row.created_at, 0).earliest();
                            ui.label(
                                created
                                    .map(|time| time.format("%Y-%m-%d %H:%M").to_string())
                                    .unwrap_or_default(),
                            );
                            ui.end_row();
                        }
                    });
            });
    }

    fn settings_tab(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                self.startup_setting(ui);
                ui.add_space(8.0);
                egui::Grid::new("settings_numbers")
                    .num_columns(2)
                    .spacing([24.0, 8.0])
                    .show(ui, |ui| {
                        ui.label("AFK timeout (minutes)");
                        ui.add(
                            egui::DragValue::new(&mut self.settings.afk_minutes)
                                .range(0.1..=1440.0)
                                .speed(0.5)
                                .max_decimals(2),
                        );
                        ui.end_row();
                        ui.label("Session merge gap (seconds)");
                        ui.add(
                            egui::DragValue::new(&mut self.settings.merge_gap_secs)
                                .range(0..=86_400),
                        );
                        ui.end_row();
                    });
                ui.add_space(8.0);
                ui.label("Never track these programs (one per line)");
                ui.add(egui::TextEdit::multiline(&mut self.settings.blacklist).desired_rows(4));
                ui.add_space(8.0);
                ui.label("Never mark these programs as AFK (one per line)");
                ui.add(egui::TextEdit::multiline(&mut self.settings.afk_exempt).desired_rows(4));
                ui.add_space(8.0);
                if ui.button("Save").clicked() {
                    self.save_settings();
                }
                ui.add_space(12.0);
                ui.separator();
                self.cleanup_setting(ui);
                ui.add_space(12.0);
                ui.weak(format!(
                    "Friendly app names and browser rules are set in {}",
                    self.paths.config.display()
                ));
            });
    }
}

fn metric(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.group(|ui| {
        ui.set_min_width(120.0);
        ui.vertical(|ui| {
            ui.weak(label);
            ui.label(RichText::new(value).size(22.0).strong());
        });
    });
}

#[derive(Clone, Copy)]
enum PeriodAction {
    Report,
    Csv,
}

/// `< period >` stepper with two buttons; returns the date and the one pressed.
fn period_picker(
    ui: &mut egui::Ui,
    name: &str,
    date: &mut NaiveDate,
    step_days: u64,
    label: &str,
    today: NaiveDate,
) -> Option<(NaiveDate, PeriodAction)> {
    let mut chosen = None;
    ui.horizontal(|ui| {
        ui.label(format!("{name}:"));
        if ui.small_button("<").clicked() {
            *date = *date - Days::new(step_days);
        }
        ui.monospace(label);
        let next = *date + Days::new(step_days);
        if ui
            .add_enabled(next <= today, egui::Button::new(">").small())
            .clicked()
        {
            *date = next;
        }
        if ui.button("Generate").clicked() {
            chosen = Some((*date, PeriodAction::Report));
        }
        if ui.button("Export CSV").clicked() {
            chosen = Some((*date, PeriodAction::Csv));
        }
    });
    chosen
}

impl eframe::App for ChronoApp {
    // Runs even while the window is hidden in the tray.
    fn logic(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        if std::mem::take(&mut self.hide_window) {
            // Takes effect once this frame has been painted.
            context.send_viewport_cmd(ViewportCommand::Visible(false));
        }
        while let Ok(command) = self.commands.try_recv() {
            match command {
                TrayCommand::Open => {
                    self.today = None;
                    self.load_reports();
                    self.show_window(context);
                }
                TrayCommand::TogglePause => self.toggle_pause(),
                TrayCommand::Quit => {
                    self.quitting = true;
                    context.send_viewport_cmd(ViewportCommand::Close);
                    // A hidden window only processes the close on its next pass.
                    context.request_repaint();
                }
            }
        }

        let close_requested = context.input(|input| input.viewport().close_requested());
        if close_requested && !self.quitting && self.tray.is_some() {
            context.send_viewport_cmd(ViewportCommand::CancelClose);
            context.send_viewport_cmd(ViewportCommand::Visible(false));
        }

        if let Some(tray) = &mut self.tray {
            tray.sync(lock(&self.engine).is_paused());
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("header").show(ui, |ui| self.header(ui));
        egui::CentralPanel::default().show(ui, |ui| match self.tab {
            Tab::Today => self.today_tab(ui),
            Tab::Reports => self.reports_tab(ui),
            Tab::Settings => self.settings_tab(ui),
        });
        ui.ctx().request_repaint_after(REFRESH_INTERVAL);
    }
}

/// Opens the window, or only the tray icon if `minimized`, and blocks until the user quits.
pub fn run(
    engine: SharedEngine,
    paths: Paths,
    minimized: bool,
    sender: Sender<TrayCommand>,
    commands: Receiver<TrayCommand>,
    on_ready: impl FnOnce(egui::Context) + 'static,
) -> Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("ChronoLog")
            .with_inner_size([720.0, 520.0])
            .with_min_inner_size([560.0, 380.0])
            // Replaced in `tray::set_window_icon`.
            .with_icon(egui::IconData::default())
            // A hidden start must not take the focus from another program.
            .with_active(!minimized),
        ..Default::default()
    };
    eframe::run_native(
        "ChronoLog",
        options,
        Box::new(move |creation| {
            on_ready(creation.egui_ctx.clone());
            let mut app = ChronoApp::new(&creation.egui_ctx, engine, paths, sender, commands);
            let window = native_window(creation);
            if let Some(window) = window {
                // Cosmetic only: without it Windows shows a generic icon.
                let _ = tray::set_window_icon(window);
            }
            if minimized {
                app.start_hidden(window);
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| anyhow!("could not open the window: {error}"))
}

#[cfg(test)]
mod tests;
