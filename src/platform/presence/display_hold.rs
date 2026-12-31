use std::time::Instant;

use gpui::{App, Context};

use super::super::power::{PresenceHold, connected_display_count, display_sleep_power_limit};
use super::StatusPresence;
use super::display_sleep::DisplayHoldStep;
use super::tracker::PresenceDisplayCommand;

/// Shown when the computer cannot be kept awake while the display sleeps.
const DISPLAY_HOLD_FAILED_TEXT: &str =
    "Sleep needs the computer to stay awake, and the system did not allow it.";

/// Whether the app can sleep its display with a session-wide power command.
///
/// Every supported power command turns off all displays of the session. Use
/// it only when the dashboard has the only display, so no other display goes dark.
fn check_display_sleep_scope(display_count: usize) -> Result<(), String> {
    match display_count {
        1 => Ok(()),
        0 => Err("No display is connected.".into()),
        count => Err(format!("Sleep needs one display. {count} are connected.")),
    }
}

impl StatusPresence {
    pub(super) fn run_display_command(
        &mut self,
        command: PresenceDisplayCommand,
        cx: &mut Context<Self>,
    ) {
        match command {
            PresenceDisplayCommand::Sleep => self.sleep_display(cx),
            PresenceDisplayCommand::Wake => {
                if self.display_sleep.person_returned() {
                    self.send_display_power(true, cx);
                }
                self.set_power_hold(PresenceHold::Awake, cx);
            }
        }
    }

    fn sleep_display(&mut self, cx: &mut Context<Self>) {
        if self.exiting || self.display_sleep_blocked(cx) {
            return;
        }
        self.display_error = None;
        // Swap the display hold for a system-only hold. The display sleeps
        // only after the system hold is active, so the computer stays awake
        // and detection continues while the display sleeps.
        //
        // A Linux desktop locks when it is idle for some time. To stay signed
        // in, keep the hold that blocks idle. The display still turns off.
        let stay_signed_in = cfg!(target_os = "linux") && self.settings.stay_signed_in;
        let hold = if stay_signed_in {
            PresenceHold::Awake
        } else {
            PresenceHold::Asleep
        };
        self.set_power_hold(hold, cx);
        self.display_sleep.wait_for_system_hold();
        self.check_power_hold(cx);
    }

    /// Sends a waiting sleep once the system hold is active. Keeps the display
    /// on when the hold fails, because the computer could then suspend and
    /// stop detection.
    pub(super) fn check_power_hold(&mut self, cx: &mut Context<Self>) {
        let asleep = self.tracker.is_some_and(|tracker| tracker.asleep);
        let hold_ready = self.power.read(cx).system_hold_ready();
        let step = self.display_sleep.check_system_hold(asleep, hold_ready);
        match step {
            DisplayHoldStep::Wait => {}
            DisplayHoldStep::SendSleep => self.send_display_power(false, cx),
            DisplayHoldStep::CancelSleep | DisplayHoldStep::WakeDisplay => {
                self.cancel_display_sleep(DISPLAY_HOLD_FAILED_TEXT.into(), cx);
                if step == DisplayHoldStep::WakeDisplay {
                    self.send_display_power(true, cx);
                }
            }
        }
    }

    /// Wakes a sleeping display when the power state stops allowing sleep,
    /// such as a Windows Modern Standby laptop that goes on battery.
    pub(super) fn check_power_limit_while_asleep(&mut self, cx: &mut Context<Self>) {
        if !self.display_sleep.sleep_pending()
            && self.tracker.is_some_and(|tracker| tracker.asleep)
            && let Some(limitation) = display_sleep_power_limit()
        {
            self.cancel_display_sleep(limitation, cx);
            self.send_display_power(true, cx);
        }
    }

    /// True when the display must stay on: other displays are connected, or
    /// the power state cannot keep the computer awake.
    pub(super) fn display_sleep_blocked(&mut self, cx: &mut Context<Self>) -> bool {
        let limitation = check_display_sleep_scope(connected_display_count(cx))
            .err()
            .or_else(display_sleep_power_limit);
        let Some(limitation) = limitation else {
            return false;
        };
        log::info!("camera sleep skipped: {limitation}");
        self.cancel_display_sleep(limitation, cx);
        true
    }

    /// Keeps the display on, shows why, and starts a new absence period. Ends a
    /// waiting sleep, and wakes the display if an earlier sleep left it dark.
    pub(super) fn cancel_display_sleep(&mut self, reason: String, cx: &mut Context<Self>) {
        self.display_error = Some(reason);
        if let Some(tracker) = &mut self.tracker {
            tracker.cancel_sleep(Instant::now());
            self.set_power_hold(PresenceHold::Awake, cx);
        }
        if self.display_sleep.stop_display_sleep() {
            self.send_display_power(true, cx);
        }
        cx.notify();
    }

    pub(super) fn set_power_hold(&self, hold: PresenceHold, cx: &mut App) {
        self.power
            .update(cx, |power, cx| power.set_presence_hold(hold, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::check_display_sleep_scope;

    #[test]
    fn display_sleep_needs_a_single_display() {
        assert_eq!(check_display_sleep_scope(1), Ok(()));
        assert!(check_display_sleep_scope(0).is_err());
        let limitation = check_display_sleep_scope(2).unwrap_err();
        assert_eq!(limitation, "Sleep needs one display. 2 are connected.");
    }
}
