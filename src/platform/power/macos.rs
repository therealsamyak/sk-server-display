use anyhow::{Context as _, Result, anyhow};
use gpui::{ActivityGuard, App};
use gpui_apple::AppleActivity;
use objc2_core_foundation::{CFBoolean, CFNumber, CFString, CFType};
use objc2_core_graphics::{CGError, CGGetOnlineDisplayList};
use objc2_foundation::NSActivityOptions;
use objc2_io_kit::{
    IOPSCopyPowerSourcesInfo, IOPSCopyPowerSourcesList, IOPSGetPowerSourceDescription,
    kIOPSCurrentCapacityKey, kIOPSCurrentKey, kIOPSInternalBatteryType, kIOPSIsChargingKey,
    kIOPSIsPresentKey, kIOPSMaxCapacityKey, kIOPSPowerSourceStateKey, kIOPSTimeToEmptyKey,
    kIOPSTypeKey, kIOPSUPSType, kIOPSVoltageKey,
};

use super::{
    BatteryPowerState, BatteryReader, BatteryReading, DisplayPowerWindow, DisplaySleepRefused,
    IdleRequest, mac_battery_label, mac_ups_discharging, run_display_power_command,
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
    let battery_type = CFString::from_str(kIOPSInternalBatteryType.to_str().ok()?);
    let ups_type = CFString::from_str(kIOPSUPSType.to_str().ok()?);
    let mut ups_on_battery = false;
    let mut internal = None;
    let mut net_watts = None;
    let mut remaining_seconds = None;
    for source in sources.iter() {
        // SAFETY: the source belongs to the same live snapshot.
        let description = unsafe { IOPSGetPowerSourceDescription(Some(&snapshot), Some(&source)) }?;
        // SAFETY: IOKit guarantees CFString keys and CFType values.
        let description = unsafe { description.cast_unchecked::<CFString, CFType>() };
        let lookup =
            |key: &std::ffi::CStr| description.get(&CFString::from_str(key.to_str().ok()?));
        let flag = |key| lookup(key).and_then(|value| value.downcast::<CFBoolean>().ok());
        if flag(kIOPSIsPresentKey).is_some_and(|flag| !flag.as_bool()) {
            continue;
        }
        let Some(kind) = lookup(kIOPSTypeKey).and_then(|v| v.downcast::<CFString>().ok()) else {
            continue;
        };
        let source_state = lookup(kIOPSPowerSourceStateKey)
            .and_then(|value| value.downcast::<CFString>().ok())
            .map(|state| state.to_string());
        if *kind == *ups_type {
            // A laptop can see AC at its adapter while the UPS itself is draining.
            ups_on_battery |= mac_ups_discharging(source_state.as_deref());
            continue;
        }
        if *kind != *battery_type || internal.is_some() {
            continue;
        }
        let capacity = |key| lookup(key)?.downcast::<CFNumber>().ok()?.as_f64();
        let percent = capacity(kIOPSCurrentCapacityKey)
            .zip(capacity(kIOPSMaxCapacityKey).filter(|max| *max > 0.0))
            .map(|(current, max)| current / max * 100.0);
        let state = if flag(kIOPSIsChargingKey).is_some_and(|flag| flag.as_bool()) {
            Some(BatteryPowerState::Charging)
        } else {
            match source_state.as_deref() {
                Some("AC Power") => Some(BatteryPowerState::PluggedIn),
                Some("Battery Power") => Some(BatteryPowerState::OnBattery),
                _ => None,
            }
        };
        net_watts = capacity(kIOPSCurrentKey)
            .zip(capacity(kIOPSVoltageKey).filter(|voltage| *voltage > 0.0))
            .map(|(current, voltage)| (current * voltage) / 1_000_000.0)
            .filter(|watts| watts.is_finite());
        if matches!(state, Some(BatteryPowerState::OnBattery)) {
            remaining_seconds = lookup(kIOPSTimeToEmptyKey)
                .and_then(|minutes| minutes.downcast::<CFNumber>().ok()?.as_i64())
                .and_then(|minutes| u64::try_from(minutes).ok()?.checked_mul(60));
        }
        internal = Some((percent, state));
    }
    Some(BatteryReading {
        label: mac_battery_label(internal, ups_on_battery)?,
        on_battery: matches!(internal, Some((_, Some(BatteryPowerState::OnBattery)))),
        net_watts,
        remaining_seconds,
    })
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

const CAFFEINATE: &str = "/usr/bin/caffeinate";
const CAFFEINATE_WAKE_ARGS: [&str; 3] = ["-u", "-t", "1"];

/// Sleeps the displays with `pmset`, or wakes them with a user activity
/// assertion from `caffeinate`. The computer stays awake.
pub(crate) async fn set_display_power(on: bool, _: bool, _: DisplayPowerWindow) -> Result<()> {
    if on {
        return run_display_power_command(CAFFEINATE, &CAFFEINATE_WAKE_ARGS);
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
    std::process::Command::new(CAFFEINATE)
        .args(CAFFEINATE_WAKE_ARGS)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .context("could not start caffeinate")?;
    Ok(())
}

/// Number of connected displays, including hardware mirrors and sleeping displays.
#[expect(unsafe_code, reason = "GPUI has no online display count")]
pub(super) fn online_display_count() -> Option<u32> {
    let mut count = 0;
    // SAFETY: a null list asks only for the count, which goes to a valid u32.
    let error = unsafe { CGGetOnlineDisplayList(0, std::ptr::null_mut(), &raw mut count) };
    (error == CGError::Success).then_some(count)
}
