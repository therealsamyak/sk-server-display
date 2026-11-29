//! Windows and macOS tray icon: the notification area icon or the menu bar
//! item from the `tray-icon` crate.
//!
//! The icon and its menu live on the main thread. On Windows, an open tray
//! menu pauses the dashboard redraw until the menu closes.

use std::sync::Arc;

use anyhow::Context as _;
use async_channel::Sender;
use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder,
    menu::{Menu, MenuEvent, MenuId, MenuItem},
};

use super::{STATUS_TRAY_MENU, STATUS_TRAY_TITLE, StatusTrayAction, StatusTrayPixels};

/// Tray icon. Drop it on the main thread: macOS removes menu bar items only there.
pub(super) struct StatusTrayIcon {
    _icon: TrayIcon,
}

impl Drop for StatusTrayIcon {
    fn drop(&mut self) {
        MenuEvent::set_event_handler(None);
    }
}

/// Adds the tray icon and sends menu choices to `actions`.
pub(super) async fn start_tray_icon(
    pixels: StatusTrayPixels,
    actions: Sender<StatusTrayAction>,
) -> anyhow::Result<StatusTrayIcon> {
    let menu = Menu::new();
    let mut entries: Vec<(MenuId, StatusTrayAction)> = Vec::new();
    for &(label, action) in &STATUS_TRAY_MENU {
        let item = MenuItem::new(label, true, None);
        entries.push((item.id().clone(), action));
        menu.append(&item)
            .context("could not build the tray menu")?;
    }
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        let Some((_, action)) = entries.iter().find(|(id, _)| *id == event.id) else {
            return;
        };
        if let Err(error) = actions.try_send(*action) {
            log::debug!("tray action dropped: {error}");
        }
    })));
    let icon = Icon::from_rgba(pixels.rgba, pixels.width, pixels.height)
        .context("could not load the tray icon")?;
    let icon = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip(STATUS_TRAY_TITLE)
        .with_icon(icon)
        .build()
        .context("could not add the tray icon")?;
    Ok(StatusTrayIcon { _icon: icon })
}
