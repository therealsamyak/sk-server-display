//! Dialog for a waiting system update, and its restart.

use gpui::{AppContext as _, Context, Entity, Window};

use super::{StatusUpdateDialog, UpdateDialogText};
use crate::{
    dashboard::{
        system_update_check::{StatusSystemUpdateCheck, check_restart_in_background},
        view::{StatusView, ToggleFullscreen},
    },
    platform::{
        SystemRestartError, SystemUpdateNotice, open_system_update_screen,
        restart_for_system_update,
    },
};

const SHOWN_UPDATE_TITLES: usize = 3;
const RESTART_FAILED_TITLE: &str = "Could not restart";

/// Title, text and buttons for a waiting system update.
pub(super) fn system_update_dialog_text(notice: &SystemUpdateNotice) -> UpdateDialogText {
    match notice {
        SystemUpdateNotice::RestartWaiting { installs } => {
            let (reason, action) = if *installs {
                (
                    "The system installs the update during the restart.",
                    "Update and restart",
                )
            } else {
                ("The update is installed and needs a restart.", "Restart")
            };
            UpdateDialogText {
                title: "System update ready".into(),
                detail: Some(format!(
                    "{reason} Save open work in other apps first. You may need to unlock the \
                     screen afterwards."
                )),
                close_label: Some("Later"),
                action_label: Some(action),
            }
        }
        SystemUpdateNotice::Available {
            titles,
            has_update_screen,
        } => {
            let shown = titles.len().min(SHOWN_UPDATE_TITLES);
            let mut detail = titles[..shown].join("\n");
            if titles.len() > shown {
                detail += &format!("\nand {} more", titles.len() - shown);
            }
            detail += if cfg!(target_os = "windows") {
                "\n\nWindows usually downloads and installs updates by itself. The System update \
                 button then offers the restart."
            } else if *has_update_screen {
                "\n\nInstall it with the update app of your system."
            } else {
                "\n\nInstall it with the package manager of your system."
            };
            UpdateDialogText {
                title: "System update available".into(),
                detail: Some(detail),
                close_label: Some("Close"),
                action_label: has_update_screen.then_some("Open system updates"),
            }
        }
    }
}

/// What to show after a restart request. `state` is the result of the check
/// right before it, and `restart` is the answer if the app asked for a restart.
fn restart_result_dialog(
    state: &anyhow::Result<Option<SystemUpdateNotice>>,
    restart: Option<Result<(), SystemRestartError>>,
) -> StatusUpdateDialog {
    let (title, detail) = match (restart, state) {
        (Some(Ok(())), state) => {
            let installs = matches!(
                state,
                Ok(Some(SystemUpdateNotice::RestartWaiting { installs: true }))
            );
            let later = if installs {
                " and the update installs at the next restart"
            } else {
                ""
            };
            (
                "Restart requested",
                format!(
                    "Other apps can ask about unsaved work first. If you cancel the restart, the \
                     dashboard stays open{later}. Press F11 for fullscreen."
                ),
            )
        }
        (Some(Err(error)), _) => (RESTART_FAILED_TITLE, error.restart_error_text()),
        (None, Ok(Some(notice))) => return StatusUpdateDialog::SystemUpdate(notice.clone()),
        (None, Ok(None)) => (
            "No restart needed",
            "No system update waits for a restart.".into(),
        ),
        (None, Err(_)) => (
            RESTART_FAILED_TITLE,
            "The dashboard could not check the system update. Try again later.".into(),
        ),
    };
    StatusUpdateDialog::Notice(title, Some(detail))
}

impl StatusView {
    /// Opens the dialog for the system update that waits.
    pub(in super::super) fn open_system_update_dialog(&mut self, cx: &mut Context<Self>) {
        let check = self.settings.system_update_check.read(cx);
        if let Some(notice) = check.system_update_notice() {
            self.update_dialog = Some(StatusUpdateDialog::SystemUpdate(notice.clone()));
            // A late result of the app update check must not replace this dialog.
            self.show_release_result = false;
            cx.notify();
        }
    }

    /// Closes the dialog for a waiting update if the user turned the checks off.
    pub(in super::super) fn system_update_check_changed(
        &mut self,
        check: Entity<StatusSystemUpdateCheck>,
        cx: &mut Context<Self>,
    ) {
        if matches!(
            self.update_dialog,
            Some(StatusUpdateDialog::SystemUpdate(_))
        ) && !check.read(cx).checks_system_updates()
        {
            self.close_update_dialog(cx);
        }
        cx.notify();
    }

    /// Shows the update screen of the system.
    pub(super) fn show_system_update_screen(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_update_dialog(cx);
        self.uncover_other_windows(window, cx);
        open_system_update_screen(cx);
    }

    /// A fullscreen dashboard stays in front of other windows, so it becomes a
    /// normal window.
    fn uncover_other_windows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.status_is_fullscreen(window) {
            self.toggle_fullscreen(&ToggleFullscreen, window, cx);
        }
    }

    /// Checks again whether the system still needs the confirmed restart, and
    /// then requests it.
    pub(super) fn confirm_system_restart(
        &mut self,
        installs: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.update_dialog = Some(StatusUpdateDialog::SystemRestarting);
        // The next dialog can have other buttons. Do not start on its action.
        self.update_focus.dialog.focus(window, cx);
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let state = check_restart_in_background(cx).await;
            let confirmed = SystemUpdateNotice::RestartWaiting { installs };
            let restart = match &state {
                Ok(Some(notice)) if *notice == confirmed => {
                    let restart = restart_for_system_update(installs);
                    Some(cx.background_spawn(restart).await)
                }
                _ => None,
            };
            if let Some(Err(error)) = &restart {
                log::warn!("could not restart for a system update: {error:?}");
            }
            if let Err(error) = view.update_in(cx, |view, window, cx| {
                if matches!(restart, Some(Ok(()))) {
                    // Show the questions of other apps about unsaved work.
                    view.uncover_other_windows(window, cx);
                }
                if matches!(
                    view.update_dialog,
                    Some(StatusUpdateDialog::SystemRestarting)
                ) {
                    view.update_dialog = Some(restart_result_dialog(&state, restart));
                    cx.notify();
                }
                view.settings
                    .system_update_check
                    .update(cx, |check, cx| check.finish_restart_check(state, cx));
            }) {
                log::debug!("status display closed during the restart request: {error}");
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn available(count: usize, has_update_screen: bool) -> SystemUpdateNotice {
        SystemUpdateNotice::Available {
            titles: (1..=count).map(|n| format!("Update {n}")).collect(),
            has_update_screen,
        }
    }

    #[test]
    fn available_update_dialog_counts_the_titles_that_it_leaves_out() {
        let detail = |count| {
            let text = system_update_dialog_text(&available(count, true));
            text.detail.unwrap()
        };
        assert!(detail(1).starts_with("Update 1\n\n"));
        assert!(detail(3).starts_with("Update 1\nUpdate 2\nUpdate 3\n\n"));
        assert!(detail(5).starts_with("Update 1\nUpdate 2\nUpdate 3\nand 2 more\n\n"));
    }

    #[test]
    fn system_update_dialog_offers_only_possible_actions() {
        let action = |notice| system_update_dialog_text(&notice).action_label;
        let restart = |installs| SystemUpdateNotice::RestartWaiting { installs };
        assert_eq!(action(restart(true)), Some("Update and restart"));
        assert_eq!(action(restart(false)), Some("Restart"));
        assert_eq!(action(available(1, true)), Some("Open system updates"));
        assert_eq!(action(available(1, false)), None);
    }

    #[test]
    fn restart_result_uses_the_new_state() {
        let notice = |state, restart| match restart_result_dialog(&state, restart) {
            StatusUpdateDialog::Notice(title, detail) => (title, detail.unwrap()),
            _ => panic!("expected a result without an action"),
        };
        let ready = || Ok(Some(SystemUpdateNotice::RestartWaiting { installs: true }));
        let (title, detail) = notice(ready(), Some(Ok(())));
        assert_eq!(title, "Restart requested");
        assert!(detail.contains("installs at the next restart"));
        let installed = Ok(Some(SystemUpdateNotice::RestartWaiting { installs: false }));
        assert!(!notice(installed, Some(Ok(()))).1.contains("installs"));
        let (title, detail) = notice(ready(), Some(Err(SystemRestartError::OtherUserSignedIn)));
        assert_eq!(title, RESTART_FAILED_TITLE);
        assert!(detail.contains("Another user"));
        assert_eq!(notice(Ok(None), None).0, "No restart needed");
        let (title, detail) = notice(Err(anyhow::anyhow!("access denied")), None);
        assert_eq!(title, RESTART_FAILED_TITLE);
        assert!(!detail.contains("access denied"));
        // A changed update needs a new confirmation.
        assert!(matches!(
            restart_result_dialog(&ready(), None),
            StatusUpdateDialog::SystemUpdate(SystemUpdateNotice::RestartWaiting { .. })
        ));
    }
}
