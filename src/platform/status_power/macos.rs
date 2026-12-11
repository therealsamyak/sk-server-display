use anyhow::{Context as _, Result, anyhow};
use gpui::{ActivityGuard, App};
use gpui_apple::AppleActivity;
use objc2_core_foundation::{CFBoolean, CFNumber, CFString, CFType};
use objc2_core_graphics::{CGError, CGGetOnlineDisplayList};
use objc2_foundation::NSActivityOptions;
use objc2_io_kit::{
    IOPSCopyPowerSourcesInfo, IOPSCopyPowerSourcesList, IOPSGetPowerSourceDescription,
    IOPSGetProvidingPowerSourceType, kIOPSCurrentCapacityKey, kIOPSCurrentKey,
    kIOPSInternalBatteryType, kIOPSIsChargingKey, kIOPSIsPresentKey, kIOPSMaxCapacityKey,
    kIOPSTimeToEmptyKey, kIOPSTypeKey, kIOPSVoltageKey,
};

use super::{
    AC_ONLY_BATTERY_LABEL, BatteryPowerState, BatteryReader, BatteryReading, DisplayPowerWindow,
    DisplaySleepRefused, IdleRequest, format_battery_status, run_display_power_command,
};

/// Reads the built-in battery from a macOS power-source snapshot.
#[expect(
    unsafe_code,
    reason = "IOKit exposes built-in battery fields through opaque snapshots"
)]
pub(super) async fn read_battery_status(_: &mut BatteryReader) -> Option<BatteryReading> {
    // Temporary unsafe for charge rate and time. Uzu uses the same IOKit snapshot APIs.
    // https://github.com/trymirai/uzu/blob/8fd73f041d6971bdae84e846c80fadb3e09b38c5/crates/legacy/keisoku/src/sys/battery.rs#L9-L29
    let snapshot = IOPSCopyPowerSourcesInfo()?;
    // SAFETY: only the live IOKit snapshot is passed to its list accessor.
    let sources = unsafe { IOPSCopyPowerSourcesList(Some(&snapshot)) }?;
    // SAFETY: IOKit guarantees that each source handle is a CFType.
    let sources = unsafe { sources.cast_unchecked::<CFType>() };
    // Temporary unsafe to distinguish AC, battery, and UPS. Hammerspoon uses this API.
    // https://github.com/Hammerspoon/hammerspoon/blob/f3928953b584a91ed74d0402ddd6dfb2f9b97629/extensions/battery/libbattery.m#L64-L72
    // SAFETY: the live snapshot came from IOPSCopyPowerSourcesInfo.
    let state = unsafe { IOPSGetProvidingPowerSourceType(Some(&snapshot)) }
        .as_deref()
        .and_then(mac_power_state);
    let battery_type = CFString::from_str(kIOPSInternalBatteryType.to_str().ok()?);
    for source in sources.iter() {
        // SAFETY: the source belongs to the same live snapshot.
        let description = unsafe { IOPSGetPowerSourceDescription(Some(&snapshot), Some(&source)) }?;
        // SAFETY: IOKit guarantees CFString keys and CFType values.
        let description = unsafe { description.cast_unchecked::<CFString, CFType>() };
        let lookup =
            |key: &std::ffi::CStr| description.get(&CFString::from_str(key.to_str().ok()?));
        let is_internal = lookup(kIOPSTypeKey)
            .and_then(|kind| kind.downcast::<CFString>().ok())
            .is_some_and(|kind| *kind == *battery_type);
        if !is_internal {
            continue;
        }
        let flag = |key| lookup(key).and_then(|value| value.downcast::<CFBoolean>().ok());
        if flag(kIOPSIsPresentKey).is_some_and(|flag| !flag.as_bool()) {
            continue;
        }
        let capacity = |key| lookup(key)?.downcast::<CFNumber>().ok()?.as_f64();
        let percent = capacity(kIOPSCurrentCapacityKey)
            .zip(capacity(kIOPSMaxCapacityKey).filter(|max| *max > 0.0))
            .map(|(current, max)| current / max * 100.0);
        let state = if flag(kIOPSIsChargingKey).is_some_and(|flag| flag.as_bool()) {
            Some(BatteryPowerState::Charging)
        } else {
            state
        };
        let mut reading = BatteryReading::new(format_battery_status(percent, state)?);
        reading.on_battery = matches!(state, Some(BatteryPowerState::OnBattery));
        reading.net_watts = capacity(kIOPSCurrentKey)
            .zip(capacity(kIOPSVoltageKey).filter(|voltage| *voltage > 0.0))
            .map(|(current, voltage)| (current * voltage) / 1_000_000.0)
            .filter(|watts| watts.is_finite());
        if reading.on_battery {
            reading.remaining_seconds = lookup(kIOPSTimeToEmptyKey)
                .and_then(|minutes| minutes.downcast::<CFNumber>().ok()?.as_i64())
                .and_then(|minutes| u64::try_from(minutes).ok()?.checked_mul(60));
        }
        return Some(reading);
    }
    matches!(state, Some(BatteryPowerState::PluggedIn))
        .then(|| BatteryReading::new(AC_ONLY_BATTERY_LABEL.into()))
}

fn mac_power_state(source: &CFString) -> Option<BatteryPowerState> {
    if source == &*CFString::from_str("AC Power") {
        Some(BatteryPowerState::PluggedIn)
    } else if source == &*CFString::from_str("Battery Power") {
        Some(BatteryPowerState::OnBattery)
    } else {
        None
    }
}

/// Owns the macOS activity that blocks idle sleep.
pub(super) struct DisplayPowerMonitor {
    _activity: ActivityGuard,
}

impl DisplayPowerMonitor {
    /// Blocks idle system sleep, and idle display sleep when requested.
    pub(super) fn start(request: IdleRequest, reason: &'static str, _: &App) -> Result<Self> {
        let options = match request {
            IdleRequest::DisplayAndSystem => {
                NSActivityOptions::IdleDisplaySleepDisabled
                    | NSActivityOptions::IdleSystemSleepDisabled
            }
            IdleRequest::SystemOnly => NSActivityOptions::IdleSystemSleepDisabled,
        };
        Ok(Self {
            _activity: AppleActivity::begin(reason, options),
        })
    }
}

/// Sleeps the displays with `pmset`, or wakes them with a user activity
/// assertion from `caffeinate`. The computer stays awake.
pub(crate) async fn set_display_power(on: bool, _: DisplayPowerWindow) -> Result<()> {
    if on {
        return run_display_power_command("/usr/bin/caffeinate", &["-u", "-t", "1"]);
    }
    // GPUI lists active displays, which hide hardware mirrors. `pmset`
    // sleeps every display, so count online displays first.
    let refusal = match online_display_count() {
        Some(1) => return run_display_power_command("/usr/bin/pmset", &["displaysleepnow"]),
        Some(count) => anyhow!("sleep needs one display, and {count} are connected"),
        None => anyhow!("could not count the connected displays"),
    };
    Err(DisplaySleepRefused(refusal).into())
}

/// Starts the `caffeinate` wake without waiting for it, for a quit that
/// cannot wait. `caffeinate -u -t 1` holds its assertion for one second
/// before it exits, longer than GPUI waits at quit.
pub(crate) fn start_display_wake() -> Result<()> {
    std::process::Command::new("/usr/bin/caffeinate")
        .args(["-u", "-t", "1"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .context("could not start caffeinate")?;
    Ok(())
}

/// Number of connected displays, including hardware mirrors and sleeping displays.
#[expect(unsafe_code, reason = "GPUI has no online display count")]
fn online_display_count() -> Option<u32> {
    let mut count = 0;
    // SAFETY: a null list asks only for the count, which goes to a valid u32.
    let error = unsafe { CGGetOnlineDisplayList(0, std::ptr::null_mut(), &raw mut count) };
    (error == CGError::Success).then_some(count)
}
