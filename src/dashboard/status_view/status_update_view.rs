//! Check for a GitHub release and present its result in the dashboard.

#[cfg(target_os = "linux")]
use std::path::PathBuf;
#[cfg(not(target_os = "linux"))]
use std::process::ChildStdin;
use std::time::Instant;

use gpui::{App, AppContext as _, Context, Div, Entity, FontWeight, div, prelude::*, px};

#[cfg(target_os = "linux")]
use crate::app::{StatusDashboardProfile, replace_status_dashboard};
#[cfg(not(target_os = "linux"))]
use crate::platform::status_reload::{commit_app_reload, start_app_reload};
use crate::{
    dashboard::StatusExitSignal,
    platform::{
        status_release::{ReleaseCheck, ReleaseUpdate},
        status_update::{PreparedAppUpdate, prepare_app_update},
    },
    status_fonts::STATUS_SANS_FONT_FAMILY,
    wallpaper::plain_status_style,
};

use super::{
    Scale, StatusReleaseCheck, StatusTheme, StatusView, status_view_layout::control_button,
};

enum StatusProcessLaunch {
    #[cfg(target_os = "linux")]
    Reload(super::super::StatusWindowSettings, Option<PathBuf>),
    #[cfg(not(target_os = "linux"))]
    Reload,
    Install(ReleaseUpdate),
}

enum PreparedStatusProcess {
    #[cfg(target_os = "linux")]
    Reload(Box<StatusDashboardProfile>),
    #[cfg(not(target_os = "linux"))]
    Reload(ChildStdin),
    Install(PreparedAppUpdate),
}

/// Available update, progress, or result to show in the dashboard.
pub(super) enum StatusUpdateDialog {
    Available(ReleaseUpdate),
    Downloading,
    Reloading,
    Notice {
        title: &'static str,
        detail: Option<String>,
    },
}

impl StatusUpdateDialog {
    /// Show relaunch progress if a display change opens another status window.
    pub(super) fn relaunch_progress(cx: &App) -> Option<Self> {
        match cx.try_global::<StatusExitSignal>() {
            Some(StatusExitSignal::Preparing { installing: true }) => Some(Self::Downloading),
            Some(StatusExitSignal::Preparing { installing: false }) => Some(Self::Reloading),
            _ => None,
        }
    }
}

impl StatusView {
    /// Open the cached update, or show the result of a manual check.
    pub(super) fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        let check = &self.settings.release_check;
        if let Some(update) = check.read(cx).fresh_release(Instant::now()) {
            self.update_dialog = Some(StatusUpdateDialog::Available(update.clone()));
            cx.notify();
        } else {
            self.show_release_result = true;
            check.update(cx, |check, cx| check.start_release_check(cx));
        }
    }

    /// Update the version indicator and open a dialog only for a requested result.
    pub(super) fn release_check_finished(
        &mut self,
        check: Entity<StatusReleaseCheck>,
        cx: &mut Context<Self>,
    ) {
        if self.show_release_result
            && let Some(result) = check.read(cx).release_check_result()
        {
            self.show_release_result = false;
            self.update_dialog = Some(match result {
                Ok(ReleaseCheck::Available(update)) => {
                    StatusUpdateDialog::Available(update.clone())
                }
                Ok(ReleaseCheck::Unavailable) => StatusUpdateDialog::Notice {
                    title: "No public release is available",
                    detail: None,
                },
                Ok(ReleaseCheck::Current) => StatusUpdateDialog::Notice {
                    title: "You're up to date",
                    detail: Some(format!("Installed version {}", env!("CARGO_PKG_VERSION"))),
                },
                Err(error) => StatusUpdateDialog::Notice {
                    title: "Could not check for updates",
                    detail: Some(error.clone()),
                },
            });
        }
        cx.notify();
    }

    pub(super) fn close_update_dialog(&mut self, cx: &mut Context<Self>) {
        if !matches!(
            self.update_dialog,
            Some(StatusUpdateDialog::Downloading | StatusUpdateDialog::Reloading)
        ) {
            self.update_dialog = None;
            cx.notify();
        }
    }

    /// Reload the dashboard while retaining the current window on failure.
    pub(super) fn reload_app(&mut self, cx: &mut Context<Self>) {
        if self.update_dialog.is_some() {
            return;
        }
        #[cfg(target_os = "linux")]
        let launch = match self
            .controller
            .read_with(cx, |app, cx| app.status_reload_inputs(cx))
        {
            Ok((settings, state_path)) => StatusProcessLaunch::Reload(settings, state_path),
            Err(error) => {
                log::debug!("dashboard closed before reload: {error:#}");
                return;
            }
        };
        #[cfg(not(target_os = "linux"))]
        let launch = StatusProcessLaunch::Reload;
        self.launch_status_process(launch, cx);
    }

    fn install_release(&mut self, cx: &mut Context<Self>) {
        if let Some(StatusUpdateDialog::Available(update)) = &self.update_dialog {
            let current = self
                .settings
                .release_check
                .read(cx)
                .fresh_release(Instant::now());
            if current.is_some_and(|candidate| {
                candidate.version == update.version
                    && candidate.sha256 == update.sha256
                    && candidate.size == update.size
            }) {
                self.launch_status_process(StatusProcessLaunch::Install(update.clone()), cx);
            } else {
                self.update_dialog = None;
                self.check_for_updates(cx);
                cx.notify();
            }
        }
    }

    fn launch_status_process(&mut self, launch: StatusProcessLaunch, cx: &mut Context<Self>) {
        if cx.has_global::<StatusExitSignal>() {
            return;
        }
        let installing = matches!(&launch, StatusProcessLaunch::Install(_));
        if installing && !self.settings.can_relaunch {
            self.update_dialog = Some(StatusUpdateDialog::Notice {
                title: "Cannot restart from this Wayland session",
                detail: Some(
                    "This dashboard was launched with an inherited Wayland connection.".into(),
                ),
            });
            cx.notify();
            return;
        }
        cx.set_global(StatusExitSignal::Preparing { installing });
        let (dialog, failure_title) = match &launch {
            #[cfg(target_os = "linux")]
            StatusProcessLaunch::Reload(..) => {
                (StatusUpdateDialog::Reloading, "Could not reload the app")
            }
            #[cfg(not(target_os = "linux"))]
            StatusProcessLaunch::Reload => {
                (StatusUpdateDialog::Reloading, "Could not reload the app")
            }
            StatusProcessLaunch::Install(_) => {
                self.settings.release_check.update(cx, |check, cx| {
                    check.invalidate_release_metadata();
                    cx.notify();
                });
                (
                    StatusUpdateDialog::Downloading,
                    "Could not install the update",
                )
            }
        };
        self.show_release_result = false;
        self.update_dialog = Some(dialog);
        cx.notify();
        let process = cx.background_spawn(async move {
            match launch {
                #[cfg(target_os = "linux")]
                StatusProcessLaunch::Reload(settings, state_path) => {
                    StatusDashboardProfile::load_dashboard_profile(settings, state_path)
                        .map(Box::new)
                        .map(PreparedStatusProcess::Reload)
                }
                #[cfg(not(target_os = "linux"))]
                StatusProcessLaunch::Reload => {
                    start_app_reload().map(PreparedStatusProcess::Reload)
                }
                StatusProcessLaunch::Install(update) => {
                    prepare_app_update(&update).map(PreparedStatusProcess::Install)
                }
            }
        });
        let controller = self.controller.clone();
        cx.spawn(async move |_, cx| {
            let process = process.await;
            if cx.try_read_global(|state: &StatusExitSignal, _| {
                matches!(state, StatusExitSignal::Preparing { .. })
            }) != Some(true)
            {
                return;
            }
            let committed: anyhow::Result<()> = cx.update(|cx| {
                cx.remove_global::<StatusExitSignal>();
                let signal = match process? {
                    #[cfg(target_os = "linux")]
                    PreparedStatusProcess::Reload(profile) => {
                        return replace_status_dashboard(*profile, cx);
                    }
                    #[cfg(not(target_os = "linux"))]
                    PreparedStatusProcess::Reload(signal) => commit_app_reload(signal)?,
                    PreparedStatusProcess::Install(update) => update.start_update_worker()?,
                };
                cx.set_global(StatusExitSignal::Committed { _signal: signal });
                cx.quit();
                Ok(())
            });
            if let Err(error) = committed {
                log::warn!("{failure_title}: {error:#}");
                if let Err(error) = controller.update(cx, |controller, cx| {
                    controller.update_status_view(cx, |view, _, cx| {
                        view.update_dialog = Some(StatusUpdateDialog::Notice {
                            title: failure_title,
                            detail: Some(format!("{error:#}")),
                        });
                        cx.notify();
                    });
                }) {
                    log::debug!("status display closed during relaunch: {error}");
                }
            }
        })
        .detach();
    }

    pub(super) fn render_update_dialog(
        &self,
        dialog: &StatusUpdateDialog,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = StatusTheme(plain_status_style().palette);
        let s: Scale = &px;
        let (title, detail, close_label) = match dialog {
            StatusUpdateDialog::Available(update) => (
                format!("Version {} is available", update.version),
                Some("Download the build for this device and restart the app.".into()),
                Some("Cancel"),
            ),
            StatusUpdateDialog::Downloading => ("Downloading update…".into(), None, None),
            StatusUpdateDialog::Reloading => ("Reloading app…".into(), None, None),
            StatusUpdateDialog::Notice { title, detail } => {
                ((*title).into(), detail.clone(), Some("OK"))
            }
        };
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .bg(theme.background().opacity(0.68))
            .font_family(STATUS_SANS_FONT_FAMILY)
            .text_color(theme.text())
            .child(
                div()
                    .w_full()
                    .max_w(px(480.))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_5()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.panel_border())
                    .bg(theme.background())
                    .child(
                        div()
                            .text_size(px(21.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .children(detail.map(|text| {
                        div()
                            .text_size(px(15.))
                            .text_color(theme.muted())
                            .child(text)
                    }))
                    .children(close_label.map(|label| {
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .child(
                                control_button(
                                    s,
                                    theme,
                                    "close-update-dialog",
                                    label,
                                    cx.listener(|view, _, _, cx| view.close_update_dialog(cx)),
                                )
                                .h(px(44.)),
                            )
                            .when(
                                matches!(dialog, StatusUpdateDialog::Available(_)),
                                |actions| {
                                    actions.child(
                                        control_button(
                                            s,
                                            theme,
                                            "install-update",
                                            "Update and restart",
                                            cx.listener(|view, _, _, cx| view.install_release(cx)),
                                        )
                                        .h(px(44.))
                                        .border_color(theme.info().opacity(0.65))
                                        .text_color(theme.text()),
                                    )
                                },
                            )
                    })),
            )
    }
}
