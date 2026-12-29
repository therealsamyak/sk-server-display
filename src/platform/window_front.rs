//! Keeps the fullscreen dashboard in front of other windows on Windows. On
//! Wayland, the overlay layer in `dashboard/window/setup.rs` does this.

use gpui::{App, Task, Window};

/// Time between raises. A new always-on-top window covers the dashboard for no longer.
#[cfg(target_os = "windows")]
const RAISE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);

/// Keeps the status window above all other windows until the task is dropped,
/// or puts it back among them. It does not take the keyboard focus.
#[cfg(target_os = "windows")]
pub(crate) fn keep_window_in_front(in_front: bool, window: &Window, cx: &App) -> Option<Task<()>> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    // GPUI's own `Window::window_handle` returns its window ID, so call the raw handle trait.
    let hwnd = match HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::Win32(handle)) => handle.hwnd.get(),
        _ => {
            log::warn!("the status window has no Win32 handle");
            return None;
        }
    };
    let executor = cx.background_executor().clone();
    // The change sends messages to the window, so GPUI must not be in use.
    let task = cx.foreground_executor().spawn(async move {
        loop {
            if let Err(error) = set_window_topmost(in_front, hwnd) {
                log::warn!("could not change the window order: {error}");
                return;
            }
            if !in_front {
                return;
            }
            executor.timer(RAISE_INTERVAL).await;
        }
    });
    if in_front {
        return Some(task);
    }
    task.detach();
    None
}

/// Leaves the window order to the system or the compositor.
#[cfg(not(target_os = "windows"))]
pub(crate) fn keep_window_in_front(_: bool, _: &Window, _: &App) -> Option<Task<()>> {
    None
}

#[cfg(target_os = "windows")]
#[expect(unsafe_code, reason = "GPUI has no option to keep a window in front")]
fn set_window_topmost(topmost: bool, hwnd: isize) -> windows::core::Result<()> {
    use windows::Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{
            HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
        },
    };

    let order = if topmost {
        HWND_TOPMOST
    } else {
        HWND_NOTOPMOST
    };
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
    // SAFETY: the call has no pointer arguments. It returns an error for a closed window.
    unsafe { SetWindowPos(HWND(hwnd as *mut _), Some(order), 0, 0, 0, 0, flags) }
}
