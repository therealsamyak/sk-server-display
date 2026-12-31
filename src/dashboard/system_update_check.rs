//! Repeats the checks for system updates in the background for the dashboard windows.

use std::time::Duration;

use anyhow::anyhow;
use futures_lite::future::race;
use gpui::{AppContext as _, AsyncApp, Context, Task};

use crate::platform::{SystemUpdateNotice, check_available_update, check_waiting_restart};

/// Lets the dashboard and its first readings load before the first check.
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(5);
const RESTART_CHECK_INTERVAL: Duration = Duration::from_secs(30 * 60);
/// Restart checks for each check of available updates, which then runs every 6 hours.
const RESTART_CHECKS_PER_UPDATE_CHECK: u32 = 12;

/// The system service that answers a check can hang. The available updates can
/// need a download of package lists.
const RESTART_CHECK_LIMIT: Duration = Duration::from_secs(60);
const UPDATE_CHECK_LIMIT: Duration = Duration::from_secs(5 * 60);

type SystemUpdateResult = anyhow::Result<Option<SystemUpdateNotice>>;

/// The system update that waits for the user, from the last successful checks.
#[derive(Default)]
pub(super) struct StatusSystemUpdateCheck {
    waiting_restart: Option<SystemUpdateNotice>,
    available_update: Option<SystemUpdateNotice>,
    /// Repeats the checks. `None` while the feature is off.
    checks: Option<Task<anyhow::Result<()>>>,
}

/// A failed check keeps the last notice.
fn record_check(notice: &mut Option<SystemUpdateNotice>, result: SystemUpdateResult) {
    match result {
        Ok(checked) => *notice = checked,
        Err(error) => log::warn!("could not check for system updates: {error:#}"),
    }
}

/// Ends a check that takes too long as a failed one.
async fn limit_check(
    check: Task<SystemUpdateResult>,
    limit: Duration,
    cx: &AsyncApp,
) -> SystemUpdateResult {
    let timer = cx.background_executor().timer(limit);
    race(check, async {
        timer.await;
        Err(anyhow!("the system did not answer in time"))
    })
    .await
}

/// Checks for a waiting restart off the UI thread.
pub(super) async fn check_restart_in_background(cx: &AsyncApp) -> SystemUpdateResult {
    let check = cx.background_spawn(check_waiting_restart());
    limit_check(check, RESTART_CHECK_LIMIT, cx).await
}

impl StatusSystemUpdateCheck {
    pub(super) fn new(enabled: bool, cx: &mut Context<Self>) -> Self {
        let mut state = Self::default();
        state.set_system_update_checks(enabled, cx);
        state
    }

    /// Starts the repeated checks, or ends them and hides their notice.
    pub(super) fn set_system_update_checks(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.checks_system_updates() != enabled {
            *self = Self {
                checks: enabled.then(|| Self::repeat_system_update_checks(cx)),
                ..Self::default()
            };
            cx.notify();
        }
    }

    fn repeat_system_update_checks(cx: &mut Context<Self>) -> Task<anyhow::Result<()>> {
        cx.spawn(async move |state, cx| {
            cx.background_executor().timer(FIRST_CHECK_DELAY).await;
            for count in (0..RESTART_CHECKS_PER_UPDATE_CHECK).cycle() {
                let restart = check_restart_in_background(cx).await;
                state.update(cx, |state, cx| state.finish_restart_check(restart, cx))?;
                if count == 0 {
                    let check = cx.background_spawn(check_available_update());
                    let available = limit_check(check, UPDATE_CHECK_LIMIT, cx).await;
                    state.update(cx, |state, cx| {
                        record_check(&mut state.available_update, available);
                        cx.notify();
                    })?;
                }
                cx.background_executor().timer(RESTART_CHECK_INTERVAL).await;
            }
            Ok(())
        })
    }

    /// Whether the user wants the checks and the button.
    pub(super) fn checks_system_updates(&self) -> bool {
        self.checks.is_some()
    }

    /// A waiting restart comes before an available update.
    pub(super) fn system_update_notice(&self) -> Option<&SystemUpdateNotice> {
        let restart = self.waiting_restart.as_ref();
        restart.or(self.available_update.as_ref())
    }

    pub(super) fn finish_restart_check(
        &mut self,
        result: SystemUpdateResult,
        cx: &mut Context<Self>,
    ) {
        // A late result must not bring the button back.
        if self.checks_system_updates() {
            record_check(&mut self.waiting_restart, result);
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_check_keeps_the_notice_and_a_restart_comes_first() {
        let available = SystemUpdateNotice::Available {
            titles: vec!["linux 1 → 2".into()],
            has_update_screen: true,
        };
        let restart = SystemUpdateNotice::RestartWaiting { installs: false };
        let mut check = StatusSystemUpdateCheck::default();
        record_check(&mut check.available_update, Ok(Some(available.clone())));
        assert_eq!(check.system_update_notice(), Some(&available));
        record_check(&mut check.waiting_restart, Ok(Some(restart.clone())));
        record_check(&mut check.waiting_restart, Err(anyhow!("access denied")));
        assert_eq!(check.system_update_notice(), Some(&restart));
        record_check(&mut check.waiting_restart, Ok(None));
        assert_eq!(check.system_update_notice(), Some(&available));
    }
}
