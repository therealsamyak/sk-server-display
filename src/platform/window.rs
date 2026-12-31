//! What the status window needs from the system and GPUI does not have.
//!
//! Only Windows and macOS can hide the app icon. Wayland gives a normal window no
//! control over its taskbar entry, and the fullscreen layer surface has none. That
//! surface also stays in front of other windows by itself.

use gpui::Window;

#[cfg(target_os = "windows")]
pub(crate) use windows_window::*;

#[cfg(target_os = "macos")]
pub(crate) use super::macos_fullscreen::{set_app_icon_hidden, toggle_window_fullscreen};

/// Whether the platform can hide the app icon.
pub(crate) const CAN_HIDE_APP_ICON: bool = cfg!(any(target_os = "macos", target_os = "windows"));

/// Whether the window covers its display.
pub(crate) fn window_is_fullscreen(window: &Window) -> bool {
    window.is_fullscreen() || window.is_simple_fullscreen()
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn toggle_window_fullscreen(_icon_hidden: bool, window: &Window) {
    window.toggle_fullscreen();
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(crate) fn set_app_icon_hidden(_: bool, _fullscreen: bool, _: &Window, _: &mut gpui::App) {}

#[cfg(not(target_os = "windows"))]
pub(crate) fn send_touch_pans_as_drags(_: &Window) {}

#[cfg(not(target_os = "windows"))]
pub(crate) fn keep_window_in_front(_: bool, _: &Window, _: &gpui::App) -> Option<gpui::Task<()>> {
    None
}

#[cfg(target_os = "windows")]
#[expect(unsafe_code, reason = "GPUI has no options for these window settings")]
mod windows_window {
    use std::time::Duration;

    use anyhow::{Context as _, anyhow, bail};
    use gpui::{App, Task, Window};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::{
        Foundation::HWND,
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
            SystemServices::GC_PAN,
        },
        UI::{
            Input::Touch::{GESTURECONFIG, GID_PAN, SetGestureConfig},
            Shell::{ITaskbarList, TaskbarList},
            WindowsAndMessaging::{
                HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
            },
        },
    };

    /// Time between raises. A new always-on-top window covers the dashboard for no longer.
    const RAISE_INTERVAL: Duration = Duration::from_millis(500);

    fn native_handle(window: &Window) -> anyhow::Result<HWND> {
        // GPUI's own `Window::window_handle` returns its window ID, so call the raw handle trait.
        let handle = HasWindowHandle::window_handle(window)
            .map_err(|error| anyhow!("the status window has no native handle: {error:?}"))?;
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            bail!("the status window is not a Win32 window");
        };
        Ok(HWND(handle.hwnd.get() as *mut _))
    }

    /// Shows or hides the taskbar button of the window.
    pub(crate) fn set_app_icon_hidden(
        hidden: bool,
        _fullscreen: bool,
        window: &Window,
        _: &mut App,
    ) {
        if let Err(error) = set_taskbar_button_hidden(hidden, window) {
            log::warn!("could not change the taskbar button: {error:#}");
        }
    }

    fn set_taskbar_button_hidden(hidden: bool, window: &Window) -> anyhow::Result<()> {
        let hwnd = native_handle(window)?;
        // SAFETY: GPUI initializes OLE on this UI thread.
        let taskbar: ITaskbarList =
            unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER) }
                .context("could not open the taskbar")?;
        // SAFETY: taskbar is the live interface returned by CoCreateInstance.
        unsafe { taskbar.HrInit() }.context("could not open the taskbar")?;
        let changed = if hidden {
            // SAFETY: the taskbar interface is initialized and hwnd is the status window.
            unsafe { taskbar.DeleteTab(hwnd) }
        } else {
            // SAFETY: the same as above.
            unsafe { taskbar.AddTab(hwnd) }
        };
        changed.context("the taskbar refused the change")
    }

    /// Makes a finger that moves in the window drag like the left mouse button. By
    /// default, Windows turns a vertical drag into scroll bar messages, which GPUI ignores.
    pub(crate) fn send_touch_pans_as_drags(window: &Window) {
        if let Err(error) = block_pan_gestures(window) {
            log::warn!("touch cannot scroll in the status window: {error:#}");
        }
    }

    fn block_pan_gestures(window: &Window) -> anyhow::Result<()> {
        let hwnd = native_handle(window)?;
        let pan = GESTURECONFIG {
            dwID: GID_PAN,
            dwWant: 0,
            dwBlock: GC_PAN.0,
        };
        let size = size_of::<GESTURECONFIG>() as u32;
        // SAFETY: the slice is valid during the call, and the size is that of its item.
        // The call returns an error for a closed window.
        unsafe { SetGestureConfig(hwnd, 0, &[pan], size) }?;
        Ok(())
    }

    /// Keeps the window above all other windows until the task is dropped, or puts
    /// it back among them. It does not take the keyboard focus.
    pub(crate) fn keep_window_in_front(
        in_front: bool,
        window: &Window,
        cx: &App,
    ) -> Option<Task<()>> {
        let hwnd = native_handle(window)
            .inspect_err(|error| log::warn!("could not change the window order: {error:#}"))
            .ok()?;
        let executor = cx.background_executor().clone();
        // The change sends messages to the window, so GPUI must not be in use.
        let task = cx.foreground_executor().spawn(async move {
            while set_window_topmost(in_front, hwnd) && in_front {
                executor.timer(RAISE_INTERVAL).await;
            }
        });
        if in_front {
            return Some(task);
        }
        task.detach();
        None
    }

    fn set_window_topmost(topmost: bool, hwnd: HWND) -> bool {
        let order = if topmost {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        // SAFETY: the call has no pointer arguments. It returns an error for a closed window.
        unsafe { SetWindowPos(hwnd, Some(order), 0, 0, 0, 0, flags) }
            .inspect_err(|error| log::warn!("could not change the window order: {error}"))
            .is_ok()
    }
}
