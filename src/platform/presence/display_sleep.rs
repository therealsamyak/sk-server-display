//! Display sleep state for camera sleep, without GPUI, so the Kani proofs in
//! `proofs/` can check every order of requests, results, and hold changes.
//!
//! `StatusPresence` owns one [`DisplaySleep`], runs the commands it returns,
//! and reports each result back.

/// Serializes display power commands, so the latest request wins.
///
/// One command runs at a time. A request during a command waits. When the
/// command finishes, the queue sends the latest request if it differs, so a
/// wake after a slow sleep always reaches the display last.
#[derive(Debug, Default)]
struct DisplayPowerQueue {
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

    /// Marks the running command done. Returns the next command to start.
    fn finish_display_power(&mut self, finished: bool) -> Option<bool> {
        let next = self.desired.filter(|&desired| desired != finished);
        self.in_flight = next.is_some();
        next
    }
}

/// How a display power command ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DisplayPowerResult {
    Done,
    /// The system refused a sleep before its command ran.
    Refused,
    /// The command failed. A failed sleep can still take effect late.
    Failed,
}

/// What to do with a queued display command that is about to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DisplayPowerStart {
    /// Run the command. Pass `wake_was_owed` back with its result.
    Run { wake_was_owed: bool },
    /// The sleep must not run. Start `next` instead, if any.
    Skip { next: Option<bool> },
}

/// What a display sleep does after the system hold changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DisplayHoldStep {
    /// Nothing to do, or the hold is still starting.
    Wait,
    /// The hold is active. Send the waiting sleep.
    SendSleep,
    /// The hold failed before the sleep was sent. Keep the display on.
    CancelSleep,
    /// The hold failed while the display sleeps. Wake it.
    WakeDisplay,
}

/// Display power commands, and whether the display can be dark.
#[derive(Debug, Default)]
pub(super) struct DisplaySleep {
    queue: DisplayPowerQueue,
    /// A sleep reached the display, and no wake succeeded after it.
    wake_owed: bool,
    /// The display sleeps once the system hold keeps the computer awake.
    sleep_pending: bool,
    /// The last sleep succeeded, and nothing turned the display on after it.
    display_asleep: bool,
}

impl DisplaySleep {
    /// Records a request. Returns the command to start now, if none runs.
    pub(super) fn request_display_power(&mut self, on: bool) -> Option<bool> {
        if on {
            self.display_asleep = false;
        }
        self.queue.request_display_power(on)
    }

    /// Starts a command from [`Self::request_display_power`] or a finished
    /// command. `sleep_blocked` is true when a sleep must not run now, such
    /// as while the app quits.
    pub(super) fn start_display_power(
        &mut self,
        on: bool,
        sleep_blocked: bool,
    ) -> DisplayPowerStart {
        if !on && sleep_blocked {
            return DisplayPowerStart::Skip {
                next: self.queue.finish_display_power(on),
            };
        }
        let wake_was_owed = self.wake_owed;
        if !on {
            self.wake_owed = true;
        }
        DisplayPowerStart::Run { wake_was_owed }
    }

    /// Records the result of a running command. Returns the next command to start.
    pub(super) fn finish_display_power(
        &mut self,
        on: bool,
        wake_was_owed: bool,
        result: DisplayPowerResult,
    ) -> Option<bool> {
        if !on {
            // A wake that waits for this sleep already counts.
            self.display_asleep =
                result == DisplayPowerResult::Done && self.queue.desired == Some(false);
        }
        match result {
            DisplayPowerResult::Refused if !on => {
                // The sleep did not run, so the display stays on and a queued
                // wake is dropped. A wake would restart the screen lock timer,
                // so send one only when an earlier sleep can keep the display dark.
                self.wake_owed = wake_was_owed;
                self.queue.desired = Some(true);
                return self.queue.finish_display_power(!wake_was_owed);
            }
            DisplayPowerResult::Failed if !on => {
                // The sleep can still take effect late, for example after a
                // timeout. Keep the display on and send a wake to settle it.
                self.queue.desired = Some(true);
            }
            DisplayPowerResult::Done if on => self.wake_owed = false,
            _ => {}
        }
        self.queue.finish_display_power(on)
    }

    /// Whether no one can see the display. False as soon as a wake is requested.
    pub(super) fn display_asleep(&self) -> bool {
        self.display_asleep
    }

    /// Input or the system turned the display on. The next sleep can turn it
    /// off again.
    pub(super) fn display_lit_by_system(&mut self) {
        self.display_asleep = false;
    }

    pub(super) fn wake_owed(&self) -> bool {
        self.wake_owed
    }

    pub(super) fn command_running(&self) -> bool {
        self.queue.in_flight
    }

    pub(super) fn sleep_pending(&self) -> bool {
        self.sleep_pending
    }

    /// Holds a sleep until the system hold keeps the computer awake.
    pub(super) fn wait_for_system_hold(&mut self) {
        self.sleep_pending = true;
    }

    /// Selects the step for a waiting sleep after the system hold changes:
    /// `Some(true)` active, `Some(false)` failed, `None` starting. Any step
    /// but [`DisplayHoldStep::Wait`] ends the wait.
    pub(super) fn check_system_hold(
        &mut self,
        asleep: bool,
        hold_ready: Option<bool>,
    ) -> DisplayHoldStep {
        let step = display_hold_step(self.sleep_pending, asleep, hold_ready);
        if step != DisplayHoldStep::Wait {
            self.sleep_pending = false;
        }
        step
    }

    /// A person returned. Ends a waiting sleep, and returns whether to wake the display.
    pub(super) fn person_returned(&mut self) -> bool {
        // A sleep that waits for the system hold never reached the display,
        // but an earlier sleep may still owe a wake.
        let sleep_reached_queue = !self.sleep_pending;
        self.display_asleep = false;
        self.withdraw_waiting_sleep();
        sleep_reached_queue || self.wake_owed
    }

    /// Ends a sleep that has not started.
    fn withdraw_waiting_sleep(&mut self) {
        self.sleep_pending = false;
        if !self.wake_owed {
            // No sleep ran, so a requested one still waits behind a wake, such
            // as the wake at the start of active hours.
            self.queue.desired = None;
        }
    }

    /// Camera sleep stops or is canceled. Ends a waiting sleep, and returns
    /// whether to wake the display.
    pub(super) fn stop_display_sleep(&mut self) -> bool {
        // A waiting sleep never ran, but an earlier sleep can still leave the
        // display dark after a failed wake.
        self.display_asleep = false;
        self.withdraw_waiting_sleep();
        self.wake_owed
    }
}

/// Selects the display step for a waiting sleep, a sleeping display, and the
/// system hold: `Some(true)` active, `Some(false)` failed, `None` starting.
fn display_hold_step(
    sleep_pending: bool,
    asleep: bool,
    hold_ready: Option<bool>,
) -> DisplayHoldStep {
    match (hold_ready, sleep_pending, asleep) {
        (Some(true), true, _) => DisplayHoldStep::SendSleep,
        (Some(false), true, _) => DisplayHoldStep::CancelSleep,
        (Some(false), false, true) => DisplayHoldStep::WakeDisplay,
        _ => DisplayHoldStep::Wait,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DisplayHoldStep, DisplayPowerQueue, DisplayPowerResult, DisplayPowerStart, DisplaySleep,
        display_hold_step,
    };

    fn run(sleep: &mut DisplaySleep, on: bool) -> bool {
        match sleep.start_display_power(on, false) {
            DisplayPowerStart::Run { wake_was_owed } => wake_was_owed,
            DisplayPowerStart::Skip { .. } => panic!("the command was skipped"),
        }
    }

    #[test]
    fn exit_wake_runs_after_a_running_sleep() {
        let mut sleep = DisplaySleep::default();
        assert_eq!(sleep.request_display_power(false), Some(false));
        let owed = run(&mut sleep, false);
        // The app quits while the sleep runs. Stopping camera sleep queues a wake.
        assert!(sleep.stop_display_sleep());
        assert_eq!(sleep.request_display_power(true), None);
        assert!(
            sleep.command_running(),
            "the exit waits while a command runs"
        );
        // The wake starts only after the sleep finishes, so it lands last.
        assert_eq!(
            sleep.finish_display_power(false, owed, DisplayPowerResult::Done),
            Some(true)
        );
        let owed = run(&mut sleep, true);
        assert_eq!(
            sleep.finish_display_power(true, owed, DisplayPowerResult::Done),
            None
        );
        assert!(
            !sleep.command_running(),
            "the exit continues once the wake finishes"
        );
        assert!(!sleep.wake_owed());
    }

    #[test]
    fn waiting_sleep_never_reached_the_display() {
        let mut sleep = DisplaySleep::default();
        sleep.wait_for_system_hold();
        assert!(!sleep.stop_display_sleep());
        sleep.wait_for_system_hold();
        assert!(!sleep.person_returned());
        assert!(sleep.person_returned());
    }

    /// Found by the Kani camera sleep proof: a wake fails while a new sleep
    /// waits for the system hold, and then the app quits.
    #[test]
    fn earlier_sleep_still_owes_a_wake_while_a_new_sleep_waits() {
        let mut sleep = DisplaySleep::default();
        sleep.request_display_power(false);
        let owed = run(&mut sleep, false);
        assert_eq!(
            sleep.finish_display_power(false, owed, DisplayPowerResult::Done),
            None
        );
        // The system hold fails, so the display wakes, but the wake fails.
        assert_eq!(sleep.request_display_power(true), Some(true));
        let owed = run(&mut sleep, true);
        sleep.wait_for_system_hold();
        assert_eq!(
            sleep.finish_display_power(true, owed, DisplayPowerResult::Failed),
            None
        );
        // A returning person and a quit both still wake the display.
        assert!(sleep.person_returned());
        sleep.wait_for_system_hold();
        assert!(sleep.stop_display_sleep());
    }

    #[test]
    fn refused_sleep_drops_a_queued_wake() {
        let mut sleep = DisplaySleep::default();
        assert_eq!(sleep.request_display_power(false), Some(false));
        let owed = run(&mut sleep, false);
        // A person returns while the sleep checks run, and then the sleep is refused.
        assert_eq!(sleep.request_display_power(true), None);
        assert_eq!(
            sleep.finish_display_power(false, owed, DisplayPowerResult::Refused),
            None
        );
        assert!(!sleep.wake_owed());
    }

    #[test]
    fn refused_sleep_wakes_after_an_earlier_sleep() {
        let mut sleep = DisplaySleep::default();
        sleep.request_display_power(false);
        let owed = run(&mut sleep, false);
        // The sleep fails late, so a wake is owed and queued.
        assert_eq!(
            sleep.finish_display_power(false, owed, DisplayPowerResult::Failed),
            Some(true)
        );
        let owed = run(&mut sleep, true);
        assert_eq!(
            sleep.finish_display_power(true, owed, DisplayPowerResult::Failed),
            None
        );
        // A new sleep is refused, but the earlier one can still keep the display dark.
        assert_eq!(sleep.request_display_power(false), Some(false));
        let owed = run(&mut sleep, false);
        assert_eq!(
            sleep.finish_display_power(false, owed, DisplayPowerResult::Refused),
            Some(true)
        );
        assert!(sleep.wake_owed());
    }

    /// Runs one sleep, and returns whether the display then counts as asleep.
    fn sleep_ends_with(sleep: &mut DisplaySleep, result: DisplayPowerResult) -> bool {
        assert_eq!(sleep.request_display_power(false), Some(false));
        let owed = run(sleep, false);
        sleep.finish_display_power(false, owed, result);
        sleep.display_asleep()
    }

    #[test]
    fn display_is_asleep_from_a_finished_sleep_to_the_next_wake_request() {
        use DisplayPowerResult::{Done, Failed, Refused};
        for (result, asleep) in [(Done, true), (Refused, false), (Failed, false)] {
            let mut sleep = DisplaySleep::default();
            assert_eq!(sleep_ends_with(&mut sleep, result), asleep, "{result:?}");
        }
        let wakes: [fn(&mut DisplaySleep); 4] = [
            |sleep| assert!(sleep.person_returned()),
            |sleep| assert!(sleep.stop_display_sleep()),
            // Active hours start.
            |sleep| assert_eq!(sleep.request_display_power(true), Some(true)),
            DisplaySleep::display_lit_by_system,
        ];
        for wake in wakes {
            let mut sleep = DisplaySleep::default();
            assert!(sleep_ends_with(&mut sleep, Done));
            wake(&mut sleep);
            assert!(!sleep.display_asleep());
        }
    }

    #[test]
    fn repeated_sleep_keeps_the_display_asleep() {
        let mut sleep = DisplaySleep::default();
        assert!(sleep_ends_with(&mut sleep, DisplayPowerResult::Done));
        assert_eq!(sleep.request_display_power(false), Some(false));
        let owed = run(&mut sleep, false);
        assert!(sleep.display_asleep());
        sleep.finish_display_power(false, owed, DisplayPowerResult::Done);
        assert!(sleep.display_asleep());
        // Input lights the display, and the next repeated sleep turns it off.
        sleep.display_lit_by_system();
        assert!(!sleep.display_asleep());
        assert!(sleep_ends_with(&mut sleep, DisplayPowerResult::Done));
    }

    #[test]
    fn a_wake_during_a_running_sleep_keeps_the_display_awake() {
        let mut sleep = DisplaySleep::default();
        assert_eq!(sleep.request_display_power(false), Some(false));
        let owed = run(&mut sleep, false);
        assert!(sleep.person_returned());
        assert_eq!(sleep.request_display_power(true), None);
        let next = sleep.finish_display_power(false, owed, DisplayPowerResult::Done);
        assert_eq!(next, Some(true));
        assert!(!sleep.display_asleep());
    }

    #[test]
    fn withdrawn_sleep_does_not_run_after_a_running_wake() {
        // The sleep is canceled, or a person returns while it repeats.
        for person_returns in [false, true] {
            let mut sleep = DisplaySleep::default();
            // Active hours start with a wake, also when the display is on.
            assert_eq!(sleep.request_display_power(true), Some(true));
            let owed = run(&mut sleep, true);
            assert_eq!(sleep.request_display_power(false), None);
            if person_returns {
                sleep.wait_for_system_hold();
                assert!(!sleep.person_returned());
            } else {
                assert!(!sleep.stop_display_sleep());
            }
            assert_eq!(
                sleep.finish_display_power(true, owed, DisplayPowerResult::Done),
                None
            );
            assert!(!sleep.command_running());
        }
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

    #[test]
    fn blocked_sleep_starts_a_queued_wake() {
        let mut sleep = DisplaySleep::default();
        assert_eq!(sleep.request_display_power(false), Some(false));
        sleep.request_display_power(true);
        assert_eq!(
            sleep.start_display_power(false, true),
            DisplayPowerStart::Skip { next: Some(true) }
        );
        assert!(!sleep.wake_owed());
    }

    #[test]
    fn display_sleeps_only_after_the_system_hold_is_active() {
        use DisplayHoldStep::{CancelSleep, SendSleep, Wait, WakeDisplay};
        for (pending, asleep, supported, expected) in [
            (true, true, None, Wait),
            (true, true, Some(true), SendSleep),
            (true, true, Some(false), CancelSleep),
            (false, true, Some(false), WakeDisplay),
            (false, false, Some(false), Wait),
            (false, true, Some(true), Wait),
        ] {
            assert_eq!(display_hold_step(pending, asleep, supported), expected);
        }
    }
}
