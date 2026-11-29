//! Linux tray icon: a StatusNotifierItem over D-Bus, without GTK.

use anyhow::Context as _;
use async_channel::Sender;
use ksni::TrayMethods as _;

use super::{STATUS_TRAY_MENU, STATUS_TRAY_TITLE, StatusTrayAction, StatusTrayPixels};

/// StatusNotifierItem service. Dropping it removes the icon.
pub(super) struct StatusTrayIcon {
    handle: ksni::Handle<StatusNotifierTray>,
}

impl Drop for StatusTrayIcon {
    fn drop(&mut self) {
        // The service stops on its own thread. Do not wait for it here.
        drop(self.handle.shutdown());
    }
}

struct StatusNotifierTray {
    icon: ksni::Icon,
    actions: Sender<StatusTrayAction>,
}

impl StatusNotifierTray {
    fn send_tray_action(&self, action: StatusTrayAction) {
        if let Err(error) = self.actions.try_send(action) {
            log::debug!("tray action dropped: {error}");
        }
    }
}

impl ksni::Tray for StatusNotifierTray {
    fn id(&self) -> String {
        "server-status-display".into()
    }

    fn title(&self) -> String {
        STATUS_TRAY_TITLE.into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        vec![self.icon.clone()]
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: STATUS_TRAY_TITLE.into(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.send_tray_action(StatusTrayAction::ShowDashboard);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        STATUS_TRAY_MENU
            .iter()
            .map(|&(label, action)| {
                ksni::menu::StandardItem {
                    label: label.into(),
                    activate: Box::new(move |tray: &mut Self| tray.send_tray_action(action)),
                    ..Default::default()
                }
                .into()
            })
            .collect()
    }
}

/// Registers the tray icon. Fails when no desktop component hosts tray icons.
pub(super) async fn start_tray_icon(
    pixels: StatusTrayPixels,
    actions: Sender<StatusTrayAction>,
) -> anyhow::Result<StatusTrayIcon> {
    let tray = StatusNotifierTray {
        icon: ksni_icon(pixels),
        actions,
    };
    let handle = tray
        .spawn()
        .await
        .context("no tray is available on this desktop")?;
    Ok(StatusTrayIcon { handle })
}

/// Converts RGBA rows to the ARGB32 big-endian pixels that the protocol uses.
fn ksni_icon(pixels: StatusTrayPixels) -> ksni::Icon {
    let mut data = pixels.rgba;
    for pixel in data.as_chunks_mut::<4>().0 {
        pixel.rotate_right(1);
    }
    ksni::Icon {
        width: pixels.width as i32,
        height: pixels.height as i32,
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba_pixels_become_argb() {
        let icon = ksni_icon(StatusTrayPixels {
            width: 1,
            height: 1,
            rgba: vec![1, 2, 3, 4],
        });
        assert_eq!(icon.data, [4, 1, 2, 3]);
    }
}
