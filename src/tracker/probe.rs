//! Reads the foreground app, input idle time, fullscreen state and audio activity from Windows.
//!
//! Privacy: a browser window title is only held long enough to match the browser rules.
//! Nothing but the name from the matching rule leaves this module.

use std::{
    collections::{BTreeSet, HashMap},
    ffi::c_void,
    mem::size_of,
    time::{Duration, Instant},
};

use windows::{
    core::{Interface, BOOL, HSTRING, PCWSTR, PWSTR},
    Win32::{
        Foundation::{CloseHandle, HWND, LPARAM, RECT},
        Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        },
        Media::Audio::{
            eRender, AudioSessionStateActive, Endpoints::IAudioMeterInformation,
            IAudioSessionControl2, IAudioSessionManager2, IMMDeviceCollection, IMMDeviceEnumerator,
            MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
        },
        Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW},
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
                GetWindowLongW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsZoomed,
                GWL_STYLE, WS_CAPTION,
            },
        },
    },
};

use super::{Program, Sample};
use crate::config::Config;

/// Audio is only checked when the AFK timeout is this close, which keeps polling cheap.
const AUDIO_LOOKAHEAD: Duration = Duration::from_secs(30);
/// Sound heard this recently still counts, so a quiet instant does not mean "away".
const AUDIO_HOLD: Duration = Duration::from_secs(30);
/// Peak level (0.0 to 1.0) above which an output device is considered to be playing.
const AUDIO_THRESHOLD: f32 = 0.001;

/// Host process of Store apps; the real app owns one of its child windows.
const UWP_HOST: &str = "ApplicationFrameHost.exe";

/// Product names by executable path, so each file is read once rather than on every poll.
#[derive(Default)]
struct ProductCache(HashMap<String, Option<String>>);

impl ProductCache {
    fn get(&mut self, path: &str, load: impl FnOnce(&str) -> Option<String>) -> Option<String> {
        if let Some(product) = self.0.get(path) {
            return product.clone();
        }
        let product = load(path);
        self.0.insert(path.to_owned(), product.clone());
        product
    }
}

pub struct Probe {
    last_sound: Option<Instant>,
    products: ProductCache,
}

impl Probe {
    /// Must be created on the thread that calls `sample`.
    pub fn new() -> Self {
        // SAFETY: plain COM initialisation for this thread; it lives as long as the process.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        Self {
            last_sound: None,
            products: ProductCache::default(),
        }
    }

    pub fn sample(&mut self, config: &Config) -> Sample {
        let idle = idle_time();
        let afk_timeout = Duration::from_secs(config.afk_timeout_secs);
        if idle + AUDIO_LOOKAHEAD >= afk_timeout && audio_is_playing().unwrap_or(false) {
            self.last_sound = Some(Instant::now());
        }
        // SAFETY: takes no arguments; a null handle is handled by the callees.
        let window = unsafe { GetForegroundWindow() };
        let focused = foreground_process(window).and_then(|id| self.program(id, config));
        let site = focused
            .as_ref()
            .and_then(|program| browser_site(config, &program.name, || window_title(window)));
        let background_audio = active_audio_processes()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|id| self.program(id, config))
            .collect();
        let (app, product) = focused.map_or((None, None), |p| (Some(p.name), p.product));
        Sample {
            app,
            product,
            site,
            background_audio,
            idle,
            fullscreen: is_fullscreen(window),
            audio: self
                .last_sound
                .is_some_and(|heard| heard.elapsed() <= AUDIO_HOLD),
        }
    }

    /// Executable name of a process, plus the product name if it is a browser.
    fn program(&mut self, process: u32, config: &Config) -> Option<Program> {
        if process == 0 {
            return None;
        }
        let path = image_path(process);
        let name = path
            .as_deref()
            .and_then(|path| path.rsplit('\\').next().map(str::to_owned))
            .or_else(|| name_from_process_list(process))?;
        let product = path
            .filter(|_| config.is_browser(&name))
            .and_then(|path| self.products.get(&path, file_product));
        Some(Program { name, product })
    }
}

/// The browser rule matching the window of `app`. `read_title` is only called when one could.
fn browser_site(config: &Config, app: &str, read_title: impl FnOnce() -> String) -> Option<String> {
    if !config.wants_title(app) {
        return None;
    }
    config.site_for(&read_title()).map(str::to_owned)
}

fn window_title(window: HWND) -> String {
    let mut buffer = [0u16; 1024];
    // SAFETY: the buffer is writable for its whole length.
    unsafe {
        GetWindowTextW(window, &mut buffer);
    }
    utf16_until_nul(&buffer)
}

/// Longest product name that is recorded.
const MAX_PRODUCT_CHARS: usize = 80;

/// `ProductName`, or `FileDescription` when that is missing.
///
/// Any program can claim any name, and the name ends up in Markdown reports, so characters
/// that would start a new line, a link or HTML are dropped.
fn pick_product_name(product: Option<String>, description: Option<String>) -> Option<String> {
    [product, description]
        .into_iter()
        .flatten()
        .map(|name| {
            let clean: String = name
                .chars()
                .filter(|c| !c.is_control() && !"[]<>|".contains(*c))
                .take(MAX_PRODUCT_CHARS)
                .collect();
            clean.trim().to_owned()
        })
        .find(|name| !name.is_empty())
}

/// The product name in the version information of an executable.
fn file_product(path: &str) -> Option<String> {
    let path = HSTRING::from(path);
    // SAFETY: `path` is nul-terminated and outlives the call.
    let size = unsafe { GetFileVersionInfoSizeW(&path, None) };
    if size == 0 {
        return None;
    }
    // Made of `u32` so the structures inside are aligned.
    let mut block = vec![0u32; (size as usize).div_ceil(size_of::<u32>())];
    // SAFETY: `block` holds at least `size` bytes.
    unsafe { GetFileVersionInfoW(&path, None, size, block.as_mut_ptr().cast()).ok()? };

    // The strings are stored per language and code page; US English is the usual fallback.
    let (language, code_page) = version_value(&block, "\\VarFileInfo\\Translation")
        .filter(|&(_, bytes)| bytes >= 4)
        // SAFETY: the value holds at least one pair of `u16`.
        .map(|(value, _)| unsafe { value.cast::<[u16; 2]>().read_unaligned() })
        .map_or((0x0409, 0x04b0), |pair| (pair[0], pair[1]));
    let string = |name: &str| {
        let key = format!("\\StringFileInfo\\{language:04x}{code_page:04x}\\{name}");
        let (value, length) = version_value(&block, &key)?;
        // SAFETY: for a string, `length` counts the `u16` characters at `value` inside `block`.
        let text = unsafe { std::slice::from_raw_parts(value.cast::<u16>(), length) };
        Some(utf16_until_nul(text))
    };
    pick_product_name(string("ProductName"), string("FileDescription"))
}

/// Pointer into `block` and length of one version-information value.
fn version_value(block: &[u32], key: &str) -> Option<(*const c_void, usize)> {
    let key = HSTRING::from(key);
    let mut value = std::ptr::null_mut();
    let mut length = 0;
    // SAFETY: `block` was filled by `GetFileVersionInfoW`; the outputs are writable.
    let found = unsafe {
        VerQueryValueW(
            block.as_ptr().cast(),
            PCWSTR(key.as_ptr()),
            &mut value,
            &mut length,
        )
    };
    (found.as_bool() && !value.is_null() && length > 0)
        .then_some((value.cast_const(), length as usize))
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

fn output_devices() -> windows::core::Result<IMMDeviceCollection> {
    // SAFETY: COM calls on interfaces created here, after `CoInitializeEx` on this thread.
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
    }
}

/// Processes holding an active audio session on any output device.
fn active_audio_processes() -> windows::core::Result<BTreeSet<u32>> {
    let devices = output_devices()?;
    let mut processes = BTreeSet::new();
    // SAFETY: COM calls on interfaces created here, after `CoInitializeEx` on this thread.
    unsafe {
        for index in 0..devices.GetCount()? {
            // One device that cannot be queried must not hide the others.
            let Ok(sessions) = devices
                .Item(index)
                .and_then(|device| device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None))
                .and_then(|manager| manager.GetSessionEnumerator())
            else {
                continue;
            };
            for session in 0..sessions.GetCount().unwrap_or(0) {
                // A session can end while it is being read; skip just that one.
                let Ok(control) = sessions.GetSession(session) else {
                    continue;
                };
                if control.GetState() != Ok(AudioSessionStateActive) {
                    continue;
                }
                let process = control
                    .cast::<IAudioSessionControl2>()
                    .and_then(|control| control.GetProcessId());
                // Zero is the system sounds session.
                if let Ok(process @ 1..) = process {
                    processes.insert(process);
                }
            }
        }
    }
    Ok(processes)
}

fn audio_is_playing() -> windows::core::Result<bool> {
    let devices = output_devices()?;
    // SAFETY: COM calls on interfaces created here, after `CoInitializeEx` on this thread.
    unsafe {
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

/// The process that owns the focused app.
fn foreground_process(window: HWND) -> Option<u32> {
    if window.is_invalid() {
        return None;
    }
    let process = process_id(window);
    let is_uwp_host = image_path(process).is_some_and(|path| {
        path.rsplit('\\')
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case(UWP_HOST))
    });
    if !is_uwp_host {
        return Some(process);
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
    Some(if search.found == 0 {
        process
    } else {
        search.found
    })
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

    fn rules() -> Config {
        Config::parse("[browser_rules]\n\"GitHub\" = \"GitHub\"\n").unwrap()
    }

    #[test]
    fn only_the_rule_name_comes_out_of_a_browser_title() {
        let title = || "Private repository - GitHub - Helium".to_owned();
        assert_eq!(
            browser_site(&rules(), "chrome.exe", title),
            Some("GitHub".to_owned())
        );
        let other = || "Online banking - Helium".to_owned();
        assert_eq!(browser_site(&rules(), "chrome.exe", other), None);
    }

    #[test]
    fn titles_are_not_read_unless_a_rule_can_apply() {
        let never = || -> String { panic!("the title was read") };
        assert_eq!(browser_site(&rules(), "notepad.exe", never), None);
        assert_eq!(browser_site(&Config::default(), "chrome.exe", never), None);
    }

    #[test]
    fn the_product_name_falls_back_to_the_file_description() {
        let text = |value: &str| Some(value.to_owned());
        assert_eq!(
            pick_product_name(text(" Helium "), text("Other")),
            text("Helium")
        );
        assert_eq!(
            pick_product_name(text("  "), text("Google Chrome")),
            text("Google Chrome")
        );
        assert_eq!(pick_product_name(None, text("Firefox")), text("Firefox"));
        assert_eq!(pick_product_name(None, text("")), None);
    }

    #[test]
    fn a_product_name_cannot_add_lines_links_or_html_to_a_report() {
        let text = |value: &str| Some(value.to_owned());
        assert_eq!(
            pick_product_name(text("Evil\r\n# ![x](a) <img>|"), None),
            text("Evil# !x(a) img")
        );
        let long = "a".repeat(500);
        assert_eq!(pick_product_name(text(&long), None).unwrap().len(), 80);
    }

    #[test]
    fn version_info_is_read_once_per_executable_path() {
        let mut cache = ProductCache::default();
        let mut loads = 0;
        let mut get = |path: &str, name: Option<&str>| {
            cache.get(path, |_| {
                loads += 1;
                name.map(str::to_owned)
            })
        };
        assert_eq!(
            get("C:\\a\\chrome.exe", Some("Helium")).as_deref(),
            Some("Helium")
        );
        assert_eq!(
            get("C:\\a\\chrome.exe", Some("changed")).as_deref(),
            Some("Helium")
        );
        assert_eq!(get("C:\\b\\chrome.exe", None), None);
        // A file without version info is not read again either.
        assert_eq!(get("C:\\b\\chrome.exe", Some("late")), None);
        assert_eq!(loads, 2);
    }

    #[test]
    fn version_info_of_a_windows_program_can_be_read() {
        let windows = std::env::var("WINDIR").unwrap();
        let name = file_product(&format!("{windows}\\explorer.exe"));
        assert!(
            name.as_deref().is_some_and(|name| name.contains("Windows")),
            "{name:?}"
        );
        assert_eq!(file_product(&format!("{windows}\\no-such-file.exe")), None);
    }

    /// Needs a logged-in desktop: `cargo test -- --ignored --nocapture`.
    #[test]
    #[ignore = "reads the real desktop"]
    fn windows_queries_work_on_this_machine() {
        let sample = Probe::new().sample(&Config::default());
        let audio = audio_is_playing();
        let sessions = active_audio_processes();
        println!("{sample:?}, audio query: {audio:?}, audio sessions: {sessions:?}");
        assert!(audio.is_ok());
        assert!(sessions.is_ok());
        assert!(sample.app.is_some());
    }
}
