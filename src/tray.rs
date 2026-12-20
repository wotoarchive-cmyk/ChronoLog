//! System tray icon and menu.

use std::sync::{mpsc::Sender, Arc};

use anyhow::Result;
use eframe::egui;
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
};

const ICON_SIZE: u32 = 32;
const ACTIVE_RGB: [u8; 3] = [52, 120, 220];
const PAUSED_RGB: [u8; 3] = [130, 130, 130];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    Open,
    TogglePause,
    Quit,
}

/// A clock face drawn in code, so no icon file has to be shipped.
fn icon_pixels(color: [u8; 3]) -> Vec<u8> {
    let center = (ICON_SIZE as f32 - 1.0) / 2.0;
    let mut pixels = Vec::with_capacity((ICON_SIZE * ICON_SIZE * 4) as usize);
    for y in 0..ICON_SIZE {
        for x in 0..ICON_SIZE {
            let (dx, dy) = (x as f32 - center, y as f32 - center);
            // Hands pointing at 12 and 3.
            let hand = (dx.abs() < 2.0 && (-11.0..=1.0).contains(&dy))
                || (dy.abs() < 2.0 && (-1.0..=9.0).contains(&dx));
            let alpha = if dx.hypot(dy) <= center { 255 } else { 0 };
            let [r, g, b] = if hand { [255; 3] } else { color };
            pixels.extend([r, g, b, alpha]);
        }
    }
    pixels
}

pub fn window_icon() -> egui::IconData {
    egui::IconData {
        rgba: icon_pixels(ACTIVE_RGB),
        width: ICON_SIZE,
        height: ICON_SIZE,
    }
}

fn tray_image(color: [u8; 3]) -> Result<Icon> {
    Ok(Icon::from_rgba(icon_pixels(color), ICON_SIZE, ICON_SIZE)?)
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
            .with_icon(tray_image(ACTIVE_RGB)?)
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
        let (item, tooltip, color) = if paused {
            ("Resume Tracking", "ChronoLog - Paused", PAUSED_RGB)
        } else {
            ("Pause Tracking", "ChronoLog - Active", ACTIVE_RGB)
        };
        self.pause_item.set_text(item);
        // Cosmetic only: a failure here leaves the previous tooltip or icon.
        let _ = self.icon.set_tooltip(Some(tooltip));
        let _ = self.icon.set_icon(tray_image(color).ok());
    }
}
