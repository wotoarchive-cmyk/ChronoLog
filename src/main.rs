//! ChronoLog: a local-first foreground application time tracker for Windows.

// No console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod db;
mod report;
mod tracker;
mod tray;
mod ui;

use std::{
    fs,
    path::PathBuf,
    sync::{
        mpsc::{self, RecvTimeoutError, Sender},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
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

/// `%APPDATA%\ChronoLog`, or `CHRONOLOG_DATA_DIR` for a separate test profile.
fn data_dir() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("CHRONOLOG_DATA_DIR") {
        return Ok(dir.into());
    }
    let base = BaseDirs::new().context("could not find the AppData folder")?;
    Ok(base.data_dir().join("ChronoLog"))
}

/// Returns the "show your window" event of this instance,
/// or `None` after signalling an instance that is already running.
fn single_instance() -> Result<Option<HANDLE>> {
    // SAFETY: creates (or opens) a named event; the handle lives until the process exits.
    unsafe {
        let event = CreateEventW(None, false, false, w!("Local\\ChronoLog.ShowWindow"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            SetEvent(event)?;
            return Ok(None);
        }
        Ok(Some(event))
    }
}

/// Opens the window whenever ChronoLog is started a second time.
fn watch_for_second_launch(event: HANDLE, sender: Sender<TrayCommand>, context: egui::Context) {
    // Handles are not `Send`, but event handles may be waited on from any thread.
    let event = event.0 as isize;
    thread::spawn(move || {
        let event = HANDLE(event as *mut _);
        // SAFETY: the event stays open for the lifetime of the process.
        while unsafe { WaitForSingleObject(event, INFINITE) } == WAIT_OBJECT_0 {
            if sender.send(TrayCommand::Open).is_err() {
                break;
            }
            context.request_repaint();
        }
    });
}

/// Polls Windows every few seconds until the returned sender is dropped.
fn spawn_tracker(engine: SharedEngine) -> (Sender<()>, JoinHandle<()>) {
    let (stop, stopped) = mpsc::channel();
    let thread = thread::spawn(move || {
        let mut probe = Probe::new();
        loop {
            let (paused, afk_timeout) = {
                let engine = lock(&engine);
                (engine.is_paused(), engine.config().afk_timeout_secs)
            };
            if !paused {
                // Probe without holding the lock, so the window never waits on Windows.
                let sample = probe.sample(Duration::from_secs(afk_timeout));
                // A failed write is kept in `last_error` and retried a minute later.
                let _ = lock(&engine).tick(Local::now(), Instant::now(), sample);
            }
            if stopped.recv_timeout(POLL_INTERVAL) != Err(RecvTimeoutError::Timeout) {
                break;
            }
        }
    });
    (stop, thread)
}

fn run() -> Result<()> {
    let Some(show_event) = single_instance()? else {
        return Ok(());
    };
    let dir = data_dir()?;
    let paths = ui::Paths {
        config: dir.join("config.toml"),
        reports: dir.join("reports"),
    };
    fs::create_dir_all(&paths.reports)
        .with_context(|| format!("could not create {}", paths.reports.display()))?;
    let config = Config::load_or_create(&paths.config)?;
    let db = Db::open(&dir.join("chronolog.db"))?;

    let engine: SharedEngine = Arc::new(Mutex::new(Engine::new(db, config)));
    let (stop, tracker) = spawn_tracker(engine.clone());

    let (sender, commands) = mpsc::channel();
    let from_second_launch = sender.clone();
    let window = ui::run(engine.clone(), paths, sender, commands, move |context| {
        watch_for_second_launch(show_event, from_second_launch, context);
    });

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
