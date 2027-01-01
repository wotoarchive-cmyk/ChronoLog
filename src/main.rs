//! ChronoLog: a local-first foreground application time tracker for Windows.

// No console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cleanup;
mod config;
mod db;
mod export;
mod report;
mod startup;
mod tracker;
mod tray;
mod ui;

use std::{
    ffi::OsStr,
    fs,
    path::PathBuf,
    sync::{
        mpsc::{self, RecvTimeoutError, Sender},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Instant,
};

use anyhow::{Context, Result};
use chrono::Local;
use directories::BaseDirs;
use eframe::egui;
use windows::{
    core::{w, HSTRING},
    Win32::{
        Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_OBJECT_0},
        System::Threading::{CreateEventW, SetEvent, WaitForSingleObject, INFINITE},
        UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK},
    },
};

use crate::{
    config::Config,
    db::Db,
    tracker::{lock, Engine, Probe, SharedEngine, POLL_INTERVAL},
    tray::TrayCommand,
};

const DATA_DIR_VARIABLE: &str = "CHRONOLOG_DATA_DIR";

/// `%APPDATA%\ChronoLog`, or `CHRONOLOG_DATA_DIR` for a separate test profile.
fn data_dir() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os(DATA_DIR_VARIABLE) {
        return Ok(dir.into());
    }
    let base = BaseDirs::new().context("could not find the AppData folder")?;
    Ok(base.data_dir().join("ChronoLog"))
}

/// Named events other processes use to reach the running copy.
struct InstanceEvents {
    /// Set when ChronoLog is started a second time.
    show: HANDLE,
    /// Set by `install.ps1`, so that nothing unsaved is lost when the program is replaced.
    quit: HANDLE,
}

/// A separate data folder counts as a separate instance.
fn event_name(event: &str, data_dir: Option<&OsStr>) -> HSTRING {
    let profile = data_dir
        // Names may not contain backslashes.
        .map(|dir| format!(".{}", dir.to_string_lossy().replace('\\', "/")))
        .unwrap_or_default();
    HSTRING::from(format!("Local\\ChronoLog.{event}{profile}"))
}

/// Returns the events of this instance, or `None` when another one is already running.
/// That one is asked to show its window, unless this is a silent start.
fn single_instance(minimized: bool) -> Result<Option<InstanceEvents>> {
    let data_dir = std::env::var_os(DATA_DIR_VARIABLE);
    let name = |event| event_name(event, data_dir.as_deref());
    // SAFETY: creates (or opens) named events; the handles live until the process exits.
    unsafe {
        let show = CreateEventW(None, false, false, &name("ShowWindow"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if !minimized {
                SetEvent(show)?;
            }
            return Ok(None);
        }
        let quit = CreateEventW(None, false, false, &name("Quit"))?;
        Ok(Some(InstanceEvents { show, quit }))
    }
}

/// Sends `command` to the window each time another process sets `event`.
fn forward_event(
    event: HANDLE,
    command: TrayCommand,
    sender: Sender<TrayCommand>,
    context: egui::Context,
) {
    // Handles are not `Send`, but event handles may be waited on from any thread.
    let event = event.0 as isize;
    thread::spawn(move || {
        let event = HANDLE(event as *mut _);
        // SAFETY: the event stays open for the lifetime of the process.
        while unsafe { WaitForSingleObject(event, INFINITE) } == WAIT_OBJECT_0 {
            if sender.send(command).is_err() {
                break;
            }
            context.request_repaint();
        }
    });
}

/// Polls Windows every few seconds until the returned sender is dropped.
fn spawn_tracker(engine: SharedEngine, reports: PathBuf) -> (Sender<()>, JoinHandle<()>) {
    let (stop, stopped) = mpsc::channel();
    let thread = thread::spawn(move || {
        let mut probe = Probe::new();
        loop {
            let (paused, config) = {
                let engine = lock(&engine);
                (engine.is_paused(), engine.config().clone())
            };
            if !paused {
                // Probe without holding the lock, so the window never waits on Windows.
                let sample = probe.sample(&config);
                // A failed write is kept in `last_error` and retried a minute later.
                let _ = lock(&engine).tick(Local::now(), Instant::now(), sample);
            }
            // Also while paused: pausing stops tracking, not the reports of finished days.
            lock(&engine).auto_report(&reports, Local::now(), Instant::now());
            if stopped.recv_timeout(POLL_INTERVAL) != Err(RecvTimeoutError::Timeout) {
                break;
            }
        }
    });
    (stop, thread)
}

fn run() -> Result<()> {
    let minimized = startup::is_minimized(std::env::args_os().skip(1));
    let Some(events) = single_instance(minimized)? else {
        return Ok(());
    };
    let dir = data_dir()?;
    let paths = ui::Paths {
        config: dir.join("config.toml"),
        reports: dir.join("reports"),
        exports: dir.join("exports"),
    };
    fs::create_dir_all(&paths.reports)
        .with_context(|| format!("could not create {}", paths.reports.display()))?;
    let config = Config::load_or_create(&paths.config)?;
    let db = Db::open(&dir.join("chronolog.db"))?;

    let engine: SharedEngine = Arc::new(Mutex::new(Engine::new(db, config)));
    let (stop, tracker) = spawn_tracker(engine.clone(), paths.reports.clone());

    let (sender, commands) = mpsc::channel();
    let external = sender.clone();
    let window = ui::run(
        engine.clone(),
        paths,
        minimized,
        sender,
        commands,
        move |context| {
            let quit_sender = external.clone();
            forward_event(events.show, TrayCommand::Open, external, context.clone());
            forward_event(events.quit, TrayCommand::Quit, quit_sender, context);
        },
    );

    drop(stop);
    let _ = tracker.join();
    lock(&engine).flush()?;
    window
}

fn main() {
    if let Err(error) = run() {
        let message = HSTRING::from(format!("{error:#}"));
        // SAFETY: both strings are valid for the duration of the call.
        unsafe {
            MessageBoxW(None, &message, w!("ChronoLog"), MB_OK | MB_ICONERROR);
        }
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_separate_data_folder_is_a_separate_instance() {
        assert_eq!(event_name("Quit", None), "Local\\ChronoLog.Quit");
        assert_eq!(
            event_name("Quit", Some(OsStr::new("C:\\Temp\\try"))),
            "Local\\ChronoLog.Quit.C:/Temp/try"
        );
    }
}
