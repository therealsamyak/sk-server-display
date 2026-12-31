//! Quits the app, or installs an update and restarts it.

use std::process::ChildStdin;

use gpui::{AppContext as _, Context, Task};

use super::StatusDisplayApp;
use crate::{
    dashboard::view::StatusUpdateDialog,
    platform::{
        StatusPresence,
        release::ReleaseUpdate,
        update::{PreparedAppUpdate, prepare_app_update},
    },
};

pub(super) enum ExitState {
    Running,
    /// Downloads and checks an update. A quit cancels it.
    Updating {
        _task: Task<()>,
    },
    Quitting {
        /// The update worker replaces the app when this closes with the process.
        _update: Option<ChildStdin>,
    },
}

impl StatusDisplayApp {
    pub(in crate::dashboard) fn quit(&mut self, cx: &mut Context<Self>) {
        self.quit_for_update(None, cx);
    }

    /// Quits after camera sleep stops and a display that it turned off wakes.
    fn quit_for_update(&mut self, update: Option<ChildStdin>, cx: &mut Context<Self>) {
        if matches!(self.exit, ExitState::Quitting { .. }) {
            return;
        }
        self.exit = ExitState::Quitting { _update: update };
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
        let prepared = cx.background_spawn(async move { prepare_app_update(&update) });
        let task = cx.spawn(async move |app, cx| {
            let started = prepared
                .await
                .and_then(PreparedAppUpdate::start_update_worker);
            let updated = app.update(cx, |app, cx| match started {
                Ok(worker) => app.quit_for_update(Some(worker), cx),
                Err(error) => {
                    log::warn!("Could not install the update: {error:#}");
                    app.exit = ExitState::Running;
                    let dialog = StatusUpdateDialog::Notice(
                        "Could not install the update",
                        Some(format!("{error:#}")),
                    );
                    app.show_dialog(dialog, cx);
                }
            });
            if let Err(error) = updated {
                log::debug!("status display closed during an update: {error:#}");
            }
        });
        self.exit = ExitState::Updating { _task: task };
    }
}
