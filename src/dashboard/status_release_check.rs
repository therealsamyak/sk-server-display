//! Share one release check between the dashboard windows in an app session.

use gpui::{AppContext as _, Context, Task};

use crate::platform::status_release::{ReleaseCheck, ReleaseUpdate, check_display_release};

/// Latest release check and its in-flight task.
#[derive(Default)]
pub(super) enum StatusReleaseCheck {
    #[default]
    Idle,
    Checking {
        _task: Task<()>,
    },
    Finished(Result<ReleaseCheck, String>),
}

impl StatusReleaseCheck {
    /// Start a check, or reuse the check that is already running.
    pub(super) fn start_release_check(&mut self, cx: &mut Context<Self>) {
        if matches!(self, Self::Checking { .. }) {
            return;
        }
        let check = cx.background_spawn(async {
            check_display_release().map_err(|error| format!("{error:#}"))
        });
        *self = Self::Checking {
            _task: cx.spawn(async move |state, cx| {
                let result = check.await;
                if let Err(error) = state.update(cx, |state, cx| {
                    *state = Self::Finished(result);
                    cx.notify();
                }) {
                    log::debug!("status display closed during release check: {error}");
                }
            }),
        };
    }

    /// The latest verified release for this device, if one is available.
    pub(super) fn available_release(&self) -> Option<&ReleaseUpdate> {
        match self {
            Self::Finished(Ok(ReleaseCheck::Available(update))) => Some(update),
            Self::Idle | Self::Checking { .. } | Self::Finished(_) => None,
        }
    }
}
