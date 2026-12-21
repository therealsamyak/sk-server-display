use std::time::{Duration, Instant};

use gpui::{AppContext as _, Context, Task};

use super::super::status_power::{
    DisplaySleepRefused, PresenceHold, display_power_window, set_status_display_power,
};
use super::display_sleep::{DisplayPowerResult, DisplayPowerStart};
use super::{PresencePhase, StatusPresence};

/// Wait time before a failed wake runs again while detection is off.
const WAKE_RETRY_DELAY: Duration = Duration::from_secs(10);
/// Longest wait at quit for display commands. A running Linux sleep can run a
/// display count helper and a power helper, and the wake runs one more. Each
/// helper has a ten-second deadline, plus time to reap it and poll.
const EXIT_DISPLAY_SETTLE: Duration = Duration::from_secs(33);
const EXIT_DISPLAY_POLL: Duration = Duration::from_millis(50);

/// Start of the error shown when the display does not wake.
const WAKE_ERROR_PREFIX: &str = "Could not wake the display: ";
const SLEEP_ERROR_PREFIX: &str = "Could not sleep the display: ";

impl StatusPresence {
    pub(super) fn send_display_power(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(command) = self.display_sleep.request_display_power(on) {
            self.start_display_power(command, cx);
        }
    }

    fn start_display_power(&mut self, on: bool, cx: &mut Context<Self>) {
        // A sleep can wait in the queue. Check the displays again before it
        // runs, and never start one while the app quits.
        let sleep_blocked = !on && (self.exiting || self.display_sleep_blocked(cx));
        let wake_was_owed = match self.display_sleep.start_display_power(on, sleep_blocked) {
            DisplayPowerStart::Run { wake_was_owed } => wake_was_owed,
            DisplayPowerStart::Skip { next } => {
                if let Some(next) = next {
                    self.start_display_power(next, cx);
                }
                return;
            }
        };
        self.wake_retry = None;
        let window = display_power_window(cx);
        let change = cx.background_spawn(set_status_display_power(on, window));
        cx.spawn(async move |presence, cx| {
            let result = change.await;
            if let Err(error) = presence.update(cx, |presence, cx| {
                presence.finish_display_power(on, wake_was_owed, result, cx)
            }) {
                log::debug!("camera sleep closed: {error}");
            }
        })
        .detach();
    }

    /// Reports a finished display command and starts the next queued one.
    fn finish_display_power(
        &mut self,
        on: bool,
        wake_was_owed: bool,
        result: anyhow::Result<()>,
        cx: &mut Context<Self>,
    ) {
        let outcome = match &result {
            Ok(()) => DisplayPowerResult::Done,
            Err(error) if !on && error.is::<DisplaySleepRefused>() => DisplayPowerResult::Refused,
            Err(_) => DisplayPowerResult::Failed,
        };
        if let Err(error) = result {
            let prefix = if on {
                WAKE_ERROR_PREFIX
            } else {
                SLEEP_ERROR_PREFIX
            };
            let text = format!("{prefix}{error:#}.");
            let refused = outcome == DisplayPowerResult::Refused;
            // A failed wake repeats each frame. Log each new error once.
            if self.display_error.as_ref() != Some(&text) {
                let level = if refused {
                    log::Level::Info
                } else {
                    log::Level::Warn
                };
                log::log!(level, "{text}");
            }
            if refused {
                // The sleep command did not run, so the display stays on.
                self.cancel_display_sleep(text, cx);
            } else {
                self.display_error = Some(text);
                if on {
                    // The display can still be dark. Try again until a wake
                    // succeeds, whether or not the camera sees a person.
                    self.schedule_wake_retry(cx);
                } else if let Some(tracker) = self.tracker.as_mut().filter(|tracker| tracker.asleep)
                {
                    // The sleep can still take effect late. Keep the display on;
                    // the queue sends a wake to settle it.
                    tracker.cancel_sleep(Instant::now());
                    self.set_power_hold(PresenceHold::Awake, cx);
                }
            }
        } else if on
            && self
                .display_error
                .as_deref()
                .is_some_and(|error| error.starts_with(WAKE_ERROR_PREFIX))
        {
            // The display is on again. Remove an earlier wake error.
            self.display_error = None;
        }
        if let Some(next) = self
            .display_sleep
            .finish_display_power(on, wake_was_owed, outcome)
        {
            self.start_display_power(next, cx);
        }
        cx.notify();
    }

    /// Stops camera sleep before the app quits, and wakes the display if a
    /// sleep reached it or is still running. The returned task ends once no
    /// display command runs, or after [`EXIT_DISPLAY_SETTLE`].
    ///
    /// A replacement process, such as an installed update, has no record of
    /// the sleep, so it would not wake the display for a returning person.
    /// The wake waits in the display command queue behind a running sleep, so
    /// a sleep never lands after it. The UI keeps running while it waits,
    /// which a Windows sleep needs to finish.
    pub(crate) fn settle_display_for_exit(&mut self, cx: &mut Context<Self>) -> Task<()> {
        self.exiting = true;
        self.stop_presence_detection(PresencePhase::Off, cx);
        self.wake_retry = None;
        cx.spawn(async move |presence, cx| {
            let deadline = Instant::now() + EXIT_DISPLAY_SETTLE;
            while presence
                .read_with(cx, |presence, _| presence.display_sleep.command_running())
                .unwrap_or(false)
            {
                if Instant::now() >= deadline {
                    log::warn!("quitting before the display command finished");
                    return;
                }
                cx.background_executor().timer(EXIT_DISPLAY_POLL).await;
            }
        })
    }

    /// Best-effort wake for a quit that skips [`Self::settle_display_for_exit`],
    /// such as Quit from the macOS Dock. GPUI waits only briefly for it, so it
    /// runs only when no display command is running.
    pub(super) fn wake_on_native_quit(
        &mut self,
        cx: &mut Context<Self>,
    ) -> impl std::future::Future<Output = ()> + use<> {
        let needed = !self.exiting
            && self.display_sleep.wake_owed()
            && !self.display_sleep.command_running();
        // `caffeinate` runs longer than GPUI waits at quit, so only start it.
        #[cfg(target_os = "macos")]
        let wake = needed.then(|| {
            cx.background_spawn(async { super::super::status_power::start_status_display_wake() })
        });
        #[cfg(not(target_os = "macos"))]
        let wake = needed.then(|| {
            let window = display_power_window(cx);
            cx.background_spawn(set_status_display_power(true, window))
        });
        async move {
            if let Some(wake) = wake
                && let Err(error) = wake.await
            {
                log::warn!("could not wake the display before quitting: {error:#}");
            }
        }
    }

    /// Tries a failed wake again later, until a wake succeeds or a new
    /// display command runs.
    fn schedule_wake_retry(&mut self, cx: &mut Context<Self>) {
        self.wake_retry = Some(cx.spawn(async move |presence, cx| {
            cx.background_executor().timer(WAKE_RETRY_DELAY).await;
            if let Err(error) = presence.update(cx, |presence, cx| {
                if presence.display_sleep.wake_owed() {
                    presence.send_display_power(true, cx);
                }
            }) {
                log::debug!("camera sleep closed: {error}");
            }
        }));
    }
}
