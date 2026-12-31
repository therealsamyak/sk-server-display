//! Camera sleep as one state machine: events go in, and [`DisplaySleep::next_command`]
//! gives the display command to run now.
//!
//! It has no GPUI types and gets the time since the app started from the caller, so
//! the Kani proof in `proofs/` can check every order of events.

use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DisplayCommand {
    Sleep,
    Wake,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CommandResult {
    Done,
    /// The system refused the command before it could change the display.
    Refused,
    /// A failed sleep can still take effect late.
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Event {
    CameraOpened,
    Frame {
        person: bool,
        /// The display must stay on, such as with a second display.
        sleep_blocked: bool,
    },
    /// The camera stopped, so the idle rules of the system apply.
    CameraStopped,
    /// Active hours start, or an earlier run left the display off.
    KeepOn,
    /// Input or the system turned the display on with no person in view.
    LitBySystem,
    /// The request that keeps the computer awake changed.
    HoldChanged,
    CommandFinished(CommandResult),
    WakeRetryDue,
    Quit,
}

/// Who decides about the display. `since` starts the current absence timeout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Viewer {
    /// Neither the camera nor active hours decide.
    Unwatched,
    /// The app quits. No sleep starts again.
    Quitting,
    Present {
        since: Duration,
    },
    /// The display sleeps as soon as the hold keeps the computer awake, because a
    /// suspended computer could not see a person return.
    Leaving {
        since: Duration,
    },
    /// The sleep was sent. It repeats after each timeout, because input can turn the
    /// display on.
    Absent {
        since: Duration,
    },
}

/// What the finished commands did to the display. All but `Lit` owe a wake.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Display {
    Lit,
    Dark,
    /// It can be on or off.
    Unsure,
    /// It can be off, and the next wake waits for [`Event::WakeRetryDue`].
    WakeFailed,
}

#[derive(Debug)]
pub(super) struct DisplaySleep {
    /// Time with no person before the display sleeps.
    pub(super) timeout: Duration,
    viewer: Viewer,
    display: Display,
    /// One command runs at a time, so a wake never overtakes a slow sleep.
    running: Option<DisplayCommand>,
}

impl DisplaySleep {
    pub(super) fn new(timeout: Duration) -> Self {
        Self {
            timeout,
            viewer: Viewer::Unwatched,
            display: Display::Lit,
            running: None,
        }
    }

    pub(super) fn step(&mut self, event: Event, now: Duration) {
        match event {
            Event::CameraOpened => self.set_viewer(Viewer::Present { since: now }),
            Event::Frame {
                person,
                sleep_blocked,
            } => {
                if let Some(left) = self.time_until_sleep(now) {
                    if person || sleep_blocked {
                        self.set_viewer(Viewer::Present { since: now });
                    } else if left.is_zero() {
                        self.set_viewer(Viewer::Leaving { since: now });
                    }
                }
            }
            Event::CameraStopped => self.set_viewer(Viewer::Unwatched),
            Event::KeepOn => {
                self.set_viewer(Viewer::Present { since: now });
                self.display = Display::Unsure;
            }
            Event::LitBySystem => {
                if self.display == Display::Dark {
                    self.display = Display::Unsure;
                }
            }
            Event::HoldChanged => {}
            Event::CommandFinished(result) => self.finish_command(result, now),
            Event::WakeRetryDue => self.allow_wake_retry(),
            Event::Quit => {
                self.set_viewer(Viewer::Quitting);
                self.allow_wake_retry();
            }
        }
    }

    /// The display command to start now, if any. `hold_active` tells whether the system
    /// keeps the computer awake, and is `None` while that is not known.
    pub(super) fn next_command(
        &mut self,
        hold_active: Option<bool>,
        now: Duration,
    ) -> Option<DisplayCommand> {
        if hold_active == Some(false) && self.no_one_in_view() {
            self.set_viewer(Viewer::Present { since: now });
        }
        if self.running.is_some() {
            return None;
        }
        self.running = match self.viewer {
            Viewer::Leaving { since } if hold_active == Some(true) => {
                self.viewer = Viewer::Absent { since };
                Some(DisplayCommand::Sleep)
            }
            Viewer::Leaving { .. } | Viewer::Absent { .. } => None,
            Viewer::Unwatched | Viewer::Quitting | Viewer::Present { .. } => match self.display {
                Display::Dark | Display::Unsure => Some(DisplayCommand::Wake),
                Display::Lit | Display::WakeFailed => None,
            },
        };
        self.running
    }

    fn finish_command(&mut self, result: CommandResult, now: Duration) {
        let Some(command) = self.running.take() else {
            return;
        };
        self.display = match (command, result) {
            (DisplayCommand::Sleep, CommandResult::Done) => Display::Dark,
            // A wake would restart the lock timer of the system, so it follows only if an
            // earlier sleep still owes one.
            (DisplayCommand::Sleep, CommandResult::Refused) => self.display,
            (DisplayCommand::Sleep, CommandResult::Failed) => Display::Unsure,
            (DisplayCommand::Wake, CommandResult::Done) => Display::Lit,
            (DisplayCommand::Wake, CommandResult::Refused | CommandResult::Failed) => {
                Display::WakeFailed
            }
        };
        let slept = result == CommandResult::Done;
        if command == DisplayCommand::Sleep && !slept && self.no_one_in_view() {
            self.set_viewer(Viewer::Present { since: now });
        }
    }

    fn set_viewer(&mut self, viewer: Viewer) {
        if self.viewer != Viewer::Quitting {
            self.viewer = viewer;
        }
    }

    fn allow_wake_retry(&mut self) {
        if self.display == Display::WakeFailed {
            self.display = Display::Unsure;
        }
    }

    /// Time left before the display sleeps with no person. `None` if nothing watches.
    pub(super) fn time_until_sleep(&self, now: Duration) -> Option<Duration> {
        match self.viewer {
            Viewer::Unwatched | Viewer::Quitting => None,
            Viewer::Present { since } | Viewer::Leaving { since } | Viewer::Absent { since } => {
                Some(self.timeout.saturating_sub(now.saturating_sub(since)))
            }
        }
    }

    /// The absence timeout passed, and no person returned.
    pub(super) fn no_one_in_view(&self) -> bool {
        matches!(self.viewer, Viewer::Leaving { .. } | Viewer::Absent { .. })
    }

    /// Whether no one can see the display, so the dashboard can pause.
    pub(super) fn display_asleep(&self) -> bool {
        self.display == Display::Dark && self.no_one_in_view()
    }

    /// A sleep can have reached the display, and no wake succeeded after it.
    pub(super) fn wake_owed(&self) -> bool {
        self.display != Display::Lit
    }

    pub(super) fn command_running(&self) -> bool {
        self.running.is_some()
    }

    pub(super) fn quitting(&self) -> bool {
        self.viewer == Viewer::Quitting
    }
}

#[cfg(test)]
mod tests {
    use super::{CommandResult::*, DisplayCommand::*, DisplaySleep, Duration, Event, Event::*};

    const EMPTY: Event = Frame {
        person: false,
        sleep_blocked: false,
    };
    const PERSON: Event = Frame {
        person: true,
        sleep_blocked: false,
    };
    const BLOCKED: Event = Frame {
        person: false,
        sleep_blocked: true,
    };

    /// Checks each command that follows an event at a second, with a timeout of 30 seconds.
    fn check(name: &str, steps: &[(u64, Event, Option<super::DisplayCommand>)]) -> DisplaySleep {
        let mut sleep = DisplaySleep::new(Duration::from_secs(30));
        for &(second, event, expected) in steps {
            let now = Duration::from_secs(second);
            sleep.step(event, now);
            let command = sleep.next_command(Some(true), now);
            assert_eq!(command, expected, "{name}: {event:?} at {second}");
        }
        sleep
    }

    #[test]
    fn display_follows_the_person_in_view() {
        let sleep = check(
            "absence and return",
            &[
                (0, CameraOpened, None),
                (20, PERSON, None),
                (49, EMPTY, None),
                (50, EMPTY, Some(Sleep)),
                (51, CommandFinished(Done), None),
                // The sleep repeats after each timeout.
                (79, EMPTY, None),
                (80, EMPTY, Some(Sleep)),
                (81, CommandFinished(Done), None),
                (90, PERSON, Some(Wake)),
                (91, CommandFinished(Done), None),
                (92, PERSON, None),
            ],
        );
        assert!(!sleep.wake_owed());
        let left = sleep.time_until_sleep(Duration::from_secs(97));
        assert_eq!(left, Some(Duration::from_secs(25)));
    }

    #[test]
    fn wake_follows_a_sleep_that_still_runs() {
        for event in [PERSON, CameraStopped, KeepOn, Quit, BLOCKED] {
            check(
                "late wake",
                &[
                    (0, CameraOpened, None),
                    (30, EMPTY, Some(Sleep)),
                    (31, event, None),
                    (32, CommandFinished(Done), Some(Wake)),
                    (33, CommandFinished(Failed), None),
                    (43, WakeRetryDue, Some(Wake)),
                    (44, CommandFinished(Done), None),
                ],
            );
        }
    }

    #[test]
    fn only_a_sleep_that_can_have_run_needs_a_wake() {
        for (result, wake) in [(Refused, None), (Failed, Some(Wake))] {
            let sleep = check(
                "sleep without success",
                &[
                    (0, CameraOpened, None),
                    (30, EMPTY, Some(Sleep)),
                    (31, CommandFinished(result), wake),
                ],
            );
            assert!(!sleep.no_one_in_view());
        }
        check(
            "refused after an earlier sleep",
            &[
                (0, CameraOpened, None),
                (30, EMPTY, Some(Sleep)),
                (31, CommandFinished(Done), None),
                (60, EMPTY, Some(Sleep)),
                (61, CommandFinished(Refused), Some(Wake)),
            ],
        );
    }

    #[test]
    fn sleep_waits_for_the_hold_and_ends_with_it() {
        let second = Duration::from_secs;
        let mut sleep = check("hold", &[(0, CameraOpened, None)]);
        sleep.step(EMPTY, second(30));
        assert_eq!(sleep.next_command(None, second(30)), None);
        assert!(sleep.no_one_in_view());
        assert_eq!(sleep.next_command(Some(true), second(31)), Some(Sleep));
        sleep.step(CommandFinished(Done), second(32));
        assert_eq!(sleep.next_command(Some(false), second(33)), Some(Wake));
        assert!(!sleep.no_one_in_view());
    }

    #[test]
    fn dashboard_pauses_until_the_display_can_be_on() {
        let slept = [
            (0, CameraOpened, None),
            (30, EMPTY, Some(Sleep)),
            (31, CommandFinished(Done), None),
        ];
        let mut sleep = check("pause", &slept);
        assert!(sleep.display_asleep());
        // Also while the sleep repeats.
        sleep.step(EMPTY, Duration::from_secs(60));
        assert!(sleep.display_asleep());
        for event in [PERSON, CameraStopped, KeepOn, LitBySystem, Quit] {
            let mut sleep = check("pause", &slept);
            sleep.step(event, Duration::from_secs(32));
            assert!(!sleep.display_asleep(), "{event:?}");
        }
    }

    #[test]
    fn no_sleep_starts_after_quit() {
        check(
            "quit",
            &[
                (0, CameraOpened, None),
                (1, Quit, None),
                (2, CameraOpened, None),
                (60, EMPTY, None),
            ],
        );
    }
}
