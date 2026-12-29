use std::{cell::RefCell, rc::Rc};

use anyhow::{Context as _, Result, anyhow, ensure};
use gpui::{Context, Subscription};
use windows::{
    System::Power::PowerManager,
    Win32::{
        Foundation::{HANDLE, HWND, LPARAM, WPARAM},
        System::{
            Power::{
                BATTERY_UNKNOWN_RATE, BATTERY_UNKNOWN_TIME, CallNtPowerInformation,
                POWER_REQUEST_TYPE, PowerClearRequest, PowerCreateRequest,
                PowerRequestDisplayRequired, PowerRequestSystemRequired, PowerSetRequest,
                SYSTEM_BATTERY_STATE, SYSTEM_POWER_CAPABILITIES, SystemBatteryState,
                SystemPowerCapabilities,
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
    BatteryReader, BatteryReading, DisplayPowerWindow, DisplaySleepRefused, IdleRequest,
    ensure_one_active_display, system_battery_reading,
};
use crate::platform::display_windows::active_display_target_count;

mod idle_display;
mod sign_in_delay;

pub(crate) use sign_in_delay::sign_in_delay_suspended;
use sign_in_delay::{restore_sign_in_delay, suspend_sign_in_delay};

/// Owns the Windows idle requests and renews them after a manual suspend.
pub(super) struct DisplayPowerMonitor {
    _sleep: Subscription,
    _wake: Subscription,
    _requests: Rc<RefCell<Option<IdlePowerRequests>>>,
}

impl DisplayPowerMonitor {
    /// Blocks idle system sleep, and idle display sleep when requested.
    pub(super) fn start(
        request: IdleRequest,
        reason: &'static str,
        cx: &Context<super::StatusPower>,
    ) -> Result<Self> {
        let kinds = match request {
            IdleRequest::DisplayAndSystem => DISPLAY_AND_SYSTEM_REQUESTS,
            IdleRequest::SystemOnly => SYSTEM_ONLY_REQUESTS,
        };
        let requests = Rc::new(RefCell::new(Some(IdlePowerRequests::acquire(
            kinds, reason,
        )?)));
        let sleep_requests = Rc::downgrade(&requests);
        let wake_requests = sleep_requests.clone();
        let sleep = cx.on_system_sleep(move |_| {
            if let Some(requests) = sleep_requests.upgrade() {
                requests.replace(None);
            }
        });
        let power = cx.weak_entity();
        let wake = cx.on_system_wake(move |cx| {
            let Some(requests) = wake_requests.upgrade() else {
                return;
            };
            // Windows cancels active requests on user-initiated sleep.
            requests.replace(None);
            let state = match IdlePowerRequests::acquire(kinds, reason) {
                Ok(active) => {
                    requests.replace(Some(active));
                    super::IdlePowerState::Active
                }
                Err(error) => {
                    log::warn!("could not renew idle inhibition: {error:#}");
                    super::IdlePowerState::Failed
                }
            };
            let _ = power.update(cx, |power, cx| {
                power.state = state;
                cx.notify();
            });
        });
        Ok(Self {
            _sleep: sleep,
            _wake: wake,
            _requests: requests,
        })
    }
}

fn battery_state() -> Option<SYSTEM_BATTERY_STATE> {
    let mut state = SYSTEM_BATTERY_STATE::default();
    query_power_information(PowerInformation::Battery(&mut state)).then_some(state)
}

/// Windows reports charge against the current full capacity, even on worn batteries.
pub(super) async fn read_battery_status(_: &mut BatteryReader) -> Option<BatteryReading> {
    let state = battery_state()?;
    let mut reading = system_battery_reading(
        state.AcOnLine,
        state.BatteryPresent,
        state.Charging,
        PowerManager::RemainingChargePercent().ok().map(f64::from),
    )?;
    if state.BatteryPresent && state.Rate != BATTERY_UNKNOWN_RATE {
        reading.net_watts = Some(f64::from(state.Rate.cast_signed()) / 1000.0);
    }
    if reading.on_battery && state.EstimatedTime != BATTERY_UNKNOWN_TIME {
        reading.remaining_seconds = Some(u64::from(state.EstimatedTime));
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
///
/// With `stay_signed_in`, Windows does not lock until the display is on again.
pub(crate) async fn set_display_power(
    on: bool,
    stay_signed_in: bool,
    window: DisplayPowerWindow,
) -> Result<()> {
    if on {
        let woke = wake_display();
        // Also after a failed wake, so a dark computer can lock.
        restore_sign_in_delay()?;
        return woke;
    }
    if stay_signed_in && stay_signed_in_supported() {
        suspend_sign_in_delay().map_err(DisplaySleepRefused)?;
    } else {
        restore_sign_in_delay().map_err(DisplaySleepRefused)?;
    }
    let slept = turn_display_off(window);
    // Report why the sleep failed, not a failed restore after it.
    if slept.is_err()
        && let Err(error) = restore_sign_in_delay()
    {
        log::warn!("{error:#}");
    }
    slept
}

/// Whether Windows locks a set time after the display turns off.
pub(crate) fn stay_signed_in_supported() -> bool {
    modern_standby_present()
}

#[expect(unsafe_code, reason = "GPUI has no Windows monitor power command")]
fn turn_display_off(window: DisplayPowerWindow) -> Result<()> {
    const MONITOR_OFF: isize = 2;
    // GPUI counts HMONITOR handles, and one handle can cover several cloned
    // monitors. The command turns off all of them, so count the targets.
    let count = active_display_target_count()
        .ok_or_else(|| DisplaySleepRefused(anyhow!("could not count the active displays")))?;
    ensure_one_active_display(count).map_err(DisplaySleepRefused)?;
    if modern_standby_present() {
        return Ok(idle_display::turn_display_off_when_idle().map_err(DisplaySleepRefused)?);
    }
    let hwnd = window.0.ok_or_else(|| {
        DisplaySleepRefused(anyhow!("no status window can send the monitor command"))
    })?;
    // Temporary unsafe for monitor power. The SC_MONITORPOWER system command
    // is the documented Win32 way to turn monitors off.
    // https://learn.microsoft.com/en-us/windows/win32/menurc/wm-syscommand
    // The app's own window handles the command with DefWindowProc. SendMessage
    // returns after that window handled it, so no sleep can arrive after a wake.
    let hwnd = HWND(hwnd as *mut _);
    let power_command = Some(WPARAM(SC_MONITORPOWER as usize));
    let monitor_off = Some(LPARAM(MONITOR_OFF));
    // SAFETY: the message has no pointer arguments. A closed window makes the call return 0.
    unsafe { SendMessageW(hwnd, WM_SYSCOMMAND, power_command, monitor_off) };
    Ok(())
}

/// Turns the monitors back on, also while the session is locked.
///
/// Only input wakes a dark display. A display power request keeps it on, but
/// does not wake it.
fn wake_display() -> Result<()> {
    send_wake_input()?;
    idle_display::ensure_display_turns_on()
}

/// Sends a zero mouse move.
///
/// Windows 8 and later ignore the monitor-on command. A zero mouse move is
/// user input, which turns the monitors back on without moving the pointer.
#[expect(unsafe_code, reason = "GPUI has no input injection")]
fn send_wake_input() -> Result<()> {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: MOUSEEVENTF_MOVE,
                ..Default::default()
            },
        },
    };
    const INPUT_SIZE: i32 = {
        let size = size_of::<INPUT>();
        assert!(size <= i32::MAX as usize);
        size as i32
    };
    // SAFETY: one initialized input record with its exact size.
    let sent = unsafe { SendInput(&[input], INPUT_SIZE) };
    ensure!(sent == 1, "could not send the wake input");
    Ok(())
}

/// Why the display must stay on now, if the power state does not allow sleep.
///
/// On a Modern Standby computer on battery, Windows ends the system-required
/// request a few minutes after the sleep timeout. The computer could then go
/// to standby with the display off, and camera wake would stop.
pub(crate) fn display_sleep_power_limit() -> Option<String> {
    // If the snapshot fails, do not assume AC power on a Modern Standby device.
    let on_battery = battery_state().is_none_or(|state| !state.AcOnLine);
    (on_battery && modern_standby_present()).then(|| {
        "Sleep needs AC power on this computer. On battery, Windows can go to standby.".into()
    })
}

fn modern_standby_present() -> bool {
    let mut capabilities = SYSTEM_POWER_CAPABILITIES::default();
    query_power_information(PowerInformation::Capabilities(&mut capabilities)) && capabilities.AoAc
}

enum PowerInformation<'a> {
    Battery(&'a mut SYSTEM_BATTERY_STATE),
    Capabilities(&'a mut SYSTEM_POWER_CAPABILITIES),
}

#[expect(
    unsafe_code,
    reason = "Win32 supplies battery estimates and Modern Standby support"
)]
fn query_power_information(information: PowerInformation<'_>) -> bool {
    let (level, output, size) = match information {
        PowerInformation::Battery(buffer) => (
            SystemBatteryState,
            std::ptr::from_mut(buffer).cast(),
            const {
                let size = size_of::<SYSTEM_BATTERY_STATE>();
                assert!(size <= u32::MAX as usize);
                size as u32
            },
        ),
        PowerInformation::Capabilities(buffer) => (
            SystemPowerCapabilities,
            std::ptr::from_mut(buffer).cast(),
            const {
                let size = size_of::<SYSTEM_POWER_CAPABILITIES>();
                assert!(size <= u32::MAX as usize);
                size as u32
            },
        ),
    };
    // SAFETY: these levels take no input. The match pairs each level with a writable buffer of its required type and size.
    unsafe { CallNtPowerInformation(level, None, 0, Some(output), size) }.is_ok()
}
