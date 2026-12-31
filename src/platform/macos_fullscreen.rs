//! Fullscreen on macOS while the app has no Dock icon.
//!
//! macOS shows the menu bar and the Dock over the native fullscreen window of
//! an app without a Dock icon. Such an app gets a borderless window over the
//! whole display instead, in front of the menu bar.

use std::time::Duration;

use anyhow::{Context as _, anyhow, bail};
use gpui::{ActivationPolicy, AnyWindowHandle, App, AsyncApp, Global, Task, Window};
use objc2_app_kit::{NSView, NSWindowLevel};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use super::app_icon::window_is_fullscreen;

const NORMAL_LEVEL: NSWindowLevel = 0;
/// The level of status items, one above the menu bar.
const COVER_LEVEL: NSWindowLevel = 25;

const POLL: Duration = Duration::from_millis(100);
/// Longest wait for the end of native fullscreen.
const EXIT_POLLS: usize = 30;
/// The fullscreen space closes with an animation after the window left it.
const SPACE_CLOSE: Duration = Duration::from_millis(700);
/// macOS moves the app to the background shortly after a policy change.
const POLICY_CHANGE: Duration = Duration::from_millis(500);

/// A running change of the Dock icon. A new change replaces it.
struct AppIconChange {
    /// Whether the window becomes fullscreen again at the end.
    fullscreen: bool,
    _task: Task<()>,
}

impl Global for AppIconChange {}

pub(crate) fn set_app_icon_hidden(hidden: bool, fullscreen: bool, window: &Window, cx: &mut App) {
    let fullscreen = cx
        .try_global::<AppIconChange>()
        .map_or(fullscreen, |change| change.fullscreen);
    let handle = window.window_handle();
    let task = cx.spawn(async move |cx| {
        if let Err(error) = change_app_icon(hidden, fullscreen, handle, cx).await {
            log::debug!("the status window closed during the Dock icon change: {error:#}");
        }
        // This drops the task itself, so it is the last step.
        cx.update(|cx| {
            cx.remove_global::<AppIconChange>();
        });
    });
    cx.set_global(AppIconChange {
        fullscreen,
        _task: task,
    });
}

/// Changes the Dock icon in windowed mode, because a window that is already
/// fullscreen keeps the menu bar and the Dock of the old mode.
async fn change_app_icon(
    hidden: bool,
    fullscreen: bool,
    handle: AnyWindowHandle,
    cx: &mut AsyncApp,
) -> anyhow::Result<()> {
    let timer = cx.background_executor().clone();
    let was_fullscreen = handle.update(cx, |_, window, _| {
        if window.is_simple_fullscreen() {
            cover_display(false, window);
        } else if window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        window_is_fullscreen(window)
    })?;
    if was_fullscreen {
        for _ in 0..EXIT_POLLS {
            timer.timer(POLL).await;
            if !handle.update(cx, |_, window, _| window_is_fullscreen(window))? {
                break;
            }
        }
        timer.timer(SPACE_CLOSE).await;
    }
    cx.update(|cx| {
        cx.set_activation_policy(if hidden {
            ActivationPolicy::Accessory
        } else {
            ActivationPolicy::Regular
        });
        cx.activate(true);
    });
    timer.timer(POLICY_CHANGE).await;
    handle.update(cx, |_, window, cx| {
        cx.activate(true);
        window.activate_window();
        if fullscreen && !window_is_fullscreen(window) {
            toggle_window_fullscreen(hidden, window);
        }
    })
}

pub(crate) fn toggle_window_fullscreen(icon_hidden: bool, window: &Window) {
    if window.is_simple_fullscreen() {
        cover_display(false, window);
    } else if icon_hidden && !window.is_fullscreen() {
        cover_display(true, window);
    } else {
        window.toggle_fullscreen();
    }
}

fn cover_display(cover: bool, window: &Window) {
    window.toggle_simple_fullscreen();
    set_window_level(if cover { COVER_LEVEL } else { NORMAL_LEVEL }, window);
}

/// Lets a file dialog or another app show in front of a covering window until
/// the window is active again.
pub(crate) fn update_cover_level(window: &Window) {
    if window.is_simple_fullscreen() {
        let active = window.is_window_active();
        set_window_level(if active { COVER_LEVEL } else { NORMAL_LEVEL }, window);
    }
}

fn set_window_level(level: NSWindowLevel, window: &Window) {
    if let Err(error) = try_set_window_level(level, window) {
        log::warn!("could not move the status window in front of the menu bar: {error:#}");
    }
}

#[expect(unsafe_code, reason = "GPUI has no option for the window level")]
fn try_set_window_level(level: NSWindowLevel, window: &Window) -> anyhow::Result<()> {
    // GPUI's own `Window::window_handle` returns its window ID, so call the raw handle trait.
    let handle = HasWindowHandle::window_handle(window)
        .map_err(|error| anyhow!("the status window has no native handle: {error:?}"))?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        bail!("the status window is not an AppKit window");
    };
    // SAFETY: GPUI keeps the view of an open window alive, and this is its UI thread.
    let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    view.window()
        .context("the status view has no window")?
        .setLevel(level);
    Ok(())
}
