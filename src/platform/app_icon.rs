//! Hide app icon: remove the app from the macOS Dock or the Windows taskbar
//! while it is open.
//!
//! Linux has no switch for it. Wayland gives a normal window no control over
//! its taskbar entry, and the fullscreen layer surface has none.

use gpui::{App, Window};

/// Whether the platform can hide the app icon.
pub(crate) const CAN_HIDE_APP_ICON: bool = cfg!(any(target_os = "macos", target_os = "windows"));

/// Longest time that macOS needs to apply an activation policy.
#[cfg(target_os = "macos")]
const POLICY_CHANGE_SETTLE: std::time::Duration = std::time::Duration::from_millis(500);

/// Shows or hides the Dock icon and menu bar.
#[cfg(target_os = "macos")]
pub(crate) fn set_app_icon_hidden(hidden: bool, _: &Window, cx: &mut App) {
    cx.set_activation_policy(if hidden {
        gpui::ActivationPolicy::Accessory
    } else {
        gpui::ActivationPolicy::Regular
    });
    // macOS moves the app to the background shortly after this call returns.
    // Then the Dock covers a fullscreen dashboard, so bring it back to the front.
    cx.activate(true);
    cx.spawn(async |cx| {
        cx.background_executor().timer(POLICY_CHANGE_SETTLE).await;
        cx.update(|cx| cx.activate(true));
    })
    .detach();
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
