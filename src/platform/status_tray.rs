//! Background running: a tray icon (notification area on Windows, menu bar
//! on macOS, StatusNotifierItem on Linux) with a menu to show the dashboard,
//! start the away screen, or quit.
//!
//! Linux needs a desktop that hosts StatusNotifierItem icons, such as KDE
//! Plasma, or GNOME with the AppIndicator extension. Without one, the tray
//! does not start and the app keeps its window open.

use anyhow::Context as _;
use async_channel::Sender;

#[cfg(target_os = "linux")]
#[path = "status_tray/tray_linux.rs"]
mod platform;
#[cfg(any(target_os = "macos", target_os = "windows"))]
#[path = "status_tray/tray_native.rs"]
mod platform;

/// Tray menu choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StatusTrayAction {
    /// Open the dashboard window again.
    ShowDashboard,
    /// Show the dashboard on its display and black out the other displays.
    StartAwayScreen,
    /// Quit the app.
    Quit,
}

/// Tray menu labels and actions, in menu order.
const STATUS_TRAY_MENU: [(&str, StatusTrayAction); 3] = [
    ("Show dashboard", StatusTrayAction::ShowDashboard),
    ("Start away screen", StatusTrayAction::StartAwayScreen),
    ("Quit", StatusTrayAction::Quit),
];

/// Tray tooltip and title.
const STATUS_TRAY_TITLE: &str = "Server status display";

/// Running tray icon. Dropping it removes the icon.
pub(crate) struct StatusTray {
    _icon: platform::StatusTrayIcon,
}

/// Starts the tray icon. Menu choices go to `actions`.
///
/// Run it on the main thread: macOS creates menu bar items only there.
pub(crate) async fn start_status_tray(
    actions: Sender<StatusTrayAction>,
) -> anyhow::Result<StatusTray> {
    let icon = load_status_tray_icon()?;
    let icon = platform::start_tray_icon(icon, actions).await?;
    Ok(StatusTray { _icon: icon })
}

/// Tray icon pixels: straight RGBA rows.
struct StatusTrayPixels {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

/// Size of the tray icon in pixels. Hosts scale it to the panel height.
const STATUS_TRAY_ICON_SIZE: u32 = 64;

/// Decodes the app icon for the tray.
fn load_status_tray_icon() -> anyhow::Result<StatusTrayPixels> {
    let ico = include_bytes!("../../assets/icon/server-status-display.ico");
    let icon = image::load_from_memory_with_format(ico, image::ImageFormat::Ico)
        .context("could not decode the tray icon")?
        .resize(
            STATUS_TRAY_ICON_SIZE,
            STATUS_TRAY_ICON_SIZE,
            image::imageops::FilterType::Lanczos3,
        )
        .into_rgba8();
    Ok(StatusTrayPixels {
        width: icon.width(),
        height: icon.height(),
        rgba: icon.into_raw(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_icon_decodes_at_the_tray_size() {
        let icon = load_status_tray_icon().unwrap();
        assert_eq!((icon.width, icon.height), (64, 64));
        assert_eq!(icon.rgba.len(), 64 * 64 * 4);
    }

    #[test]
    fn tray_menu_has_one_entry_per_action() {
        let actions: Vec<_> = STATUS_TRAY_MENU.iter().map(|(_, action)| *action).collect();
        assert_eq!(
            actions,
            [
                StatusTrayAction::ShowDashboard,
                StatusTrayAction::StartAwayScreen,
                StatusTrayAction::Quit
            ]
        );
    }
}
