//! Local battery status, requests that block idle sleep, and display power for camera sleep.
//!
//! Each system has one module with the same functions: `read_battery_status`,
//! `hold_idle_request`, `connected_display_count`, `display_sleep_power_limit`,
//! `stay_signed_in_supported` and `set_display_power`.

use gpui::{Context, Subscription, Task};

mod battery;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod helper;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(target_os = "windows")]
use windows as platform;

pub(crate) use battery::{BatteryReading, LocalBatteryStatus};
#[cfg(target_os = "linux")]
pub(in crate::platform) use helper::run_helper;
#[cfg(target_os = "linux")]
pub(in crate::platform) use platform::dbus_proxy;
#[cfg(target_os = "windows")]
pub(crate) use platform::sign_in_delay_suspended;
pub(crate) use platform::{
    connected_display_count, display_sleep_power_limit, set_display_power, stay_signed_in_supported,
};

const KEEP_AWAKE_REASON: &str = "Stay awake is enabled in Server Status Display";
const CAMERA_SLEEP_REASON: &str = "Camera sleep is enabled in Server Status Display";

/// State of the request that blocks idle sleep.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum IdlePowerState {
    #[default]
    Off,
    Pending,
    Active,
    Failed,
}

/// Idle sleep that the app asks the operating system to block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IdleRequest {
    DisplayAndSystem,
    /// The display can sleep, and the computer stays awake.
    SystemOnly,
}

/// Why a display power command did not work.
#[derive(Debug)]
pub(crate) enum DisplayPowerError {
    /// The display did not change, such as with more than one display.
    #[cfg_attr(
        target_os = "macos",
        expect(dead_code, reason = "macOS has no check before the command")
    )]
    Refused(anyhow::Error),
    /// The command can still take effect late.
    Failed(anyhow::Error),
}

/// Owns the request that blocks idle sleep, and exposes its state.
pub(crate) struct StatusPower {
    keep_awake: bool,
    camera_request: Option<IdleRequest>,
    request: Option<IdleRequest>,
    state: IdlePowerState,
    /// Holds the request. The system releases it when the task is dropped.
    hold: Option<Task<()>>,
    _wake_watch: Subscription,
}

impl StatusPower {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let power = cx.weak_entity();
        // Windows cancels the requests when the user suspends the computer.
        let wake_watch = cx.on_system_wake(move |cx| {
            if cfg!(target_os = "windows") {
                power.update(cx, Self::start_request).ok();
            }
        });
        Self {
            keep_awake: false,
            camera_request: None,
            request: None,
            state: IdlePowerState::Off,
            hold: None,
            _wake_watch: wake_watch,
        }
    }

    /// Applies the stay awake choice. A failed request starts again.
    pub(crate) fn set_keep_awake(&mut self, keep_awake: bool, cx: &mut Context<Self>) {
        self.keep_awake = keep_awake;
        self.apply_request(cx);
    }

    /// Applies the request of camera sleep. While there is one, only the camera decides, and
    /// the stay awake choice has no effect.
    pub(crate) fn set_presence_hold(
        &mut self,
        request: Option<IdleRequest>,
        cx: &mut Context<Self>,
    ) {
        if self.camera_request != request {
            self.camera_request = request;
            self.apply_request(cx);
        }
    }

    /// Whether the system accepted the request. `None` while it starts, and without a request.
    pub(crate) fn hold_active(&self) -> Option<bool> {
        match self.state {
            IdlePowerState::Active => Some(true),
            IdlePowerState::Failed => Some(false),
            IdlePowerState::Off | IdlePowerState::Pending => None,
        }
    }

    /// The stay awake status for the toolbar.
    pub(crate) fn idle_power_state(&self) -> IdlePowerState {
        if self.keep_awake {
            self.state
        } else {
            IdlePowerState::Off
        }
    }

    fn apply_request(&mut self, cx: &mut Context<Self>) {
        let stay_awake = self.keep_awake.then_some(IdleRequest::DisplayAndSystem);
        let request = self.camera_request.or(stay_awake);
        if self.request != request || self.state == IdlePowerState::Failed {
            self.request = request;
            self.start_request(cx);
        }
        cx.notify();
    }

    fn start_request(&mut self, cx: &mut Context<Self>) {
        self.hold = None;
        self.state = IdlePowerState::Off;
        let Some(request) = self.request else {
            return;
        };
        let reason = if self.camera_request.is_some() {
            CAMERA_SLEEP_REASON
        } else {
            KEEP_AWAKE_REASON
        };
        self.state = IdlePowerState::Pending;
        self.hold = Some(cx.spawn(async move |power, cx| {
            let set_state = |state| {
                move |power: &mut Self, cx: &mut Context<Self>| {
                    power.state = state;
                    cx.notify();
                }
            };
            let error = match platform::hold_idle_request(request, reason).await {
                Ok(lost) => {
                    power.update(cx, set_state(IdlePowerState::Active)).ok();
                    lost.await
                }
                Err(error) => error,
            };
            log::warn!("idle inhibition unavailable: {error:#}");
            power.update(cx, set_state(IdlePowerState::Failed)).ok();
        }));
    }
}
