use std::time::{Duration, Instant};

use gpui::{AppContext as _, Context, Task};

use super::super::status_power::{
    DisplaySleepRefused, PresenceHold, display_power_window, set_status_display_power,
};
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

/// Serializes display power commands, so the latest request wins.
///
/// One command runs at a time. A request during a command waits. When the
/// command finishes, the queue sends the latest request if it differs, so a
/// wake after a slow sleep always reaches the display last.
#[derive(Debug, Default)]
pub(super) struct DisplayPowerQueue {
    /// Latest requested display power: `true` is on.
    desired: Option<bool>,
    /// Whether a command is running.
    in_flight: bool,
}

impl DisplayPowerQueue {
    /// Records a request. Returns the command to start now, if none runs.
    fn request_display_power(&mut self, on: bool) -> Option<bool> {
        self.desired = Some(on);
        (!std::mem::replace(&mut self.in_flight, true)).then_some(on)
    }

    /// Settles a sleep refused before its command ran: the display stays on,
    /// and a queued wake is dropped. Returns a wake to start only when an
    /// earlier sleep can still keep the display dark.
    fn refuse_display_sleep(&mut self, wake_owed: bool) -> Option<bool> {
        self.desired = Some(true);
        self.finish_display_power(!wake_owed)
    }

    /// Marks the running command done. Returns the next command to start.
    fn finish_display_power(&mut self, finished: bool) -> Option<bool> {
        let next = self.desired.filter(|&desired| desired != finished);
        self.in_flight = next.is_some();
        next
    }
}

/// True when a sleep reached the display or is running, so stopping camera
/// sleep must wake it. A sleep that waits for the system hold never ran.
pub(super) fn display_may_be_dark(wake_owed: bool, sleep_pending: bool) -> bool {
    wake_owed && !sleep_pending
}

impl StatusPresence {
    pub(super) fn send_display_power(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(command) = self.display_power.request_display_power(on) {
            self.start_display_power(command, cx);
        }
    }

    fn start_display_power(&mut self, on: bool, cx: &mut Context<Self>) {
        // A sleep can wait in the queue. Check the displays again before it
        // runs, and never start one while the app quits.
        if !on && (self.exiting || self.display_sleep_blocked(cx)) {
            if let Some(next) = self.display_power.finish_display_power(on) {
                self.start_display_power(next, cx);
            }
            return;
        }
        let wake_was_owed = self.wake_owed;
        if !on {
            self.wake_owed = true;
        }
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
        if let Err(error) = result {
            let prefix = if on {
                WAKE_ERROR_PREFIX
            } else {
                SLEEP_ERROR_PREFIX
            };
            let text = format!("{prefix}{error:#}.");
            let refused = !on && error.is::<DisplaySleepRefused>();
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
                // The sleep command did not run. A wake would restart the
                // screen lock timer, so only send one if a prior sleep owes it.
                self.wake_owed = wake_was_owed;
                self.cancel_display_sleep(text, cx);
                if let Some(next) = self.display_power.refuse_display_sleep(wake_was_owed) {
                    self.start_display_power(next, cx);
                }
                return;
            }
            self.display_error = Some(text);
            if on {
                // The display can still be dark. Try again until a wake
                // succeeds, whether or not the camera sees a person.
                self.schedule_wake_retry(cx);
            } else {
                // The sleep can still take effect late, for example after a
                // timeout. Keep the display on and send a wake to settle it.
                if let Some(tracker) = self.tracker.as_mut().filter(|tracker| tracker.asleep) {
                    tracker.cancel_sleep(Instant::now());
                    self.set_power_hold(PresenceHold::Awake, cx);
                }
                self.display_power.request_display_power(true);
            }
        } else if on {
            self.wake_owed = false;
            // The display is on again. Remove an earlier wake error.
            if self
                .display_error
                .as_deref()
                .is_some_and(|error| error.starts_with(WAKE_ERROR_PREFIX))
            {
                self.display_error = None;
            }
        }
        if let Some(next) = self.display_power.finish_display_power(on) {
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
                .read_with(cx, |presence, _| presence.display_power.in_flight)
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
        let needed = !self.exiting && self.wake_owed && !self.display_power.in_flight;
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
                if presence.wake_owed {
                    presence.send_display_power(true, cx);
                }
            }) {
                log::debug!("camera sleep closed: {error}");
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::{DisplayPowerQueue, display_may_be_dark};

    #[test]
    fn wake_after_an_unfinished_sleep_runs_last() {
        let mut queue = DisplayPowerQueue::default();
        assert_eq!(queue.request_display_power(false), Some(false));
        // A person returns while the sleep command still runs.
        assert_eq!(queue.request_display_power(true), None);
        assert_eq!(queue.finish_display_power(false), Some(true));
        assert_eq!(queue.finish_display_power(true), None);
    }

    #[test]
    fn exit_wake_runs_after_a_running_sleep() {
        let mut queue = DisplayPowerQueue::default();
        // A sleep starts and owes a wake before its command finishes.
        assert_eq!(queue.request_display_power(false), Some(false));
        let wake_owed = true;
        // The app quits while the sleep runs. Stopping camera sleep queues a wake.
        assert!(display_may_be_dark(wake_owed, false));
        assert_eq!(queue.request_display_power(true), None);
        assert!(queue.in_flight, "the exit waits while a command runs");
        // The wake starts only after the sleep finishes, so it lands last.
        assert_eq!(queue.finish_display_power(false), Some(true));
        assert!(queue.in_flight);
        assert_eq!(queue.finish_display_power(true), None);
        assert!(
            !queue.in_flight,
            "the exit continues once the wake finishes"
        );
        // A sleep that waits for the system hold never reached the display.
        assert!(!display_may_be_dark(true, true));
        assert!(!display_may_be_dark(false, false));
    }

    #[test]
    fn refused_sleep_drops_a_queued_wake() {
        let mut queue = DisplayPowerQueue::default();
        assert_eq!(queue.request_display_power(false), Some(false));
        // A person returns while the sleep checks run, and then the sleep is refused.
        assert_eq!(queue.request_display_power(true), None);
        assert_eq!(queue.refuse_display_sleep(false), None);
        // An earlier sleep can still keep the display dark, so the wake runs.
        assert_eq!(queue.request_display_power(false), Some(false));
        assert_eq!(queue.refuse_display_sleep(true), Some(true));
        assert_eq!(queue.finish_display_power(true), None);
    }

    #[test]
    fn display_queue_sends_only_the_latest_request() {
        let mut queue = DisplayPowerQueue::default();
        assert_eq!(queue.request_display_power(true), Some(true));
        assert_eq!(queue.request_display_power(false), None);
        assert_eq!(queue.request_display_power(true), None);
        // The latest request matches the finished command, so nothing more runs.
        assert_eq!(queue.finish_display_power(true), None);
        assert_eq!(queue.request_display_power(false), Some(false));
        assert_eq!(queue.request_display_power(true), None);
        assert_eq!(queue.request_display_power(false), None);
        assert_eq!(queue.finish_display_power(false), None);
    }
}
