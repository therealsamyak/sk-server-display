use std::time::Duration;

use gpui::{Context, EventEmitter, Task};

use super::platform;

const BATTERY_POLL_INTERVAL: Duration = Duration::from_secs(5);
pub(super) const AC_ONLY_BATTERY_LABEL: &str = "100% plugged in";

/// Maintains the battery label for the computer running the dashboard.
pub(crate) struct LocalBatteryStatus {
    reading: Option<BatteryReading>,
    _poll: Task<()>,
}

/// The compact battery label changed.
pub(crate) struct BatteryLabelChanged;

impl EventEmitter<BatteryLabelChanged> for LocalBatteryStatus {}

/// Local battery status and optional estimates from the operating system.
#[derive(PartialEq)]
pub(crate) struct BatteryReading {
    pub label: String,
    pub net_watts: Option<f64>,
    pub remaining_seconds: Option<u64>,
    pub on_battery: bool,
}

impl BatteryReading {
    pub(super) fn new(label: String) -> Self {
        Self {
            label,
            net_watts: None,
            remaining_seconds: None,
            on_battery: false,
        }
    }
}

impl LocalBatteryStatus {
    /// Reads local battery status on the background executor.
    pub(crate) fn new_local_battery_status(cx: &mut Context<Self>) -> Self {
        let poll = cx.spawn(async |status, cx| {
            let executor = cx.background_executor().clone();
            let mut reader = BatteryReader::default();
            loop {
                let (next_reader, reading) = executor
                    .spawn(async move {
                        let reading = platform::read_battery_status(&mut reader).await;
                        (reader, reading)
                    })
                    .await;
                reader = next_reader;
                if status
                    .update(cx, |status, cx| {
                        if status.reading != reading {
                            let old_label = status.battery_label();
                            let new_label = reading.as_ref().map(|reading| reading.label.as_str());
                            if old_label != new_label {
                                cx.emit(BatteryLabelChanged);
                            }
                            status.reading = reading;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
                executor.timer(BATTERY_POLL_INTERVAL).await;
            }
        });
        Self {
            reading: None,
            _poll: poll,
        }
    }

    /// Returns the most recent local battery label.
    pub(crate) fn battery_label(&self) -> Option<&str> {
        self.battery_reading().map(|reading| reading.label.as_str())
    }

    /// Returns the operating system's latest battery telemetry.
    pub(crate) fn battery_reading(&self) -> Option<&BatteryReading> {
        self.reading.as_ref()
    }
}

#[cfg(target_os = "linux")]
type BatteryReader = Option<ashpd::zbus::Connection>;
#[cfg(not(target_os = "linux"))]
#[derive(Default)]
pub(super) struct BatteryReader {}

#[derive(Clone, Copy)]
pub(super) enum BatteryPowerState {
    Charging,
    PluggedIn,
    OnBattery,
}

pub(super) fn format_battery_status(
    percent: Option<f64>,
    state: Option<BatteryPowerState>,
) -> Option<String> {
    let percent = percent.filter(|value| (0.0..=100.0).contains(value));
    let state = state.map(|state| match state {
        BatteryPowerState::Charging => "charging",
        BatteryPowerState::PluggedIn => "plugged in",
        BatteryPowerState::OnBattery => "on battery",
    });
    match (percent, state) {
        (Some(percent), Some(state)) => Some(format!("{percent:.0}% {state}")),
        (Some(percent), None) => Some(format!("{percent:.0}%")),
        (None, Some(state)) => Some(state.into()),
        (None, None) => None,
    }
}

#[cfg(any(target_os = "windows", test))]
pub(super) fn windows_battery_reading(
    ac: bool,
    present: bool,
    charging: bool,
    charge_percent: Option<i32>,
) -> Option<BatteryReading> {
    if !present {
        return ac.then(|| BatteryReading::new(AC_ONLY_BATTERY_LABEL.into()));
    }
    let percent = charge_percent.map(f64::from);
    let state = if charging {
        BatteryPowerState::Charging
    } else if ac {
        BatteryPowerState::PluggedIn
    } else {
        BatteryPowerState::OnBattery
    };
    let mut reading = BatteryReading::new(format_battery_status(percent, Some(state))?);
    reading.on_battery = !ac;
    Some(reading)
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn mac_battery_label(
    internal: Option<(Option<f64>, Option<BatteryPowerState>)>,
    ups_on_battery: bool,
) -> Option<String> {
    match internal {
        Some((percent, Some(BatteryPowerState::PluggedIn))) if ups_on_battery => {
            format_battery_status(percent, None)
        }
        Some((percent, state)) => format_battery_status(percent, state),
        None if ups_on_battery => None,
        None => Some(AC_ONLY_BATTERY_LABEL.into()),
    }
}

/// IOKit reports disconnected UPS devices as "Off Line".
#[cfg(any(target_os = "macos", test))]
pub(super) fn mac_ups_discharging(state: Option<&str>) -> bool {
    matches!(state, Some("Battery Power" | "UPS Power"))
}
