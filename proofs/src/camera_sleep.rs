//! Camera sleep: every order of absence-timer commands, system hold changes,
//! display command results, wake retries, and quitting.
//!
//! [`World`] calls the shipped `DisplaySleep` and `PresenceTracker` in the
//! order `StatusPresence` does (see `display_hold.rs`, `display_power.rs` and
//! `session.rs`), and models the physical display beside them.

#[path = "../../src/platform/status_presence/display_sleep.rs"]
mod display_sleep;
#[path = "../../src/platform/status_presence/tracker.rs"]
mod tracker;

#[cfg(kani)]
mod proofs {
    use std::time::Duration;

    use super::display_sleep::{
        DisplayHoldStep, DisplayPowerResult, DisplayPowerStart, DisplaySleep,
    };
    use super::tracker::{PresenceDisplayCommand, PresenceTime, PresenceTracker};

    /// Milliseconds since the app started. Kani cannot read the clock.
    #[derive(Clone, Copy)]
    struct Millis(u64);

    impl PresenceTime for Millis {
        fn saturating_duration_since(self, earlier: Self) -> Duration {
            Duration::from_millis(self.0.saturating_sub(earlier.0))
        }
    }

    const TIMEOUT: Duration = Duration::from_secs(10);

    /// The app's camera sleep state, and the display it controls.
    struct World {
        sleep: DisplaySleep,
        tracker: Option<PresenceTracker<Millis>>,
        now: Millis,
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
                tracker: Some(PresenceTracker::new_presence_tracker(TIMEOUT, Millis(0))),
                now: Millis(0),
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

        /// `StatusPresence::start_display_power`. Other displays can appear at any time.
        fn start_display_power(&mut self, on: bool) {
            let displays_block: bool = kani::any();
            let sleep_blocked = !on && (self.exiting || displays_block);
            match self.sleep.start_display_power(on, sleep_blocked) {
                DisplayPowerStart::Run { wake_was_owed } => {
                    assert!(self.running.is_none(), "two display commands run at once");
                    assert!(on || !self.exiting, "a sleep started while quitting");
                    self.wake_retry = false;
                    self.running = Some((on, wake_was_owed));
                }
                DisplayPowerStart::Skip { next } => {
                    if let Some(next) = next {
                        self.start_display_power(next);
                    }
                }
            }
        }

        /// `StatusPresence::cancel_display_sleep`.
        fn cancel_display_sleep(&mut self) {
            if let Some(tracker) = &mut self.tracker {
                tracker.cancel_sleep(self.now);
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
                    if self.exiting || displays_block {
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
            let step: u16 = kani::any();
            self.now = Millis(self.now.0 + u64::from(step) * 100);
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

        fn step(&mut self) {
            match kani::any::<u8>() % 5 {
                0 => self.camera_frame(),
                1 => {
                    self.hold_ready = kani::any();
                    self.check_power_hold();
                }
                2 => self.finish_display_command(),
                3 => self.retry_wake(),
                _ => self.quit(),
            }
            // The app never forgets a dark display.
            assert!(!self.dark || self.sleep.wake_owed(), "dark display with no wake owed");
            assert_eq!(self.running.is_some(), self.sleep.command_running());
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
        if world.running.is_none() && !world.wake_failed_at_exit {
            assert!(!world.dark, "the app quit with the display dark");
        }
    }

/// Test generated for harness `camera_sleep::proofs::camera_sleep_never_leaves_the_display_dark` 
///
/// Check for `assertion`: ""the app quit with the display dark""

#[test]
fn kani_concrete_playback_camera_sleep_never_leaves_the_display_dark_9502726225080347099() {
    let concrete_vals: Vec<Vec<u8>> = vec![
        // 1
        vec![1],
        // 1
        vec![1],
        // 135
        vec![135],
        // 23949
        vec![141, 93],
        // 0
        vec![0],
        // 0
        vec![0],
        // 1
        vec![1],
        // 1
        vec![1],
        // 0
        vec![0],
        // 125
        vec![125],
        // 13476
        vec![164, 52],
        // 0
        vec![0],
        // 127
        vec![127],
        // 177
        vec![177],
        // 107
        vec![107],
        // 126
        vec![126],
        // 1
        vec![1],
        // 0
        vec![0],
        // 1
        vec![1],
        // 123
        vec![123],
        // 125
        vec![125],
        // 64767
        vec![255, 252],
        // 0
        vec![0],
        // 0
        vec![0],
        // 0
        vec![0],
        // 107
        vec![107],
        // 179
        vec![179],
    ];
    kani::concrete_playback_run(concrete_vals, camera_sleep_never_leaves_the_display_dark);
}
}

#[cfg(kani)]
mod tracker_proofs {
    use std::time::Duration;

    use super::tracker::{PresenceDisplayCommand, PresenceTime, PresenceTracker};

    #[derive(Clone, Copy)]
    struct Millis(u64);

    impl PresenceTime for Millis {
        fn saturating_duration_since(self, earlier: Self) -> Duration {
            Duration::from_millis(self.0.saturating_sub(earlier.0))
        }
    }

    /// Sleep and wake alternate, a sleep comes only after a full timeout with
    /// no person, and a wake only when a person returns.
    #[kani::proof]
    #[kani::unwind(7)]
    fn absence_timer_sleeps_after_the_timeout_and_wakes_for_a_person() {
        // Times in steps of 100 ms keep the search small without losing orderings.
        let timeout = Duration::from_millis(u64::from(kani::any::<u8>()) * 100);
        let mut tracker = PresenceTracker::new_presence_tracker(timeout, Millis(0));
        let mut now = 0u64;
        let mut last_reset = 0u64;
        let mut asleep = false;
        for _ in 0..6 {
            now += u64::from(kani::any::<u8>()) * 100;
            let at = Millis(now);
            let left = tracker.time_until_sleep(at);
            assert!(left <= timeout);
            assert_eq!(left.is_zero(), now - last_reset >= timeout.as_millis() as u64);
            match kani::any::<u8>() % 3 {
                0 => {
                    let command = tracker.observe_frame(true, at);
                    assert_eq!(command, asleep.then_some(PresenceDisplayCommand::Wake));
                    asleep = false;
                    last_reset = now;
                }
                1 => {
                    let command = tracker.observe_frame(false, at);
                    let due = !asleep && left.is_zero();
                    assert_eq!(command, due.then_some(PresenceDisplayCommand::Sleep));
                    asleep |= due;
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
