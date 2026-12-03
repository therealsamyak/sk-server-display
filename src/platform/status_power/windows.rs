use std::{cell::RefCell, rc::Rc};

use anyhow::{Context as _, Result, anyhow, ensure};
use gpui::{App, Subscription};
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND, LPARAM, WPARAM},
        System::{
            Power::{
                BATTERY_UNKNOWN_RATE, BATTERY_UNKNOWN_TIME, CallNtPowerInformation,
                GetSystemPowerStatus, POWER_REQUEST_TYPE, PowerClearRequest, PowerCreateRequest,
                PowerRequestDisplayRequired, PowerRequestSystemRequired, PowerSetRequest,
                SYSTEM_BATTERY_STATE, SYSTEM_POWER_CAPABILITIES, SYSTEM_POWER_STATUS,
                SystemBatteryState, SystemPowerCapabilities,
            },
            SystemServices::POWER_REQUEST_CONTEXT_VERSION,
            Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0},
        },
        UI::{
            Input::KeyboardAndMouse::{
                INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT, SendInput,
            },
            WindowsAndMessaging::{SC_MONITORPOWER, SendMessageW, WM_SYSCOMMAND},
        },
    },
    core::{Owned, PWSTR},
};

use super::{
    BatteryReading, DisplayPowerWindow, DisplaySleepRefused, IdleRequest, format_windows_battery,
};
use crate::platform::display_windows::active_display_target_count;

/// Owns the Windows idle requests and renews them after a manual suspend.
pub(super) struct DisplayPowerMonitor {
    _sleep: Subscription,
    _wake: Subscription,
    _requests: Rc<RefCell<Option<IdlePowerRequests>>>,
}

impl DisplayPowerMonitor {
    /// Blocks idle system sleep, and idle display sleep when requested.
    pub(super) fn start(request: IdleRequest, reason: &'static str, cx: &App) -> Result<Self> {
        let kinds = match request {
            IdleRequest::DisplayAndSystem => DISPLAY_AND_SYSTEM_REQUESTS,
            IdleRequest::SystemOnly => SYSTEM_ONLY_REQUESTS,
        };
        let requests = Rc::new(RefCell::new(Some(IdlePowerRequests::acquire(
            kinds, reason,
        )?)));
        let sleep = cx.on_system_sleep({
            let requests = Rc::downgrade(&requests);
            move |_| {
                if let Some(requests) = requests.upgrade() {
                    requests.replace(None);
                }
            }
        });
        let wake = cx.on_system_wake({
            let requests = Rc::downgrade(&requests);
            move |_| {
                let Some(requests) = requests.upgrade() else {
                    return;
                };
                // Windows cancels active requests on user-initiated sleep.
                requests.replace(None);
                match IdlePowerRequests::acquire(kinds, reason) {
                    Ok(active) => {
                        requests.replace(Some(active));
                    }
                    Err(error) => log::warn!("could not renew idle inhibition: {error:#}"),
                }
            }
        });
        Ok(Self {
            _sleep: sleep,
            _wake: wake,
            _requests: requests,
        })
    }
}

#[expect(
    unsafe_code,
    reason = "GetSystemPowerStatus supplies AC and charge flags"
)]
fn read_system_power_status() -> windows::core::Result<SYSTEM_POWER_STATUS> {
    let mut power = SYSTEM_POWER_STATUS::default();
    // Temporary unsafe for AC and charge flags. Zed uses the same status API.
    // https://github.com/zed-industries/zed/blob/6501df15765d66d6c2a2b66b1eb22434ccef3f86/crates/gpui_windows/src/platform.rs#L237-L244
    // SAFETY: `power` is a writable, correctly typed status buffer.
    unsafe { GetSystemPowerStatus(&mut power) }?;
    Ok(power)
}

#[expect(
    unsafe_code,
    reason = "SystemBatteryState supplies signed charge rate and time"
)]
fn read_system_battery_state() -> Option<SYSTEM_BATTERY_STATE> {
    let mut battery = SYSTEM_BATTERY_STATE::default();
    let size = u32::try_from(std::mem::size_of_val(&battery)).ok()?;
    // Temporary unsafe for charge rate and time. Sysinfo uses this API for CPU power.
    // https://github.com/GuillaumeGomez/sysinfo/blob/847a39249bdc82215f6a6e4f2ae5b1c7bdc969ac/src/windows/cpu.rs#L468-L479
    // SAFETY: no input is required. The writable output buffer matches SystemBatteryState.
    let status = unsafe {
        CallNtPowerInformation(
            SystemBatteryState,
            None,
            0,
            Some((&raw mut battery).cast()),
            size,
        )
    };
    (status.is_ok() && battery.BatteryPresent).then_some(battery)
}

/// Formats Windows battery percentage and power state for the dashboard.
pub(super) fn read_battery_status() -> Option<BatteryReading> {
    let power = match read_system_power_status() {
        Ok(power) => power,
        Err(error) => {
            log::debug!("could not read local battery status: {error}");
            return None;
        }
    };
    let label = format_windows_battery(
        power.ACLineStatus,
        power.BatteryFlag,
        power.BatteryLifePercent,
    )?;
    let mut reading = BatteryReading::new(label);
    reading.on_battery = power.ACLineStatus == 0;
    let battery = read_system_battery_state();
    reading.net_watts = battery
        .filter(|battery| battery.Rate != BATTERY_UNKNOWN_RATE)
        .map(|battery| f64::from(battery.Rate.cast_signed()) / 1000.0);
    if reading.on_battery {
        let estimate = if power.BatteryLifeTime != BATTERY_UNKNOWN_TIME {
            Some(power.BatteryLifeTime)
        } else {
            battery
                .filter(|battery| battery.EstimatedTime != BATTERY_UNKNOWN_TIME)
                .map(|battery| battery.EstimatedTime)
        };
        reading.remaining_seconds = estimate.map(u64::from);
    }
    Some(reading)
}

const DISPLAY_AND_SYSTEM_REQUESTS: &[POWER_REQUEST_TYPE] =
    &[PowerRequestDisplayRequired, PowerRequestSystemRequired];
const SYSTEM_ONLY_REQUESTS: &[POWER_REQUEST_TYPE] = &[PowerRequestSystemRequired];

struct IdlePowerRequests {
    // Drop the handle before the UTF-16 reason it borrows.
    handle: Owned<HANDLE>,
    kinds: &'static [POWER_REQUEST_TYPE],
    active: usize,
    _reason: Vec<u16>,
}

impl IdlePowerRequests {
    #[expect(unsafe_code, reason = "GPUI has no Windows display idle request")]
    fn acquire(kinds: &'static [POWER_REQUEST_TYPE], reason: &str) -> Result<Self> {
        // Temporary unsafe for display idle inhibition. Zed uses this API for system idle.
        // https://github.com/zed-industries/zed/blob/6501df15765d66d6c2a2b66b1eb22434ccef3f86/crates/gpui_windows/src/platform.rs#L138-L169
        let mut reason: Vec<u16> = reason.encode_utf16().chain([0]).collect();
        let context = REASON_CONTEXT {
            Version: POWER_REQUEST_CONTEXT_VERSION,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 {
                SimpleReasonString: PWSTR(reason.as_mut_ptr()),
            },
        };
        let mut handle = Owned::<HANDLE>::default();
        // SAFETY: this simple-string context has a UTF-16 reason that outlives the handle.
        *handle =
            unsafe { PowerCreateRequest(&context) }.context("could not create power request")?;
        let mut requests = Self {
            handle,
            kinds,
            active: 0,
            _reason: reason,
        };
        for &request in kinds {
            // SAFETY: the live handle is owned by `requests` and the request type is valid.
            unsafe { PowerSetRequest(*requests.handle, request) }
                .context("could not set idle power request")?;
            requests.active += 1;
        }
        Ok(requests)
    }
}

impl Drop for IdlePowerRequests {
    #[expect(
        unsafe_code,
        reason = "Win32 requires clearing each active idle request"
    )]
    fn drop(&mut self) {
        // Temporary unsafe to balance active requests. Zed uses the same teardown.
        // https://github.com/zed-industries/zed/blob/6501df15765d66d6c2a2b66b1eb22434ccef3f86/crates/gpui_windows/src/platform.rs#L172-L180
        for &request in self.kinds.iter().take(self.active) {
            // SAFETY: every cleared request was set on this live handle.
            if let Err(error) = unsafe { PowerClearRequest(*self.handle, request) } {
                log::warn!("could not clear idle power request: {error}");
            }
        }
    }
}

/// Turns all monitors off or on. The computer stays awake.
///
/// Windows has no per-monitor power command here, so the caller uses it only
/// when the dashboard has the only display.
#[expect(unsafe_code, reason = "GPUI has no Windows monitor power command")]
pub(super) fn set_display_power(on: bool, window: DisplayPowerWindow) -> Result<()> {
    if on {
        return send_wake_input();
    }
    const MONITOR_OFF: isize = 2;
    // GPUI counts HMONITOR handles, and one handle can cover several cloned
    // monitors. The command turns off all of them, so count the targets.
    let refusal = match active_display_target_count() {
        Some(1) => None,
        Some(count) => Some(anyhow!("sleep needs one display, and {count} are active")),
        None => Some(anyhow!("could not count the active displays")),
    };
    if let Some(refusal) = refusal {
        return Err(DisplaySleepRefused(refusal).into());
    }
    let Some(hwnd) = window.hwnd else {
        return Err(
            DisplaySleepRefused(anyhow!("no status window can send the monitor command")).into(),
        );
    };
    // Temporary unsafe for monitor power. The SC_MONITORPOWER system command
    // is the documented Win32 way to turn monitors off.
    // https://learn.microsoft.com/en-us/windows/win32/menurc/wm-syscommand
    // The app's own window handles the command with DefWindowProc. SendMessage
    // returns after that window handled it, so no sleep can arrive after a wake.
    // SAFETY: the message has no pointer arguments. A closed window makes the call return 0.
    unsafe {
        SendMessageW(
            HWND(hwnd as *mut _),
            WM_SYSCOMMAND,
            Some(WPARAM(SC_MONITORPOWER as usize)),
            Some(LPARAM(MONITOR_OFF)),
        );
    }
    Ok(())
}

/// Turns the monitors back on with a zero mouse move.
///
/// Windows 8 and later ignore the monitor-on command. A zero mouse move is
/// user input, which turns the monitors back on without moving the pointer.
#[expect(unsafe_code, reason = "GPUI has no input injection")]
fn send_wake_input() -> Result<()> {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: 0,
                dwFlags: MOUSEEVENTF_MOVE,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let size = i32::try_from(std::mem::size_of::<INPUT>()).context("invalid input size")?;
    // SAFETY: one initialized input record with its exact size.
    let sent = unsafe { SendInput(&[input], size) };
    ensure!(sent == 1, "could not send the wake input");
    Ok(())
}

/// Why the display must stay on now, if the power state does not allow sleep.
///
/// On a Modern Standby computer on battery, Windows ends the system-required
/// request a few minutes after the sleep timeout. The computer could then go
/// to standby with the display off, and camera wake would stop.
pub(super) fn display_sleep_power_limit() -> Option<String> {
    let on_battery = read_system_power_status().is_ok_and(|power| power.ACLineStatus == 0);
    (on_battery && modern_standby_present()).then(|| {
        "Sleep needs AC power on this computer. On battery, Windows can go to standby.".into()
    })
}

#[expect(
    unsafe_code,
    reason = "SystemPowerCapabilities reports Modern Standby support"
)]
fn modern_standby_present() -> bool {
    let mut capabilities = SYSTEM_POWER_CAPABILITIES::default();
    let Ok(size) = u32::try_from(std::mem::size_of_val(&capabilities)) else {
        return false;
    };
    // SAFETY: no input is required. The writable output buffer matches SystemPowerCapabilities.
    let status = unsafe {
        CallNtPowerInformation(
            SystemPowerCapabilities,
            None,
            0,
            Some((&raw mut capabilities).cast()),
            size,
        )
    };
    status.is_ok() && capabilities.AoAc
}
