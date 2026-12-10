mod status_btop;
mod status_elements;
mod status_format;
mod status_graph;
mod status_panel;
mod status_redraw;
mod status_release_check;
mod status_service_history;
mod status_theme;
mod status_view;
mod status_window;

use std::process::ChildStdin;

use gpui::{App, Global};

pub(crate) use status_view::bind_status_keys;
pub(crate) use status_window::{StatusDisplayApp, StatusPowerControls, StatusWindowSettings};

/// An app-wide relaunch reservation or a committed exit signal.
enum StatusExitSignal {
    Preparing { installing: bool },
    Committed { _signal: ChildStdin },
}

impl Global for StatusExitSignal {}

/// Cancel an uncommitted relaunch before asking the platform to quit.
pub(crate) fn quit_status_display(cx: &mut App) {
    if matches!(
        cx.try_global::<StatusExitSignal>(),
        Some(StatusExitSignal::Preparing { .. })
    ) {
        cx.remove_global::<StatusExitSignal>();
    }
    cx.quit();
}
