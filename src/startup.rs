//! "Start with Windows": the entry in the current user's `Run` registry key.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{
        Foundation::ERROR_FILE_NOT_FOUND,
        System::Registry::{
            RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER,
            REG_ROUTINE_FLAGS, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ,
        },
    },
};

const MINIMIZED_FLAG: &str = "--minimized";

const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
/// Where Windows remembers which entries were turned off in Task Manager or Settings.
const APPROVED_KEY: PCWSTR =
    w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
const VALUE_NAME: PCWSTR = w!("ChronoLog");

/// What Windows will do at the next sign-in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Startup {
    Off,
    On,
    /// The entry exists but was turned off in Task Manager or Windows Settings.
    TurnedOffInWindows,
    /// The entry starts a `chronolog.exe` in another place.
    OtherCopy(String),
}

/// Whether the command line asks to start hidden in the tray.
pub fn is_minimized(arguments: impl IntoIterator<Item = OsString>) -> bool {
    arguments
        .into_iter()
        .any(|argument| argument.eq_ignore_ascii_case(MINIMIZED_FLAG))
}

fn run_command(exe: &Path) -> String {
    format!("\"{}\" {MINIMIZED_FLAG}", exe.display())
}

/// The program part of a `Run` command, with or without quotes.
fn program_of(command: &str) -> &str {
    let command = command.trim();
    if let Some(quoted) = command.strip_prefix('"') {
        return quoted.split('"').next().unwrap_or(quoted);
    }
    match command.to_ascii_lowercase().find(".exe") {
        Some(start) => &command[..start + ".exe".len()],
        None => command,
    }
}

fn same_path(a: &str, b: &str) -> bool {
    let normal = |path: &str| {
        path.trim_start_matches(r"\\?\")
            .replace('/', r"\")
            .to_lowercase()
    };
    normal(a) == normal(b)
}

fn classify(command: Option<&str>, approved: Option<&[u8]>, exe: &Path) -> Startup {
    let Some(command) = command else {
        return Startup::Off;
    };
    // An odd first byte means turned off; a missing value means it never was.
    if approved
        .and_then(<[u8]>::first)
        .is_some_and(|flag| flag & 1 == 1)
    {
        return Startup::TurnedOffInWindows;
    }
    let program = program_of(command);
    if same_path(program, &exe.to_string_lossy()) {
        Startup::On
    } else {
        Startup::OtherCopy(program.to_owned())
    }
}

/// Raw bytes of a registry value, or `None` if it does not exist.
fn read_value(key: PCWSTR, kind: REG_ROUTINE_FLAGS) -> Result<Option<Vec<u8>>> {
    let mut size = 0;
    // SAFETY: without a buffer only the size is written.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            VALUE_NAME,
            kind,
            None,
            None,
            Some(&mut size),
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    status.ok()?;
    let mut data = vec![0; size as usize];
    // SAFETY: `data` holds `size` bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            VALUE_NAME,
            kind,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    status.ok()?;
    data.truncate(size as usize);
    Ok(Some(data))
}

fn delete_value(key: PCWSTR) -> Result<()> {
    // SAFETY: the key and value names are constants.
    match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key, VALUE_NAME) } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        status => Ok(status.ok()?),
    }
}

/// Registry text is UTF-16 with a terminating zero.
fn decode_text(data: &[u8]) -> String {
    let units: Vec<u16> = data
        .as_chunks()
        .0
        .iter()
        .map(|&pair| u16::from_le_bytes(pair))
        .take_while(|&unit| unit != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

fn current_exe() -> Result<PathBuf> {
    std::env::current_exe().context("could not find the path of this program")
}

/// Reads the current state from the registry.
pub fn read() -> Result<Startup> {
    let command = read_value(RUN_KEY, RRF_RT_REG_SZ)
        .context("could not read the Windows startup entry")?
        .map(|data| decode_text(&data));
    let approved = read_value(APPROVED_KEY, RRF_RT_REG_BINARY)
        .context("could not read the Windows startup entry")?;
    Ok(classify(
        command.as_deref(),
        approved.as_deref(),
        &current_exe()?,
    ))
}

/// Makes Windows start this copy of ChronoLog hidden in the tray, or stop doing so.
pub fn set(enabled: bool) -> Result<()> {
    if enabled {
        let command = HSTRING::from(run_command(&current_exe()?));
        // SAFETY: the data is a zero-terminated string; its size includes the zero.
        let status = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                VALUE_NAME,
                REG_SZ.0,
                Some(command.as_ptr().cast()),
                ((command.len() + 1) * size_of::<u16>()) as u32,
            )
        };
        status
            .ok()
            .context("could not write the Windows startup entry")?;
    } else {
        delete_value(RUN_KEY).context("could not remove the Windows startup entry")?;
    }
    // Forget an earlier "turned off" from Task Manager, which would otherwise win.
    delete_value(APPROVED_KEY).context("could not update the Windows startup settings")
}

#[cfg(test)]
mod tests;
