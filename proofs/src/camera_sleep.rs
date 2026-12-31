//! Camera sleep: every order of up to eight events, from camera frames, system
//! hold changes, display command results, wake retries, and an orderly quit.
//!
//! [`World`] drives the shipped `DisplaySleep` as `StatusPresence::display_event`
//! does, and models the physical display beside it.

#[path = "../../src/platform/presence/display_sleep.rs"]
mod display_sleep;

#[cfg(kani)]
mod proofs {
    use std::time::Duration;

    use super::display_sleep::{CommandResult, DisplayCommand, DisplaySleep, Event};

    /// Steps of 0 to 2 seconds reach every order of frames and timeouts.
    const TIMEOUT: Duration = Duration::from_secs(2);

    struct World {
        sleep: DisplaySleep,
        now: Duration,
        /// Whether the system keeps the computer awake, if it answered.
        hold_active: Option<bool>,
        running: Option<DisplayCommand>,
        /// The physical display is off.
        dark: bool,
        /// A failed wake runs again after a delay.
        wake_retry: bool,
        quitting: bool,
        /// A wake failed after quitting began, so the display can stay dark.
        wake_failed_at_quit: bool,
        /// Start of the current absence timeout, as the camera frames tell it.
        absent_since: Duration,
    }

    impl World {
        /// `StatusPresence::display_event`.
        fn send(&mut self, event: Event) {
            let slept_before = self.sleep.no_one_in_view();
            let left = self.sleep.time_until_sleep(self.now);
            self.sleep.step(event, self.now);
            if !slept_before && self.sleep.no_one_in_view() {
                assert!(left.is_some_and(|left| left.is_zero()), "slept too early");
                assert!(self.now - self.absent_since >= TIMEOUT, "slept too early");
            }
            // The hold can change with the state, and can start, work or fail.
            self.hold_active = kani::any();
            let Some(command) = self.sleep.next_command(self.hold_active, self.now) else {
                return;
            };
            assert!(self.running.is_none(), "two display commands run at once");
            if command == DisplayCommand::Sleep {
                assert!(!self.quitting, "a sleep started while quitting");
                assert_eq!(self.hold_active, Some(true), "the computer can suspend");
            }
            self.running = Some(command);
        }

        fn camera_frame(&mut self) {
            let person = kani::any();
            let sleep_blocked = kani::any();
            if person || sleep_blocked {
                self.absent_since = self.now;
            }
            self.send(Event::Frame {
                person,
                sleep_blocked,
            });
            assert!(!(person || sleep_blocked) || !self.sleep.no_one_in_view());
        }

        /// The running command ends. A failed sleep can still take effect, and a
        /// failed wake leaves the display as it was.
        fn finish_command(&mut self) {
            let Some(command) = self.running.take() else {
                return;
            };
            let result = match kani::any::<u8>() % 3 {
                0 => CommandResult::Done,
                1 => CommandResult::Refused,
                _ => CommandResult::Failed,
            };
            match (command, result) {
                (DisplayCommand::Sleep, CommandResult::Done) => self.dark = true,
                (DisplayCommand::Sleep, CommandResult::Failed) => self.dark |= kani::any::<bool>(),
                (DisplayCommand::Sleep, CommandResult::Refused) => {}
                (DisplayCommand::Wake, CommandResult::Done) => self.dark = false,
                (DisplayCommand::Wake, CommandResult::Refused | CommandResult::Failed) => {
                    self.wake_retry = true;
                    self.wake_failed_at_quit |= self.quitting;
                }
            }
            self.send(Event::CommandFinished(result));
        }

        fn quit(&mut self) {
            self.quitting = true;
            self.send(Event::Quit);
        }

        fn step(&mut self) {
            self.now += Duration::from_secs(u64::from(kani::any::<u8>() % 3));
            match kani::any::<u8>() % 9 {
                0 => {
                    self.absent_since = self.now;
                    self.send(Event::CameraOpened);
                }
                1 => self.send(Event::CameraStopped),
                2 => self.send(Event::HoldChanged),
                3 => self.finish_command(),
                4 => {
                    if std::mem::take(&mut self.wake_retry) {
                        self.send(Event::WakeRetryDue);
                    }
                }
                5 => {
                    self.absent_since = self.now;
                    self.send(Event::KeepOn);
                }
                6 => {
                    // Input can light the display, or the app only assumes it.
                    self.dark &= kani::any::<bool>();
                    self.send(Event::LitBySystem);
                }
                7 => self.quit(),
                _ => self.camera_frame(),
            }
            assert!(
                !self.dark || self.sleep.wake_owed(),
                "dark display with no wake owed"
            );
            assert_eq!(self.running.is_some(), self.sleep.command_running());
            assert!(
                !self.sleep.display_asleep() || (self.dark && self.sleep.no_one_in_view()),
                "paused dashboard on a display that is on"
            );
            assert!(
                !self.dark
                    || self.sleep.no_one_in_view()
                    || self.running.is_some()
                    || self.wake_retry
                    || self.quitting,
                "dark display with a person in view"
            );
        }
    }

    /// Up to eight events in any order. A quit then waits for running commands, as
    /// `StatusPresence::settle_display_for_exit` does, and the display must be on
    /// unless a wake failed while quitting.
    #[kani::proof]
    #[kani::unwind(10)]
    fn camera_sleep_never_leaves_the_display_dark() {
        let mut world = World {
            sleep: DisplaySleep::new(TIMEOUT),
            now: Duration::ZERO,
            hold_active: None,
            running: None,
            dark: false,
            wake_retry: false,
            quitting: false,
            wake_failed_at_quit: false,
            absent_since: Duration::ZERO,
        };
        world.send(Event::CameraOpened);
        for _ in 0..8 {
            world.step();
        }
        world.quit();
        for _ in 0..3 {
            if world.running.is_none() {
                break;
            }
            world.finish_command();
        }
        assert!(world.running.is_none(), "a display command still runs");
        if !world.wake_failed_at_quit {
            assert!(!world.dark, "the app quit with the display dark");
        }
    }
}
