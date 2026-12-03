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

/// Shows or hides the Dock icon and menu bar.
#[cfg(target_os = "macos")]
pub(crate) fn set_app_icon_hidden(hidden: bool, _: &Window, cx: &mut App) {
    cx.set_activation_policy(if hidden {
        gpui::ActivationPolicy::Accessory
    } else {
        gpui::ActivationPolicy::Regular
    });
    // A policy change can move the app to the background. Keep the dashboard in front.
    cx.activate(true);
}

/// Shows or hides the window's taskbar button.
#[cfg(target_os = "windows")]
pub(crate) fn set_app_icon_hidden(hidden: bool, window: &Window, _: &mut App) {
    if let Err(error) = set_taskbar_button_hidden(hidden, window) {
        log::warn!("could not change the taskbar button: {error:#}");
    }
}

/// Leaves the app icon under compositor control.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(crate) fn set_app_icon_hidden(_: bool, _: &Window, _: &mut App) {}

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
    // SAFETY: GPUI initializes OLE on this UI thread.
    let taskbar: ITaskbarList =
        unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER) }
            .context("could not open the taskbar")?;
    // SAFETY: taskbar is the live interface returned by CoCreateInstance.
    unsafe { taskbar.HrInit() }.context("could not open the taskbar")?;
    let change_tab: unsafe fn(&ITaskbarList, HWND) -> windows::core::Result<()> = if hidden {
        ITaskbarList::DeleteTab
    } else {
        ITaskbarList::AddTab
    };
    // SAFETY: the taskbar interface is initialized and hwnd is the status window.
    unsafe { change_tab(&taskbar, hwnd) }.context("the taskbar refused the change")
}
