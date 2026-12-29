mod btop;
mod elements;
mod format;
mod graph;
mod panel;
mod redraw;
mod release_check;
mod service_history;
mod theme;
mod view;
mod window;

use std::process::ChildStdin;

use gpui::{App, Global, WeakEntity};

use crate::platform::StatusPresence;

pub(crate) use view::bind_status_keys;
pub(crate) use window::{StatusDisplayApp, StatusPowerControls, StatusWindowSettings};

/// An app-wide relaunch reservation, a quit in progress, or a committed
/// exit signal. Any of them blocks a new relaunch.
enum StatusExitSignal {
    Preparing {
        installing: bool,
    },
    /// The app quits once camera sleep settles the display.
    Quitting,
    Committed {
        _signal: ChildStdin,
    },
}

impl Global for StatusExitSignal {}

/// Camera sleep of the running dashboard. A Linux reload keeps it.
struct StatusExitPresence(WeakEntity<StatusPresence>);

impl Global for StatusExitPresence {}

/// Cancel an uncommitted relaunch before asking the platform to quit.
///
/// A repeated quit, or a quit after an update committed, waits for the exit
/// that is already in progress.
pub(crate) fn quit_status_display(cx: &mut App) {
    match cx.try_global::<StatusExitSignal>() {
        Some(StatusExitSignal::Quitting | StatusExitSignal::Committed { .. }) => return,
        Some(StatusExitSignal::Preparing { .. }) | None => {}
    }
    cx.set_global(StatusExitSignal::Quitting);
    quit_after_display_settles(cx);
}

/// Quits after camera sleep stops and a display that it turned off wakes.
pub(super) fn quit_after_display_settles(cx: &mut App) {
    let stop_t3 = crate::t3_window::stop(cx);
    let settle = cx
        .try_global::<StatusExitPresence>()
        .and_then(|presence| presence.0.upgrade())
        .map(|presence| presence.update(cx, |presence, cx| presence.settle_display_for_exit(cx)));
    cx.spawn(async move |cx| {
        if let Some(settle) = settle {
            settle.await;
        }
        stop_t3.await;
        cx.update(|cx| cx.quit());
    })
    .detach();
}
