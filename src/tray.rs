//! System tray icon and menu.

use std::sync::{mpsc::Sender, Arc};

use anyhow::Result;
use eframe::egui;
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
};
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::{
            GetSystemMetrics, LoadImageW, SendMessageW, ICON_BIG, ICON_SMALL, IMAGE_ICON,
            LR_DEFAULTCOLOR, SM_CXICON, SM_CXSMICON, WM_SETICON,
        },
    },
};

/// Icons embedded in the program by `build.rs`. Each holds a drawing for every common size.
const ACTIVE_ICON: u16 = 1;
const PAUSED_ICON: u16 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    Open,
    TogglePause,
    Quit,
}

/// Gives the window its title bar and taskbar icons.
///
/// `ViewportBuilder::with_icon` takes a single bitmap and blurs it down to 16 pixels, and it is
/// applied to whichever window is active first, which can be the tray menu after a hidden start.
pub fn set_window_icon(window: HWND) -> Result<()> {
    for (kind, metric) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
        // SAFETY: a number below 65536 in place of the name selects a resource by its id.
        // The window uses the icon until the process exits, so it is never destroyed.
        unsafe {
            let size = GetSystemMetrics(metric);
            let icon = LoadImageW(
                Some(GetModuleHandleW(None)?.into()),
                PCWSTR(ACTIVE_ICON as usize as *const u16),
                IMAGE_ICON,
                size,
                size,
                LR_DEFAULTCOLOR,
            )?;
            SendMessageW(
                window,
                WM_SETICON,
                Some(WPARAM(kind as usize)),
                Some(LPARAM(icon.0 as isize)),
            );
        }
    }
    Ok(())
}

/// Loads an embedded icon at the size the tray uses on this display.
fn tray_image(id: u16) -> Result<Icon> {
    Ok(Icon::from_resource(id, None)?)
}

pub struct Tray {
    icon: TrayIcon,
    pause_item: MenuItem,
    paused: bool,
}

impl Tray {
    /// Must be called on the window's thread, once its event loop is running.
    pub fn new(sender: Sender<TrayCommand>, context: egui::Context) -> Result<Self> {
        let open = MenuItem::new("Open ChronoLog", true, None);
        let pause = MenuItem::new("Pause Tracking", true, None);
        let quit = MenuItem::new("Quit", true, None);
        let menu = Menu::new();
        menu.append_items(&[&open, &pause, &PredefinedMenuItem::separator(), &quit])?;

        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("ChronoLog - Active")
            .with_icon(tray_image(ACTIVE_ICON)?)
            .build()?;

        // Handlers wake the window's event loop, which may be asleep while hidden.
        let send = move |command| {
            let _ = sender.send(command);
            context.request_repaint();
        };
        let (open_id, pause_id, quit_id) =
            (open.id().clone(), pause.id().clone(), quit.id().clone());
        let from_menu = send.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            if event.id == open_id {
                from_menu(TrayCommand::Open);
            } else if event.id == pause_id {
                from_menu(TrayCommand::TogglePause);
            } else if event.id == quit_id {
                from_menu(TrayCommand::Quit);
            }
        })));
        TrayIconEvent::set_event_handler(Some(move |event| {
            let opens = matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                }
            );
            if opens {
                send(TrayCommand::Open);
            }
        }));

        Ok(Self {
            icon,
            pause_item: pause,
            paused: false,
        })
    }

    /// Reflects the tracking state in the menu, tooltip and icon.
    pub fn sync(&mut self, paused: bool) {
        if paused == self.paused {
            return;
        }
        self.paused = paused;
        let (item, tooltip, icon) = if paused {
            ("Resume Tracking", "ChronoLog - Paused", PAUSED_ICON)
        } else {
            ("Pause Tracking", "ChronoLog - Active", ACTIVE_ICON)
        };
        self.pause_item.set_text(item);
        // Cosmetic only: a failure here leaves the previous tooltip or icon.
        let _ = self.icon.set_tooltip(Some(tooltip));
        let _ = self.icon.set_icon(tray_image(icon).ok());
    }
}
