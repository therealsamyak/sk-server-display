//! Share one release check between the dashboard windows in an app session.

use std::time::{Duration, Instant};

use gpui::{AppContext as _, Context, Task};
use semver::Version;

use crate::config::UpdatesConfig;
use crate::platform::release::{ReleaseCheck, ReleaseUpdate, check_display_release};

const RELEASE_CACHE_LIFETIME: Duration = Duration::from_secs(300);

/// Confirmed release availability and the metadata for the latest request.
#[derive(Default)]
pub(super) struct StatusReleaseCheck {
    updates: UpdatesConfig,
    known_version: Option<Version>,
    state: ReleaseCheckState,
}

#[derive(Default)]
enum ReleaseCheckState {
    #[default]
    Idle,
    Checking {
        _task: Task<()>,
    },
    Finished {
        result: Result<ReleaseCheck, String>,
        checked_at: Instant,
    },
}

impl StatusReleaseCheck {
    pub(super) fn new(updates: UpdatesConfig) -> Self {
        Self {
            updates,
            ..Self::default()
        }
    }

    /// Apply the saved choice. A change drops the old result and checks again.
    pub(super) fn apply_updates_config(&mut self, updates: UpdatesConfig, cx: &mut Context<Self>) {
        let release_keys = |updates: &UpdatesConfig| (updates.check, updates.release_candidates);
        if release_keys(&self.updates) == release_keys(&updates) {
            return;
        }
        *self = Self::new(updates);
        self.start_release_check(cx);
        cx.notify();
    }

    /// Whether the user wants update checks and the version button.
    pub(super) fn checks_for_updates(&self) -> bool {
        self.updates.check
    }

    /// Start a check, or reuse the check that is already running.
    pub(super) fn start_release_check(&mut self, cx: &mut Context<Self>) {
        if !self.updates.check || matches!(self.state, ReleaseCheckState::Checking { .. }) {
            return;
        }
        let release_candidates = self.updates.release_candidates;
        let check = cx.background_spawn(async move {
            check_display_release(release_candidates).map_err(|error| format!("{error:#}"))
        });
        self.state = ReleaseCheckState::Checking {
            _task: cx.spawn(async move |state, cx| {
                let result = check.await;
                if let Err(error) = state.update(cx, |state, cx| {
                    state.finish_release_check(result);
                    cx.notify();
                }) {
                    log::debug!("status display closed during release check: {error}");
                }
            }),
        };
    }

    fn finish_release_check(&mut self, result: Result<ReleaseCheck, String>) {
        if let Ok(release) = &result {
            self.known_version = match release {
                ReleaseCheck::Available(update) => Some(update.version.clone()),
                ReleaseCheck::Current | ReleaseCheck::Unavailable => None,
            };
        }
        self.state = ReleaseCheckState::Finished {
            result,
            checked_at: Instant::now(),
        };
    }

    /// The available version from the last successful release check.
    pub(super) fn known_release_version(&self) -> Option<&Version> {
        self.known_version.as_ref()
    }

    /// Result to show when a user-requested release check finishes.
    pub(super) fn release_check_result(&self) -> Option<&Result<ReleaseCheck, String>> {
        match &self.state {
            ReleaseCheckState::Finished { result, .. } => Some(result),
            _ => None,
        }
    }

    /// Discard download metadata when an install attempt starts.
    pub(super) fn invalidate_release_metadata(&mut self) {
        self.state = ReleaseCheckState::Idle;
    }

    /// The available release if its download metadata is still fresh.
    pub(super) fn fresh_release(&self, now: Instant) -> Option<&ReleaseUpdate> {
        match &self.state {
            ReleaseCheckState::Finished {
                result: Ok(ReleaseCheck::Available(update)),
                checked_at,
            } if release_check_is_fresh(*checked_at, now) => Some(update),
            _ => None,
        }
    }
}

fn release_check_is_fresh(checked_at: Instant, now: Instant) -> bool {
    now.saturating_duration_since(checked_at) < RELEASE_CACHE_LIFETIME
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_check_expires_at_the_cache_deadline() {
        let checked_at = Instant::now();
        let deadline = checked_at + RELEASE_CACHE_LIFETIME;

        assert!(release_check_is_fresh(
            checked_at,
            deadline - Duration::from_secs(1)
        ));
        assert!(!release_check_is_fresh(checked_at, deadline));
    }

    #[test]
    fn transient_failures_keep_the_known_release_version() {
        let version = Version::new(0, 2, 3);
        let mut check = StatusReleaseCheck {
            known_version: Some(version.clone()),
            ..Default::default()
        };

        check.finish_release_check(Err("network unavailable".into()));
        assert_eq!(check.known_release_version(), Some(&version));
        assert!(check.fresh_release(Instant::now()).is_none());
        assert!(matches!(check.release_check_result(), Some(Err(_))));

        check.invalidate_release_metadata();
        assert_eq!(check.known_release_version(), Some(&version));
        assert!(check.release_check_result().is_none());

        check.finish_release_check(Ok(ReleaseCheck::Current));
        assert!(check.known_release_version().is_none());
    }
}
