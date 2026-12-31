//! Hide app icon: remove the app from the macOS Dock or the Windows taskbar
//! while it is open.
//!
//! Linux has no switch for it. Wayland gives a normal window no control over
//! its taskbar entry, and the fullscreen layer surface has none.

use gpui::Window;

/// Whether the platform can hide the app icon.
pub(crate) const CAN_HIDE_APP_ICON: bool = cfg!(any(target_os = "macos", target_os = "windows"));

/// Shows or hides the Dock icon, and keeps the window fullscreen if `fullscreen` is true.
#[cfg(target_os = "macos")]
pub(crate) use super::macos_fullscreen::set_app_icon_hidden;

/// Shows or hides the window's taskbar button.
#[cfg(target_os = "windows")]
pub(crate) fn set_app_icon_hidden(
    hidden: bool,
    _fullscreen: bool,
    window: &Window,
    _: &mut gpui::App,
) {
    if let Err(error) = set_taskbar_button_hidden(hidden, window) {
        log::warn!("could not change the taskbar button: {error:#}");
    }
}

/// Leaves the app icon under compositor control.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(crate) fn set_app_icon_hidden(_: bool, _fullscreen: bool, _: &Window, _: &mut gpui::App) {}

/// Whether the window covers its display.
pub(crate) fn window_is_fullscreen(window: &Window) -> bool {
    window.is_fullscreen() || window.is_simple_fullscreen()
}

/// Makes the window fullscreen, or ends it, in the way that the system needs for the icon choice.
#[cfg(target_os = "macos")]
pub(crate) use super::macos_fullscreen::toggle_window_fullscreen;
#[cfg(not(target_os = "macos"))]
pub(crate) fn toggle_window_fullscreen(_icon_hidden: bool, window: &Window) {
    window.toggle_fullscreen();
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
