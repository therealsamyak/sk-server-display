//! Camera sleep: every order of up to eight events, from camera frames, system
//! hold changes, display command results, wake retries, and an orderly quit.
//!
//! [`World`] calls the shipped `DisplaySleep` and `PresenceTracker` in the
//! order `StatusPresence` does (see `display_hold.rs`, `display_power.rs` and
//! `session.rs`), and models the physical display beside them.

#[path = "../../src/platform/presence/display_sleep.rs"]
mod display_sleep;
#[path = "../../src/platform/presence/tracker.rs"]
mod tracker;

#[cfg(kani)]
use std::time::Duration;
#[cfg(kani)]
use tracker::PresenceTime;

/// Seconds since the app started. Kani cannot read the clock, and whole seconds
/// keep the search small.
#[cfg(kani)]
#[derive(Clone, Copy)]
struct Seconds(u64);

#[cfg(kani)]
impl PresenceTime for Seconds {
    fn saturating_duration_since(self, earlier: Self) -> Duration {
        Duration::from_secs(self.0.saturating_sub(earlier.0))
    }
}

#[cfg(kani)]
mod proofs {
    use super::display_sleep::{
        DisplayHoldStep, DisplayPowerResult, DisplayPowerStart, DisplaySleep,
    };
    use super::tracker::{PresenceDisplayCommand, PresenceTracker};
    use super::{Duration, Seconds};

    /// Steps of 0 to 2 seconds reach every order of frames and timeouts.
    const TIMEOUT: Duration = Duration::from_secs(2);

    /// The app's camera sleep state, and the display it controls.
    struct World {
        sleep: DisplaySleep,
        tracker: Option<PresenceTracker<Seconds>>,
        now: Seconds,
        /// The display command that runs: `(on, wake_was_owed)`.
        running: Option<(bool, bool)>,
        /// The physical display is off.
        dark: bool,
        /// `StatusPower::system_hold_ready`.
        hold_ready: Option<bool>,
        wake_retry: bool,
        exiting: bool,
        /// A wake failed after quitting began, so the display can stay dark.
        wake_failed_at_exit: bool,
    }

    impl World {
        fn new() -> Self {
            Self {
                sleep: DisplaySleep::default(),
                tracker: Some(PresenceTracker::new(TIMEOUT, Seconds(0))),
                now: Seconds(0),
                running: None,
                dark: false,
                hold_ready: kani::any(),
                wake_retry: false,
                exiting: false,
                wake_failed_at_exit: false,
            }
        }

        fn tracker_asleep(&self) -> bool {
            self.tracker.is_some_and(|tracker| tracker.asleep)
        }

        /// `StatusPresence::send_display_power`.
        fn send_display_power(&mut self, on: bool) {
            if let Some(command) = self.sleep.request_display_power(on) {
                self.start_display_power(command);
            }
        }

        /// `StatusPresence::start_display_power`. Wakes and sleeps are separate,
        /// because Kani expands a function that calls itself many times over.
        fn start_display_power(&mut self, on: bool) {
            if on {
                self.start_wake();
            } else {
                self.start_sleep();
            }
        }

        fn start_wake(&mut self) {
            match self.sleep.start_display_power(true, false) {
                DisplayPowerStart::Run { wake_was_owed } => self.run(true, wake_was_owed),
                DisplayPowerStart::Skip { .. } => panic!("a wake was skipped"),
            }
        }

        /// Displays and power policy can change before a sleep starts.
        fn start_sleep(&mut self) {
            let blocked_by_system = !self.exiting && kani::any::<bool>();
            if blocked_by_system {
                self.cancel_display_sleep();
            }
            match self
                .sleep
                .start_display_power(false, self.exiting || blocked_by_system)
            {
                DisplayPowerStart::Run { wake_was_owed } => {
                    assert!(!self.exiting, "a sleep started while quitting");
                    self.run(false, wake_was_owed);
                }
                DisplayPowerStart::Skip { next } => {
                    if let Some(next) = next {
                        assert!(next, "a sleep followed a skipped sleep");
                        self.start_wake();
                    }
                }
            }
        }

        fn run(&mut self, on: bool, wake_was_owed: bool) {
            assert!(self.running.is_none(), "two display commands run at once");
            self.wake_retry = false;
            self.running = Some((on, wake_was_owed));
        }

        /// `StatusPresence::cancel_display_sleep`.
        fn cancel_display_sleep(&mut self) {
            if let Some(tracker) = &mut self.tracker {
                tracker.cancel_sleep(self.now);
            }
            if self.sleep.stop_display_sleep() && self.sleep.request_display_power(true).is_some() {
                self.start_wake();
            }
        }

        /// `StatusPresence::check_power_hold`.
        fn check_power_hold(&mut self) {
            let asleep = self.tracker_asleep();
            match self.sleep.check_system_hold(asleep, self.hold_ready) {
                DisplayHoldStep::Wait => {}
                DisplayHoldStep::SendSleep => self.send_display_power(false),
                step @ (DisplayHoldStep::CancelSleep | DisplayHoldStep::WakeDisplay) => {
                    self.cancel_display_sleep();
                    if step == DisplayHoldStep::WakeDisplay {
                        self.send_display_power(true);
                    }
                }
            }
        }

        /// `StatusPresence::run_display_command`.
        fn run_display_command(&mut self, command: PresenceDisplayCommand) {
            match command {
                PresenceDisplayCommand::Sleep => {
                    let displays_block: bool = kani::any();
                    if self.exiting {
                        return;
                    }
                    if displays_block {
                        self.cancel_display_sleep();
                        return;
                    }
                    self.sleep.wait_for_system_hold();
                    // Swapping the hold can leave it starting, active, or failed.
                    self.hold_ready = kani::any();
                    self.check_power_hold();
                }
                PresenceDisplayCommand::Wake => {
                    if self.sleep.person_returned() {
                        self.send_display_power(true);
                    }
                }
            }
        }

        /// One camera frame, a little later.
        fn camera_frame(&mut self) {
            let step = kani::any::<u8>() % 3;
            self.now = Seconds(self.now.0 + u64::from(step));
            let person: bool = kani::any();
            let command = self
                .tracker
                .as_mut()
                .and_then(|tracker| tracker.observe_frame(person, self.now));
            if let Some(command) = command {
                self.run_display_command(command);
            }
        }

        /// The running display command ends. A failed sleep can still take
        /// effect, and a failed wake leaves the display as it was.
        fn finish_display_command(&mut self) {
            let Some((on, wake_was_owed)) = self.running.take() else {
                return;
            };
            let result = match kani::any::<u8>() % 3 {
                0 => DisplayPowerResult::Done,
                1 if !on => DisplayPowerResult::Refused,
                _ => DisplayPowerResult::Failed,
            };
            match result {
                DisplayPowerResult::Done => self.dark = !on,
                DisplayPowerResult::Failed if !on => self.dark |= kani::any::<bool>(),
                _ => {}
            }
            // `StatusPresence::finish_display_power`.
            match result {
                DisplayPowerResult::Refused => self.cancel_display_sleep(),
                DisplayPowerResult::Failed if on => {
                    self.wake_retry = true;
                    self.wake_failed_at_exit |= self.exiting;
                }
                DisplayPowerResult::Failed if self.tracker_asleep() => self.cancel_display_sleep(),
                _ => {}
            }
            if let Some(next) = self.sleep.finish_display_power(on, wake_was_owed, result) {
                self.start_display_power(next);
            }
        }

        /// `StatusPresence::schedule_wake_retry` fires.
        fn retry_wake(&mut self) {
            if std::mem::take(&mut self.wake_retry) && self.sleep.wake_owed() {
                self.send_display_power(true);
            }
        }

        /// `StatusPresence::settle_display_for_exit`, through `stop_presence_detection`.
        fn quit(&mut self) {
            if self.exiting {
                return;
            }
            self.exiting = true;
            let wake = self.sleep.stop_display_sleep();
            self.tracker = None;
            if wake {
                self.send_display_power(true);
            }
            self.wake_retry = false;
        }

        /// `StatusPresence::sync_presence_session` when active hours start.
        fn start_active_hours(&mut self) {
            if self.exiting {
                return;
            }
            self.send_display_power(true);
            let advanced_page_open: bool = kani::any();
            if !advanced_page_open {
                // `StatusPresence::stop_presence_detection`.
                let wake = self.sleep.stop_display_sleep();
                self.tracker = None;
                if wake {
                    self.send_display_power(true);
                }
            }
        }

        fn step(&mut self) {
            match kani::any::<u8>() % 6 {
                0 => self.camera_frame(),
                1 => {
                    self.hold_ready = kani::any();
                    self.check_power_hold();
                }
                2 => self.finish_display_command(),
                3 => self.retry_wake(),
                4 => self.start_active_hours(),
                _ => self.quit(),
            }
            // The app never forgets a dark display.
            assert!(
                !self.dark || self.sleep.wake_owed(),
                "dark display with no wake owed"
            );
            assert_eq!(self.running.is_some(), self.sleep.command_running());
            // The dashboard pauses only behind a dark display with no person.
            assert!(
                !self.sleep.display_asleep() || (self.dark && self.tracker_asleep()),
                "paused dashboard on a display that is on"
            );
            // While a person counts as present, a dark display is about to wake.
            assert!(
                !self.dark
                    || self.tracker.is_none()
                    || self.tracker_asleep()
                    || self.running.is_some()
                    || self.wake_retry,
                "dark display with a person in view"
            );
        }
    }

    /// Up to eight events in any order. A quit then waits for running commands,
    /// as `settle_display_for_exit` does, and the display must be on unless a
    /// wake failed while quitting.
    #[kani::proof]
    #[kani::unwind(10)]
    fn camera_sleep_never_leaves_the_display_dark() {
        let mut world = World::new();
        for _ in 0..8 {
            world.step();
        }
        world.quit();
        for _ in 0..3 {
            if world.running.is_none() {
                break;
            }
            world.finish_display_command();
        }
        assert!(
            world.running.is_none(),
            "display command queue did not drain"
        );
        if !world.wake_failed_at_exit {
            assert!(!world.dark, "the app quit with the display dark");
        }
    }
}

#[cfg(kani)]
mod tracker_proofs {
    use super::tracker::{PresenceDisplayCommand, PresenceTracker};
    use super::{Duration, Seconds};

    /// A sleep comes only after a full timeout with no person, and repeats after
    /// each further timeout. A wake comes only when a person returns.
    #[kani::proof]
    #[kani::unwind(7)]
    fn absence_timer_sleeps_after_the_timeout_and_wakes_for_a_person() {
        let timeout = Duration::from_secs(u64::from(kani::any::<u8>()));
        let mut tracker = PresenceTracker::new(timeout, Seconds(0));
        let mut now = 0u64;
        let mut last_reset = 0u64;
        let mut asleep = false;
        for _ in 0..6 {
            now += u64::from(kani::any::<u8>());
            let at = Seconds(now);
            let left = tracker.time_until_sleep(at);
            assert!(left <= timeout);
            assert_eq!(left.is_zero(), now - last_reset >= timeout.as_secs());
            match kani::any::<u8>() % 3 {
                0 => {
                    let command = tracker.observe_frame(true, at);
                    assert_eq!(command, asleep.then_some(PresenceDisplayCommand::Wake));
                    asleep = false;
                    last_reset = now;
                }
                1 => {
                    let command = tracker.observe_frame(false, at);
                    let due = left.is_zero();
                    assert_eq!(command, due.then_some(PresenceDisplayCommand::Sleep));
                    asleep |= due;
                    if due {
                        last_reset = now;
                    }
                }
                _ => {
                    tracker.cancel_sleep(at);
                    asleep = false;
                    last_reset = now;
                }
            }
            assert_eq!(tracker.asleep, asleep);
        }
    }
}
