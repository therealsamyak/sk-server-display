//! Hide app icon: remove the app from the macOS Dock or the Windows taskbar
//! while it is open.
//!
//! Linux does not offer this setting. Wayland gives a normal app no control
//! over the taskbar, so the app cannot hide its own taskbar entry there.

use gpui::{App, Window};

/// Advanced page text for the hide app icon switch.
#[derive(Clone, Copy, Debug)]
pub(crate) struct AppIconText {
    /// Section title.
    pub(crate) title: &'static str,
    /// Switch label.
    pub(crate) label: &'static str,
}

/// Hide app icon text, or `None` where the platform cannot hide the app icon.
#[cfg(target_os = "macos")]
pub(crate) const HIDE_APP_ICON_TEXT: Option<AppIconText> = Some(AppIconText {
    title: "Dock",
    label: "Hide Dock icon",
});
#[cfg(target_os = "windows")]
pub(crate) const HIDE_APP_ICON_TEXT: Option<AppIconText> = Some(AppIconText {
    title: "Taskbar",
    label: "Hide taskbar button",
});
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(crate) const HIDE_APP_ICON_TEXT: Option<AppIconText> = None;

/// Shows or hides the app icon for the status window.
///
/// macOS switches the app to an accessory app, which has no Dock icon and no
/// menu bar. Windows removes the taskbar button of `window`. Linux does nothing.
pub(crate) fn set_app_icon_hidden(hidden: bool, window: &Window, cx: &mut App) {
    #[cfg(target_os = "macos")]
    {
        let _ = window;
        cx.set_activation_policy(if hidden {
            gpui::ActivationPolicy::Accessory
        } else {
            gpui::ActivationPolicy::Regular
        });
        // A policy change can move the app to the background. Keep the dashboard in front.
        cx.activate(true);
    }
    #[cfg(target_os = "windows")]
    {
        let _ = cx;
        if let Err(error) = set_taskbar_button_hidden(hidden, window) {
            log::warn!("could not change the taskbar button: {error:#}");
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (hidden, window, cx);
    }
}

#[cfg(target_os = "windows")]
#[expect(unsafe_code, reason = "GPUI has no option to hide the taskbar button")]
fn set_taskbar_button_hidden(hidden: bool, window: &Window) -> anyhow::Result<()> {
    use anyhow::{Context as _, anyhow, bail};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::{
        Foundation::HWND,
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::Shell::{ITaskbarList, TaskbarList},
    };

    // GPUI's own `Window::window_handle` returns its window ID, so call the raw handle trait.
    let handle = HasWindowHandle::window_handle(window)
        .map_err(|error| anyhow!("the status window has no native handle: {error:?}"))?;
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        bail!("the status window is not a Win32 window");
    };
    let hwnd = HWND(handle.hwnd.get() as *mut _);
    // GPUI initializes OLE on the UI thread, so COM is ready here.
    // SAFETY: `hwnd` is the live status window, and COM is initialized on this thread.
    unsafe {
        let taskbar: ITaskbarList = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)
            .context("could not open the taskbar")?;
        taskbar.HrInit().context("could not open the taskbar")?;
        if hidden {
            taskbar.DeleteTab(hwnd)
        } else {
            taskbar.AddTab(hwnd)
        }
        .context("the taskbar refused the change")?;
    }
    Ok(())
}
