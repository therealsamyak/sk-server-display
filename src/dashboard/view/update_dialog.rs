//! The dialog for updates of this app and of the system, and for failed actions.

use std::time::Instant;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FocusHandle, FontWeight, IntoElement,
    KeyDownEvent, Stateful, Window, div, prelude::*, px,
};

use super::{StatusView, layout::StatusControls};
use crate::{
    dashboard::{
        elements::{centered_row, status_text},
        release_check::StatusReleaseCheck,
        system_update_check::{StatusSystemUpdateCheck, check_restart_in_background},
        theme::StatusTheme,
    },
    fonts::STATUS_SANS_FONT_FAMILY,
    platform::{
        SystemRestartError, SystemUpdateNotice, open_system_update_screen,
        release::{ReleaseCheck, ReleaseUpdate},
        restart_for_system_update,
    },
    wallpaper::PLAIN_STATUS_STYLE,
};

const SHOWN_UPDATE_TITLES: usize = 3;
const RESTART_FAILED_TITLE: &str = "Could not restart";

pub(in crate::dashboard) enum StatusUpdateDialog {
    /// Update of this app.
    Available(ReleaseUpdate),
    Downloading,
    /// System update that waits for the user.
    SystemUpdate(SystemUpdateNotice),
    /// The dashboard asks the system for the restart.
    SystemRestarting,
    Notice(&'static str, Option<String>),
}

/// Keyboard focus of the dialog.
pub(super) struct UpdateDialogFocus {
    /// Holds focus while the dialog has no button.
    dialog: FocusHandle,
    close: FocusHandle,
    action: FocusHandle,
    /// Focus to give back when the dialog closes.
    previous: Option<FocusHandle>,
}

impl UpdateDialogFocus {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            dialog: cx.focus_handle(),
            close: cx.focus_handle().tab_stop(true),
            action: cx.focus_handle().tab_stop(true),
            previous: None,
        }
    }
}

struct DialogText {
    title: String,
    detail: Option<String>,
    buttons: DialogButtons,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum DialogButtons {
    /// The user must wait.
    None,
    Close(&'static str),
    CloseOrAct(&'static str, &'static str),
}

impl StatusUpdateDialog {
    fn dialog_text(&self) -> DialogText {
        let (title, detail, buttons) = match self {
            Self::Available(update) => (
                format!("Version {} is available", update.version),
                Some("Download the build for this device and restart the app.".into()),
                DialogButtons::CloseOrAct("Cancel", "Update and restart"),
            ),
            Self::Downloading => ("Downloading update…".into(), None, DialogButtons::None),
            Self::SystemUpdate(notice) => return system_update_text(notice),
            Self::SystemRestarting => ("Requesting the restart…".into(), None, DialogButtons::None),
            Self::Notice(title, detail) => {
                ((*title).into(), detail.clone(), DialogButtons::Close("OK"))
            }
        };
        DialogText {
            title,
            detail,
            buttons,
        }
    }
}

fn system_update_text(notice: &SystemUpdateNotice) -> DialogText {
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
            DialogText {
                title: "System update ready".into(),
                detail: Some(format!(
                    "{reason} Save open work in other apps first. You may need to unlock the \
                     screen afterwards."
                )),
                buttons: DialogButtons::CloseOrAct("Later", action),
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
            DialogText {
                title: "System update available".into(),
                detail: Some(detail),
                buttons: if *has_update_screen {
                    DialogButtons::CloseOrAct("Close", "Open system updates")
                } else {
                    DialogButtons::Close("Close")
                },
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
    pub(in crate::dashboard) fn show_dialog(
        &mut self,
        dialog: StatusUpdateDialog,
        cx: &mut Context<Self>,
    ) {
        self.dialog = Some(dialog);
        // A late result of a release check must not replace this dialog.
        self.release_request = None;
        cx.notify();
    }

    /// Closes the dialog, unless the user must wait for it.
    pub(super) fn close_dialog(&mut self, cx: &mut Context<Self>) {
        self.dialog
            .take_if(|dialog| dialog.dialog_text().buttons != DialogButtons::None);
        cx.notify();
    }

    /// Keep focus in an open dialog, starting on the button that closes it, and
    /// give it back when the dialog closes.
    pub(super) fn sync_dialog_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = &mut self.dialog_focus;
        let held = [&focus.dialog, &focus.close, &focus.action]
            .iter()
            .any(|handle| handle.is_focused(window));
        let Some(dialog) = &self.dialog else {
            let previous = focus.previous.take();
            if held {
                let previous = previous.as_ref().unwrap_or(&self.focus_handle);
                previous.focus(window, cx);
            }
            return;
        };
        if !held {
            focus.previous = window.focused(cx);
        }
        let target = match dialog.dialog_text().buttons {
            DialogButtons::None => &focus.dialog,
            DialogButtons::CloseOrAct(..) if focus.action.is_focused(window) => return,
            DialogButtons::Close(_) | DialogButtons::CloseOrAct(..) => &focus.close,
        };
        target.focus(window, cx);
    }

    fn dialog_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event.keystroke.key.as_str() {
            // The dashboard's Escape binding is off while Settings is open.
            "escape" => self.close_dialog(cx),
            // With two buttons at most, Tab and Shift-Tab both pick the other. A
            // dialog without an action takes the focus back.
            "tab" if self.dialog_focus.action.is_focused(window) => {
                self.dialog_focus.close.focus(window, cx);
            }
            "tab" => self.dialog_focus.action.focus(window, cx),
            _ => return,
        }
        window.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn render_dialog(
        &self,
        dialog: &StatusUpdateDialog,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = StatusTheme(PLAIN_STATUS_STYLE.palette);
        let controls = StatusControls {
            s: &px,
            theme,
            button_width: None,
        };
        let text = dialog.dialog_text();
        let close = |label| {
            let close = cx.listener(|view, _, _, cx| view.close_dialog(cx));
            controls
                .control_button("close-update-dialog", label, close)
                .track_focus(&self.dialog_focus.close)
                .focus_visible(|style| style.border_color(theme.text()))
        };
        let act = |label| {
            let act = cx.listener(|view, _, window, cx| view.confirm_dialog(window, cx));
            controls
                .control_button("confirm-update-dialog", label, act)
                .track_focus(&self.dialog_focus.action)
                .focus_visible(|style| style.border_color(theme.text()))
                .border_color(theme.info().opacity(0.65))
                .text_color(theme.text())
        };
        let buttons: Vec<Stateful<Div>> = match text.buttons {
            DialogButtons::None => Vec::new(),
            DialogButtons::Close(label) => vec![close(label)],
            DialogButtons::CloseOrAct(label, action) => vec![close(label), act(action)],
        };
        let title = div()
            .text_size(px(21.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(text.title);
        let detail = text
            .detail
            .map(|detail| status_text(px(15.), theme.muted()).child(detail));
        div()
            .id("update-dialog")
            .track_focus(&self.dialog_focus.dialog)
            .on_key_down(cx.listener(Self::dialog_key_down))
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
                    .child(title)
                    .children(detail)
                    .when(!buttons.is_empty(), |dialog| {
                        dialog.child(centered_row().justify_end().gap_2().children(buttons))
                    }),
            )
            .into_any_element()
    }

    /// Runs the action button of the open dialog.
    fn confirm_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.dialog {
            Some(StatusUpdateDialog::Available(update)) => {
                self.install_release(update.clone(), window, cx);
            }
            Some(StatusUpdateDialog::SystemUpdate(SystemUpdateNotice::RestartWaiting {
                installs,
            })) => self.confirm_system_restart(*installs, window, cx),
            Some(StatusUpdateDialog::SystemUpdate(SystemUpdateNotice::Available { .. })) => {
                self.close_dialog(cx);
                // A fullscreen dashboard stays in front of other windows.
                self.set_fullscreen(false, cx);
                cx.defer(|cx| open_system_update_screen(cx));
            }
            Some(
                StatusUpdateDialog::Downloading
                | StatusUpdateDialog::SystemRestarting
                | StatusUpdateDialog::Notice(..),
            )
            | None => {}
        }
    }

    fn install_release(
        &mut self,
        update: ReleaseUpdate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let check = self.parts.release_check.read(cx);
        let current = check.fresh_release(Instant::now());
        if current.is_some_and(|current| {
            (&current.version, &current.sha256, current.size)
                == (&update.version, &update.sha256, update.size)
        }) {
            self.update_app(cx, |app, cx| app.install_update(update, cx));
        } else {
            // A different release can replace this one. Start on Cancel again.
            self.dialog_focus.close.focus(window, cx);
            self.dialog = None;
            self.check_for_updates(cx);
            cx.notify();
        }
    }

    /// Open the cached update, or show the result of a new check.
    pub(super) fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        let check = self.parts.release_check.clone();
        if let Some(update) = check.read(cx).fresh_release(Instant::now()) {
            let dialog = StatusUpdateDialog::Available(update.clone());
            return self.show_dialog(dialog, cx);
        }
        self.release_request = Some(cx.observe(&check, Self::show_release_result));
        check.update(cx, StatusReleaseCheck::start_release_check);
    }

    #[expect(
        clippy::needless_pass_by_value,
        reason = "GPUI passes the observed entity by value"
    )]
    fn show_release_result(&mut self, check: Entity<StatusReleaseCheck>, cx: &mut Context<Self>) {
        let Some(result) = check.read(cx).release_check_result() else {
            return;
        };
        let dialog = match result {
            Ok(ReleaseCheck::Available(update)) => StatusUpdateDialog::Available(update.clone()),
            Ok(ReleaseCheck::Unavailable) => {
                StatusUpdateDialog::Notice("No public release is available", None)
            }
            Ok(ReleaseCheck::Current) => StatusUpdateDialog::Notice(
                "You're up to date",
                Some(format!("Installed version {}", env!("CARGO_PKG_VERSION"))),
            ),
            Err(error) => {
                StatusUpdateDialog::Notice("Could not check for updates", Some(error.clone()))
            }
        };
        self.show_dialog(dialog, cx);
    }

    /// Opens the dialog for the system update that waits.
    pub(super) fn open_system_update_dialog(&mut self, cx: &mut Context<Self>) {
        let check = self.parts.system_update_check.read(cx);
        if let Some(notice) = check.system_update_notice() {
            self.show_dialog(StatusUpdateDialog::SystemUpdate(notice.clone()), cx);
        }
    }

    /// Closes the dialog for a waiting update if the user turned the checks off.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "GPUI passes the observed entity by value"
    )]
    pub(super) fn system_update_check_changed(
        &mut self,
        check: Entity<StatusSystemUpdateCheck>,
        cx: &mut Context<Self>,
    ) {
        if !check.read(cx).checks_system_updates() {
            self.dialog
                .take_if(|dialog| matches!(dialog, StatusUpdateDialog::SystemUpdate(_)));
        }
        cx.notify();
    }

    /// Checks again whether the system still needs the confirmed restart, and
    /// then requests it.
    fn confirm_system_restart(
        &mut self,
        installs: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_dialog(StatusUpdateDialog::SystemRestarting, cx);
        // The next dialog can have other buttons. Do not start on its action.
        self.dialog_focus.dialog.focus(window, cx);
        cx.spawn(async move |view, cx| {
            let state = check_restart_in_background(cx).await;
            let confirmed = SystemUpdateNotice::RestartWaiting { installs };
            let restart = if matches!(&state, Ok(Some(notice)) if *notice == confirmed) {
                let restart = restart_for_system_update(installs);
                Some(cx.background_spawn(restart).await)
            } else {
                None
            };
            if let Some(Err(error)) = &restart {
                log::warn!("could not restart for a system update: {error:?}");
            }
            if let Err(error) = view.update(cx, |view, cx| {
                if matches!(restart, Some(Ok(()))) {
                    // Show the questions of other apps about unsaved work.
                    view.set_fullscreen(false, cx);
                }
                if matches!(view.dialog, Some(StatusUpdateDialog::SystemRestarting)) {
                    view.show_dialog(restart_result_dialog(&state, restart), cx);
                }
                view.parts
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

    #[test]
    fn system_update_dialog_shows_three_titles_and_only_possible_actions() {
        let available = |count, has_update_screen| SystemUpdateNotice::Available {
            titles: (1..=count).map(|n| format!("Update {n}")).collect(),
            has_update_screen,
        };
        let restart = |installs| SystemUpdateNotice::RestartWaiting { installs };
        let act = DialogButtons::CloseOrAct;
        let open = act("Close", "Open system updates");
        for (notice, start, buttons) in [
            (available(1, true), "Update 1\n\n", open),
            (available(3, true), "Update 1\nUpdate 2\nUpdate 3\n\n", open),
            (
                available(5, false),
                "Update 1\nUpdate 2\nUpdate 3\nand 2 more\n\n",
                DialogButtons::Close("Close"),
            ),
            (
                restart(true),
                "The system",
                act("Later", "Update and restart"),
            ),
            (restart(false), "The update", act("Later", "Restart")),
        ] {
            let text = system_update_text(&notice);
            assert!(text.detail.unwrap().starts_with(start), "{start}");
            assert_eq!(text.buttons, buttons);
        }
    }

    #[test]
    fn restart_result_uses_the_new_state() {
        let ready = |installs| Ok(Some(SystemUpdateNotice::RestartWaiting { installs }));
        let refused = SystemRestartError::OtherUserSignedIn;
        for (state, restart, title, part) in [
            (
                ready(true),
                Some(Ok(())),
                "Restart requested",
                "open and the update installs",
            ),
            (
                ready(false),
                Some(Ok(())),
                "Restart requested",
                "stays open. Press",
            ),
            (
                ready(true),
                Some(Err(refused)),
                RESTART_FAILED_TITLE,
                "Another user",
            ),
            (Ok(None), None, "No restart needed", "No system update"),
            (
                Err(anyhow::anyhow!("denied")),
                None,
                RESTART_FAILED_TITLE,
                "Try again later.",
            ),
        ] {
            let StatusUpdateDialog::Notice(shown, detail) = restart_result_dialog(&state, restart)
            else {
                panic!("expected a result without an action");
            };
            assert_eq!(shown, title);
            assert!(detail.unwrap().contains(part), "{part}");
        }
        // A changed update needs a new confirmation.
        assert!(matches!(
            restart_result_dialog(&ready(true), None),
            StatusUpdateDialog::SystemUpdate(SystemUpdateNotice::RestartWaiting { .. })
        ));
    }
}
