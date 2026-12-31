//! Lets a finger drag content on Windows. By default, Windows turns a vertical
//! drag of one finger into scroll bar messages, which GPUI ignores.

use gpui::Window;

/// Makes a finger that moves in the status window drag like the left mouse button.
#[cfg(target_os = "windows")]
pub(crate) fn send_touch_pans_as_drags(window: &Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    // GPUI's own `Window::window_handle` returns its window ID, so call the raw handle trait.
    let Ok(RawWindowHandle::Win32(handle)) =
        HasWindowHandle::window_handle(window).map(|handle| handle.as_raw())
    else {
        log::warn!("the status window has no Win32 handle");
        return;
    };
    if let Err(error) = block_pan_gestures(handle.hwnd.get()) {
        log::warn!("touch cannot scroll in the status window: {error}");
    }
}

/// Other systems have no pan gesture that hides a drag from the window.
#[cfg(not(target_os = "windows"))]
pub(crate) fn send_touch_pans_as_drags(_: &Window) {}

#[cfg(target_os = "windows")]
#[expect(unsafe_code, reason = "GPUI has no option for touch gestures")]
fn block_pan_gestures(hwnd: isize) -> windows::core::Result<()> {
    use windows::Win32::{
        Foundation::HWND,
        System::SystemServices::GC_PAN,
        UI::Input::Touch::{GESTURECONFIG, GID_PAN, SetGestureConfig},
    };

    let pan = GESTURECONFIG {
        dwID: GID_PAN,
        dwWant: 0,
        dwBlock: GC_PAN.0,
    };
    // SAFETY: the slice is valid during the call, and the size is that of its item.
    // The call returns an error for a closed window.
    unsafe {
        SetGestureConfig(
            HWND(hwnd as *mut _),
            0,
            &[pan],
            size_of::<GESTURECONFIG>() as u32,
        )
    }
}
