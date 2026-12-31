use std::time::Duration;

use gpui::{AppContext as _, Context, Task};

use super::platform;

const BATTERY_POLL_INTERVAL: Duration = Duration::from_secs(5);

/// Battery of the computer that runs the dashboard.
pub(crate) struct LocalBatteryStatus {
    reading: Option<BatteryReading>,
    _poll: Task<()>,
}

/// Battery status, and estimates if the operating system has them.
#[derive(Debug, PartialEq)]
pub(crate) struct BatteryReading {
    pub label: String,
    pub net_watts: Option<f64>,
    pub remaining_seconds: Option<u64>,
    pub on_battery: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BatteryPowerState {
    Charging,
    PluggedIn,
    OnBattery,
}

impl BatteryPowerState {
    #[cfg(not(target_os = "macos"))]
    pub(super) fn from_flags(charging: bool, plugged_in: bool) -> Self {
        match (charging, plugged_in) {
            (true, _) => Self::Charging,
            (false, true) => Self::PluggedIn,
            (false, false) => Self::OnBattery,
        }
    }
}

impl BatteryReading {
    /// A battery without estimates. `None` if neither the charge nor the state is known.
    pub(super) fn new(percent: Option<f64>, state: Option<BatteryPowerState>) -> Option<Self> {
        let percent = percent
            .filter(|percent| (0.0..=100.0).contains(percent))
            .map(|percent| format!("{percent:.0}%"));
        let state_text = state.map(|state| match state {
            BatteryPowerState::Charging => "charging".to_owned(),
            BatteryPowerState::PluggedIn => "plugged in".to_owned(),
            BatteryPowerState::OnBattery => "on battery".to_owned(),
        });
        let parts: Vec<_> = percent.into_iter().chain(state_text).collect();
        (!parts.is_empty()).then(|| Self {
            label: parts.join(" "),
            net_watts: None,
            remaining_seconds: None,
            on_battery: state == Some(BatteryPowerState::OnBattery),
        })
    }

    /// A computer with no battery, on mains power.
    pub(super) fn without_battery() -> Option<Self> {
        Self::new(Some(100.0), Some(BatteryPowerState::PluggedIn))
    }
}

impl LocalBatteryStatus {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let poll = cx.spawn(async |status, cx| {
            loop {
                let reading = cx.background_spawn(platform::read_battery_status()).await;
                let show = |status: &mut Self, cx: &mut Context<Self>| {
                    if status.reading != reading {
                        status.reading = reading;
                        cx.notify();
                    }
                };
                if status.update(cx, show).is_err() {
                    return;
                }
                cx.background_executor().timer(BATTERY_POLL_INTERVAL).await;
            }
        });
        Self {
            reading: None,
            _poll: poll,
        }
    }

    pub(crate) fn battery_reading(&self) -> Option<&BatteryReading> {
        self.reading.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::{BatteryPowerState::*, BatteryReading};

    #[test]
    fn battery_label_shows_what_is_known() {
        for (percent, state, expected) in [
            (Some(12.0), Some(OnBattery), Some("12% on battery")),
            (Some(65.0), Some(Charging), Some("65% charging")),
            (None, Some(PluggedIn), Some("plugged in")),
            (Some(-1.0), Some(OnBattery), Some("on battery")),
            (Some(255.0), Some(Charging), Some("charging")),
            (Some(87.0), None, Some("87%")),
            (None, None, None),
        ] {
            let reading = BatteryReading::new(percent, state);
            assert_eq!(reading.map(|reading| reading.label).as_deref(), expected);
        }
        let mains = BatteryReading::without_battery().unwrap();
        assert_eq!(
            (&*mains.label, mains.on_battery),
            ("100% plugged in", false)
        );
    }
}
