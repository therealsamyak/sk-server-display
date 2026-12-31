use std::{
    ffi::CStr,
    process::{Command, Stdio},
};

use anyhow::{Context as _, Result};
use gpui::{App, AppContext as _, Task};
use gpui_apple::AppleActivity;
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_graphics::{CGError, CGGetOnlineDisplayList};
use objc2_foundation::NSActivityOptions;
use objc2_io_kit::{
    IOPSCopyPowerSourcesInfo, IOPSCopyPowerSourcesList, IOPSGetPowerSourceDescription,
    kIOPSCurrentCapacityKey, kIOPSCurrentKey, kIOPSInternalBatteryType, kIOPSIsChargingKey,
    kIOPSIsPresentKey, kIOPSMaxCapacityKey, kIOPSPowerSourceStateKey, kIOPSTimeToEmptyKey,
    kIOPSTypeKey, kIOPSUPSType, kIOPSVoltageKey,
};

use super::{
    BatteryReading, DisplayPowerError, IdleRequest, battery::BatteryPowerState,
    helper::run_display_helper,
};

pub(crate) fn display_sleep_power_limit() -> Option<String> {
    None
}

/// macOS lets only the user change its lock.
pub(crate) fn stay_signed_in_supported() -> bool {
    false
}

/// One battery or UPS in a snapshot of IOKit.
struct PowerSource(CFRetained<CFDictionary<CFString, CFType>>);

impl PowerSource {
    fn value(&self, key: &CStr) -> Option<CFRetained<CFType>> {
        self.0.get(&CFString::from_str(key.to_str().ok()?))
    }

    fn text(&self, key: &CStr) -> Option<String> {
        Some(self.value(key)?.downcast::<CFString>().ok()?.to_string())
    }

    fn number(&self, key: &CStr) -> Option<f64> {
        self.value(key)?.downcast::<CFNumber>().ok()?.as_f64()
    }

    fn flag(&self, key: &CStr) -> Option<bool> {
        Some(self.value(key)?.downcast::<CFBoolean>().ok()?.as_bool())
    }

    fn is_type(&self, kind: &CStr) -> bool {
        self.text(kIOPSTypeKey).as_deref() == kind.to_str().ok()
    }

    fn battery_state(&self) -> Option<BatteryPowerState> {
        if self.flag(kIOPSIsChargingKey) == Some(true) {
            return Some(BatteryPowerState::Charging);
        }
        match self.text(kIOPSPowerSourceStateKey)?.as_str() {
            "AC Power" => Some(BatteryPowerState::PluggedIn),
            "Battery Power" => Some(BatteryPowerState::OnBattery),
            _ => None,
        }
    }

    /// `ups_on_battery` hides the mains power that a laptop sees at a UPS that drains.
    fn battery_reading(&self, ups_on_battery: bool) -> Option<BatteryReading> {
        let max = self.number(kIOPSMaxCapacityKey).filter(|max| *max > 0.0);
        let percent = self.number(kIOPSCurrentCapacityKey).zip(max);
        let state = self
            .battery_state()
            .filter(|state| !(ups_on_battery && *state == BatteryPowerState::PluggedIn));
        let mut reading =
            BatteryReading::new(percent.map(|(charge, max)| charge / max * 100.0), state)?;
        let voltage = self.number(kIOPSVoltageKey).filter(|volts| *volts > 0.0);
        reading.net_watts = self
            .number(kIOPSCurrentKey)
            .zip(voltage)
            .map(|(current, voltage)| current * voltage / 1_000_000.0);
        reading.remaining_seconds = self
            .number(kIOPSTimeToEmptyKey)
            .filter(|minutes| reading.on_battery && *minutes >= 0.0)
            .map(|minutes| minutes as u64 * 60);
        Some(reading)
    }
}

#[expect(unsafe_code, reason = "only IOKit has the battery")]
fn power_sources() -> Option<Vec<PowerSource>> {
    let snapshot = IOPSCopyPowerSourcesInfo()?;
    // SAFETY: only the live IOKit snapshot is passed to its list accessor.
    let sources = unsafe { IOPSCopyPowerSourcesList(Some(&snapshot)) }?;
    // SAFETY: IOKit guarantees that each source handle is a CFType.
    let sources = unsafe { sources.cast_unchecked::<CFType>() };
    let describe = |source: CFRetained<CFType>| {
        // SAFETY: the source belongs to the same live snapshot.
        let description = unsafe { IOPSGetPowerSourceDescription(Some(&snapshot), Some(&source)) }?;
        // SAFETY: IOKit guarantees CFString keys and CFType values.
        Some(PowerSource(unsafe {
            CFRetained::cast_unchecked(description)
        }))
    };
    sources.iter().map(describe).collect()
}

pub(super) async fn read_battery_status() -> Option<BatteryReading> {
    let mut sources = power_sources()?;
    sources.retain(|source| source.flag(kIOPSIsPresentKey) != Some(false));
    // IOKit reports a disconnected UPS as "Off Line".
    let ups_on_battery = sources.iter().any(|source| {
        source.is_type(kIOPSUPSType)
            && matches!(
                source.text(kIOPSPowerSourceStateKey).as_deref(),
                Some("Battery Power" | "UPS Power")
            )
    });
    let battery = sources
        .iter()
        .find(|source| source.is_type(kIOPSInternalBatteryType));
    match battery {
        Some(battery) => battery.battery_reading(ups_on_battery),
        None if ups_on_battery => None,
        None => BatteryReading::without_battery(),
    }
}

/// The returned future holds the request, and never ends.
pub(super) async fn hold_idle_request(
    request: IdleRequest,
    reason: &'static str,
) -> Result<impl Future<Output = anyhow::Error>> {
    let options = match request {
        IdleRequest::DisplayAndSystem => {
            NSActivityOptions::IdleDisplaySleepDisabled | NSActivityOptions::IdleSystemSleepDisabled
        }
        IdleRequest::SystemOnly => NSActivityOptions::IdleSystemSleepDisabled,
    };
    let activity = AppleActivity::begin(reason, options);
    Ok(async move {
        let _activity = activity;
        std::future::pending().await
    })
}

/// Counts hardware mirrors and sleeping displays too, which GPUI does not list.
#[expect(unsafe_code, reason = "GPUI has no online display count")]
pub(crate) fn connected_display_count(_: &App) -> usize {
    let mut count = 0;
    // SAFETY: a null list asks only for the count, which goes to a valid u32.
    let error = unsafe { CGGetOnlineDisplayList(0, std::ptr::null_mut(), &raw mut count) };
    if error == CGError::Success {
        count as usize
    } else {
        0
    }
}

/// Sleeps the displays, or wakes them with a user activity. The computer stays awake.
pub(crate) fn set_display_power(
    on: bool,
    _stay_signed_in: bool,
    cx: &App,
) -> Task<Result<(), DisplayPowerError>> {
    cx.background_spawn(async move {
        if on {
            start_wake()
        } else {
            run_display_helper("/usr/bin/pmset", &["displaysleepnow"]).map(drop)
        }
        .map_err(DisplayPowerError::Failed)
    })
}

/// Does not wait for `caffeinate`, which keeps its activity for one second. That is longer
/// than GPUI waits at quit.
fn start_wake() -> Result<()> {
    let mut caffeinate = Command::new("/usr/bin/caffeinate")
        .args(["-u", "-t", "1"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("could not start caffeinate")?;
    std::thread::spawn(move || caffeinate.wait());
    Ok(())
}
