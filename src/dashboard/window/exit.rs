//! Quits the app, also to restart it or to install an update.

use std::process::ChildStdin;

use gpui::{AppContext as _, Context, Task};

use super::StatusDisplayApp;
use crate::{
    dashboard::view::StatusUpdateDialog,
    platform::{
        StatusPresence,
        relaunch::{commit_successor, start_reload},
        release::ReleaseUpdate,
        update::{PreparedAppUpdate, prepare_app_update},
    },
};

pub(super) const RELOAD_FAILED: &str = "Could not reload the app";

pub(super) enum ExitState {
    Running,
    /// Prepares an update or a restart. A quit cancels it.
    Replacing {
        _task: Task<()>,
    },
    Quitting {
        /// The next process continues when this closes with the app.
        _successor: Option<ChildStdin>,
    },
}

impl StatusDisplayApp {
    pub(in crate::dashboard) fn quit(&mut self, cx: &mut Context<Self>) {
        self.quit_for(None, cx);
    }

    /// Quits after camera sleep stops and a display that it turned off wakes.
    fn quit_for(&mut self, successor: Option<ChildStdin>, cx: &mut Context<Self>) {
        if matches!(self.exit, ExitState::Quitting { .. }) {
            return;
        }
        self.exit = ExitState::Quitting {
            _successor: successor,
        };
        let presence = &self.parts.presence;
        let settle = presence.update(cx, StatusPresence::settle_display_for_exit);
        cx.spawn(async move |_, cx| {
            settle.await;
            cx.update(|cx| cx.quit());
        })
        .detach();
    }

    pub(in crate::dashboard) fn install_update(
        &mut self,
        update: ReleaseUpdate,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.exit, ExitState::Running) {
            return;
        }
        if self.settings.inherited_wayland_socket && cx.compositor_name() == "Wayland" {
            let dialog = StatusUpdateDialog::Notice(
                "Cannot restart from this Wayland session",
                Some("This dashboard was launched with an inherited Wayland connection.".into()),
            );
            self.show_dialog(dialog, cx);
            return;
        }
        self.parts.release_check.update(cx, |check, cx| {
            check.invalidate_release_metadata();
            cx.notify();
        });
        self.show_dialog(StatusUpdateDialog::Downloading, cx);
        self.replace_process(
            "Could not install the update",
            move || prepare_app_update(&update),
            PreparedAppUpdate::commit,
            cx,
        );
    }

    /// Starts the app in a new process, and quits when that one has its settings.
    pub(super) fn restart(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.exit, ExitState::Running) {
            return;
        }
        self.show_dialog(StatusUpdateDialog::Reloading, cx);
        self.replace_process(RELOAD_FAILED, start_reload, commit_successor, cx);
    }

    /// Prepares the next process on another thread, then quits for it. After a
    /// failure, the dashboard stays.
    fn replace_process<P: Send + 'static>(
        &mut self,
        failure_title: &'static str,
        prepare: impl FnOnce() -> anyhow::Result<P> + Send + 'static,
        start: impl FnOnce(P) -> anyhow::Result<ChildStdin> + 'static,
        cx: &mut Context<Self>,
    ) {
        let prepared = cx.background_spawn(async move { prepare() });
        let task = cx.spawn(async move |app, cx| {
            let started = prepared.await.and_then(start);
            let replaced = app.update(cx, |app, cx| match started {
                Ok(successor) => app.quit_for(Some(successor), cx),
                Err(error) => {
                    log::warn!("{failure_title}: {error:#}");
                    app.exit = ExitState::Running;
                    let error = Some(format!("{error:#}"));
                    app.show_dialog(StatusUpdateDialog::Notice(failure_title, error), cx);
                }
            });
            if let Err(error) = replaced {
                log::debug!("status display closed before its replacement: {error:#}");
            }
        });
        self.exit = ExitState::Replacing { _task: task };
    }
}
