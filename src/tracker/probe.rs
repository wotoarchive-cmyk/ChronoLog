//! Reads the foreground app, input idle time, fullscreen state and audio activity from Windows.

use std::{
    mem::size_of,
    time::{Duration, Instant},
};

use windows::{
    core::{BOOL, PWSTR},
    Win32::{
        Foundation::{CloseHandle, HWND, LPARAM, RECT},
        Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        },
        Media::Audio::{
            eRender, Endpoints::IAudioMeterInformation, IMMDeviceEnumerator, MMDeviceEnumerator,
            DEVICE_STATE_ACTIVE,
        },
        System::{
            Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED},
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
            SystemInformation::GetTickCount,
            Threading::{
                OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
                PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
            WindowsAndMessaging::{
                EnumChildWindows, GetClassNameW, GetForegroundWindow, GetShellWindow,
                GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, IsZoomed, GWL_STYLE,
                WS_CAPTION,
            },
        },
    },
};

use super::Sample;

/// Audio is only checked when the AFK timeout is this close, which keeps polling cheap.
const AUDIO_LOOKAHEAD: Duration = Duration::from_secs(30);
/// Sound heard this recently still counts, so a quiet instant does not mean "away".
const AUDIO_HOLD: Duration = Duration::from_secs(30);
/// Peak level (0.0 to 1.0) above which an output device is considered to be playing.
const AUDIO_THRESHOLD: f32 = 0.001;

/// Host process of Store apps; the real app owns one of its child windows.
const UWP_HOST: &str = "ApplicationFrameHost.exe";

pub struct Probe {
    last_sound: Option<Instant>,
}

impl Probe {
    /// Must be created on the thread that calls `sample`.
    pub fn new() -> Self {
        // SAFETY: plain COM initialisation for this thread; it lives as long as the process.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        Self { last_sound: None }
    }

    pub fn sample(&mut self, afk_timeout: Duration) -> Sample {
        let idle = idle_time();
        if idle + AUDIO_LOOKAHEAD >= afk_timeout && audio_is_playing().unwrap_or(false) {
            self.last_sound = Some(Instant::now());
        }
        // SAFETY: takes no arguments; a null handle is handled by the callees.
        let window = unsafe { GetForegroundWindow() };
        Sample {
            app: foreground_app(window),
            idle,
            fullscreen: is_fullscreen(window),
            audio: self
                .last_sound
                .is_some_and(|heard| heard.elapsed() <= AUDIO_HOLD),
        }
    }
}

fn idle_time() -> Duration {
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `info` is a correctly sized, writable structure.
    unsafe {
        if !GetLastInputInfo(&mut info).as_bool() {
            return Duration::ZERO;
        }
        Duration::from_millis(u64::from(GetTickCount().wrapping_sub(info.dwTime)))
    }
}

fn audio_is_playing() -> windows::core::Result<bool> {
    // SAFETY: COM calls on interfaces created here, after `CoInitializeEx` on this thread.
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for index in 0..devices.GetCount()? {
            let meter: IAudioMeterInformation = devices.Item(index)?.Activate(CLSCTX_ALL, None)?;
            if meter.GetPeakValue()? > AUDIO_THRESHOLD {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn process_id(window: HWND) -> u32 {
    let mut id = 0;
    // SAFETY: `id` outlives the call; an invalid window leaves it at zero.
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut id));
    }
    id
}

fn utf16_until_nul(buffer: &[u16]) -> String {
    let length = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..length])
}

/// Executable file name of a process, such as `chrome.exe`.
fn executable_name(process: u32) -> Option<String> {
    if process == 0 {
        return None;
    }
    image_path(process)
        .and_then(|path| path.rsplit('\\').next().map(str::to_owned))
        .or_else(|| name_from_process_list(process))
}

fn image_path(process: u32) -> Option<String> {
    let mut buffer = [0u16; 1024];
    let mut length = buffer.len() as u32;
    // SAFETY: the buffer holds `length` characters and the handle is closed below.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
        let result = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut length,
        );
        let _ = CloseHandle(handle);
        result.ok()?;
    }
    Some(String::from_utf16_lossy(&buffer[..length as usize]))
}

/// Fallback for protected processes (some anti-cheat games) that cannot be opened.
fn name_from_process_list(process: u32) -> Option<String> {
    // SAFETY: `entry` is correctly sized and the snapshot handle is closed below.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = None;
        let mut next = Process32FirstW(snapshot, &mut entry);
        while next.is_ok() {
            if entry.th32ProcessID == process {
                found = Some(utf16_until_nul(&entry.szExeFile));
                break;
            }
            next = Process32NextW(snapshot, &mut entry);
        }
        let _ = CloseHandle(snapshot);
        found
    }
}

struct ChildSearch {
    host: u32,
    found: u32,
}

unsafe extern "system" fn find_other_process(window: HWND, parameter: LPARAM) -> BOOL {
    // SAFETY: `parameter` is the `ChildSearch` passed to `EnumChildWindows` below.
    let search = unsafe { &mut *(parameter.0 as *mut ChildSearch) };
    let process = process_id(window);
    if process != search.host {
        search.found = process;
        return false.into();
    }
    true.into()
}

fn foreground_app(window: HWND) -> Option<String> {
    if window.is_invalid() {
        return None;
    }
    let process = process_id(window);
    let name = executable_name(process)?;
    if !name.eq_ignore_ascii_case(UWP_HOST) {
        return Some(name);
    }
    let mut search = ChildSearch {
        host: process,
        found: 0,
    };
    // SAFETY: `search` outlives the synchronous enumeration.
    unsafe {
        let _ = EnumChildWindows(
            Some(window),
            Some(find_other_process),
            LPARAM(&mut search as *mut ChildSearch as isize),
        );
    }
    executable_name(search.found).or(Some(name))
}

fn is_fullscreen(window: HWND) -> bool {
    // SAFETY: read-only window queries with correctly sized output structures.
    unsafe {
        if window.is_invalid() || window == GetShellWindow() {
            return false;
        }
        let mut class = [0u16; 64];
        GetClassNameW(window, &mut class);
        // The desktop and the taskbar also cover screen areas.
        if ["Progman", "WorkerW", "Shell_TrayWnd"].contains(&utf16_until_nul(&class).as_str()) {
            return false;
        }
        // A maximized window with a title bar covers the screen when the taskbar auto-hides.
        let style = GetWindowLongW(window, GWL_STYLE) as u32;
        if IsZoomed(window).as_bool() && style & WS_CAPTION.0 == WS_CAPTION.0 {
            return false;
        }
        let mut bounds = RECT::default();
        if GetWindowRect(window, &mut bounds).is_err() {
            return false;
        }
        let mut monitor = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let handle = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        if !GetMonitorInfoW(handle, &mut monitor).as_bool() {
            return false;
        }
        let screen = monitor.rcMonitor;
        bounds.left <= screen.left
            && bounds.top <= screen.top
            && bounds.right >= screen.right
            && bounds.bottom >= screen.bottom
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs a logged-in desktop: `cargo test -- --ignored --nocapture`.
    #[test]
    #[ignore = "reads the real desktop"]
    fn windows_queries_work_on_this_machine() {
        let sample = Probe::new().sample(Duration::ZERO);
        let audio = audio_is_playing();
        println!("{sample:?}, audio query: {audio:?}");
        assert!(audio.is_ok());
        assert!(sample.app.is_some());
    }
}
