//! Read local battery status, inhibit idle sleep while requested, and turn
//! the display off or on for camera presence detection.

use gpui::Context;

mod battery;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod display_command;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
use windows as platform;
#[cfg(test)]
mod tests;

#[cfg(target_os = "macos")]
use battery::BatteryPowerState;
#[cfg(not(target_os = "linux"))]
use battery::BatteryReader;
#[cfg(any(target_os = "linux", target_os = "windows", test))]
use battery::system_battery_reading;
pub(crate) use battery::{BatteryLabelChanged, BatteryReading, LocalBatteryStatus};
#[cfg(target_os = "macos")]
use battery::{mac_battery_label, mac_ups_discharging};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use display_command::run_display_power_command;
#[cfg(target_os = "linux")]
use display_command::run_display_query_command;
#[cfg(target_os = "linux")]
pub(in crate::platform) use display_command::run_helper_with_deadline;

const IDLE_INHIBITION_REASON: &str = "Stay awake is enabled in Server Status Display";
const PRESENCE_INHIBITION_REASON: &str = "Camera sleep is enabled in Server Status Display";

/// State of the operating system's idle inhibition request.
#[derive(Clone, Copy, Default)]
pub(crate) enum IdlePowerState {
    #[default]
    Off,
    #[cfg(target_os = "linux")]
    Pending,
    Active,
    Failed,
}

/// Display hold that camera presence detection asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PresenceHold {
    /// Presence detection is off or not watching. The stay awake choice applies.
    #[default]
    Off,
    /// A person was seen recently. The display and the computer stay awake.
    Awake,
    /// No person was seen. The display sleeps, and the computer stays awake.
    Asleep,
}

/// Idle sleep that the app asks the operating system to block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IdleRequest {
    /// Block idle display sleep and idle system sleep.
    DisplayAndSystem,
    /// Block idle system sleep only, so the display can sleep.
    SystemOnly,
}

/// Selects the idle request. While the camera watches, only the person in view
/// decides, and the stay awake choice has no effect.
fn idle_request(keep_awake: bool, presence: PresenceHold) -> Option<IdleRequest> {
    match presence {
        PresenceHold::Asleep => Some(IdleRequest::SystemOnly),
        PresenceHold::Awake => Some(IdleRequest::DisplayAndSystem),
        PresenceHold::Off => keep_awake.then_some(IdleRequest::DisplayAndSystem),
    }
}

struct IdleMonitor {
    request: IdleRequest,
    _monitor: platform::DisplayPowerMonitor,
}

/// Owns the app's idle inhibition request and exposes its status.
#[derive(Default)]
pub(crate) struct StatusPower {
    keep_awake: bool,
    presence: PresenceHold,
    monitor: Option<IdleMonitor>,
    state: IdlePowerState,
}

impl StatusPower {
    /// Starts or releases the stay awake idle inhibition request.
    pub(crate) fn set_keep_awake(&mut self, keep_awake: bool, cx: &mut Context<Self>) {
        self.keep_awake = keep_awake;
        self.apply_idle_request(cx);
    }

    /// Changes the idle inhibition that camera presence detection needs.
    pub(crate) fn set_presence_hold(&mut self, hold: PresenceHold, cx: &mut Context<Self>) {
        if self.presence != hold {
            self.presence = hold;
            self.apply_idle_request(cx);
        }
    }

    /// Whether the idle hold keeps the computer awake: `Some(true)` when
    /// active, `Some(false)` when it failed, `None` while it starts or is off.
    pub(crate) fn system_hold_ready(&self) -> Option<bool> {
        match self.state {
            IdlePowerState::Active => Some(true),
            IdlePowerState::Failed => Some(false),
            _ => None,
        }
    }

    /// Returns the stay awake status for the toolbar.
    pub(crate) fn idle_power_state(&self) -> IdlePowerState {
        if self.keep_awake {
            self.state
        } else {
            IdlePowerState::Off
        }
    }

    fn apply_idle_request(&mut self, cx: &mut Context<Self>) {
        let current_request = self.monitor.as_ref().map(|monitor| monitor.request);
        match idle_request(self.keep_awake, self.presence) {
            None => {
                self.monitor = None;
                self.state = IdlePowerState::Off;
            }
            Some(request)
                if current_request != Some(request)
                    || matches!(self.state, IdlePowerState::Failed) =>
            {
                self.monitor = None;
                self.start_idle_inhibition(request, cx);
            }
            Some(_) => {}
        }
        cx.notify();
    }

    fn start_idle_inhibition(&mut self, request: IdleRequest, cx: &mut Context<Self>) {
        let reason = if self.presence == PresenceHold::Off {
            IDLE_INHIBITION_REASON
        } else {
            PRESENCE_INHIBITION_REASON
        };
        #[cfg(target_os = "linux")]
        {
            self.state = IdlePowerState::Pending;
        }
        let monitor = platform::DisplayPowerMonitor::start(request, reason, cx);
        #[cfg(not(target_os = "linux"))]
        let monitor = match monitor {
            Ok(monitor) => monitor,
            Err(error) => {
                log::warn!("idle inhibition unavailable: {error:#}");
                self.state = IdlePowerState::Failed;
                return;
            }
        };
        self.monitor = Some(IdleMonitor {
            request,
            _monitor: monitor,
        });
        #[cfg(not(target_os = "linux"))]
        {
            self.state = IdlePowerState::Active;
        }
    }
}

/// Window that sends the Windows monitor command.
#[cfg(target_os = "windows")]
pub(crate) struct DisplayPowerWindow(Option<isize>);

/// Empty command argument on platforms that control power outside the window.
#[cfg(not(target_os = "windows"))]
pub(crate) struct DisplayPowerWindow;

/// Finds the window for the display power command.
#[cfg(target_os = "windows")]
pub(crate) fn display_power_window(cx: &mut gpui::App) -> DisplayPowerWindow {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    DisplayPowerWindow(cx.windows().into_iter().find_map(|handle| {
        handle
            .update(cx, |_, window, _| {
                // GPUI's own `Window::window_handle` returns its window ID.
                match HasWindowHandle::window_handle(window).ok()?.as_raw() {
                    RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
                    _ => None,
                }
            })
            .ok()
            .flatten()
    }))
}

/// Returns the unused window argument for the display power command.
#[cfg(not(target_os = "windows"))]
pub(crate) fn display_power_window(_: &mut gpui::App) -> DisplayPowerWindow {
    DisplayPowerWindow
}

/// Why the display must stay on now, if the power state does not allow
/// display sleep. Only Windows limits it, on battery with Modern Standby.
#[cfg(target_os = "windows")]
pub(crate) use platform::display_sleep_power_limit;
#[cfg(not(target_os = "windows"))]
pub(crate) fn display_sleep_power_limit() -> Option<String> {
    None
}

/// Number of displays that a sleep turns off, including one that already sleeps.
#[cfg(target_os = "macos")]
pub(crate) fn connected_display_count(_: &gpui::App) -> usize {
    // GPUI lists only active displays, and a sleeping display is not active.
    platform::online_display_count().map_or(0, |count| count as usize)
}
#[cfg(not(target_os = "macos"))]
pub(crate) fn connected_display_count(cx: &gpui::App) -> usize {
    cx.displays().len()
}

/// Display sleep refused before the power command ran, such as when more
/// than one display is active. The display is still on, so no wake is needed.
#[derive(Debug)]
pub(crate) struct DisplaySleepRefused(pub(crate) anyhow::Error);

impl std::fmt::Display for DisplaySleepRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:#}", self.0)
    }
}

impl std::error::Error for DisplaySleepRefused {}

/// Whether the app can stop the lock that follows display off. Windows needs
/// Modern Standby for that lock. Linux desktops lock after their idle time.
/// macOS lets only the user change its lock.
#[cfg(target_os = "windows")]
pub(crate) use platform::{sign_in_delay_suspended, stay_signed_in_supported};
#[cfg(not(target_os = "windows"))]
pub(crate) fn stay_signed_in_supported() -> bool {
    cfg!(target_os = "linux")
}

/// Turns the physical display off or on for camera presence detection.
///
/// The computer stays awake. Run it on the background executor: it can wait
/// for a desktop service, a helper program, or the status window.
pub(crate) use platform::set_display_power as set_status_display_power;
#[cfg(target_os = "macos")]
pub(crate) use platform::start_display_wake as start_status_display_wake;

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn ensure_one_active_display(count: usize) -> anyhow::Result<()> {
    anyhow::ensure!(
        count == 1,
        "sleep needs one display, and {count} are active"
    );
    Ok(())
}
