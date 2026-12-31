use anyhow::{Context as _, Result, anyhow, ensure};
use gpui::{App, AppContext as _, Task};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::{
    System::Power::PowerManager,
    Win32::{
        Foundation::{HANDLE, HWND, LPARAM, WPARAM},
        System::{
            Power::{
                BATTERY_UNKNOWN_RATE, BATTERY_UNKNOWN_TIME, CallNtPowerInformation,
                POWER_INFORMATION_LEVEL, POWER_REQUEST_TYPE, PowerClearRequest, PowerCreateRequest,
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
    BatteryReading,
    DisplayPowerError::{self, Failed, Refused},
    IdleRequest,
    battery::BatteryPowerState,
};
use crate::platform::display_windows::active_display_target_count;

mod idle_display;
mod sign_in_delay;

use sign_in_delay::SignInDelay;
pub(crate) use sign_in_delay::sign_in_delay_suspended;

/// Windows reports charge against the current full capacity, even on worn batteries.
pub(super) async fn read_battery_status() -> Option<BatteryReading> {
    let battery = battery_state()?;
    if !battery.BatteryPresent {
        return BatteryReading::without_battery().filter(|_| battery.AcOnLine);
    }
    let percent = PowerManager::RemainingChargePercent().ok().map(f64::from);
    let state = BatteryPowerState::from_flags(battery.Charging, battery.AcOnLine);
    let mut reading = BatteryReading::new(percent, Some(state))?;
    reading.on_battery = !battery.AcOnLine;
    if battery.Rate != BATTERY_UNKNOWN_RATE {
        reading.net_watts = Some(f64::from(battery.Rate.cast_signed()) / 1000.0);
    }
    if reading.on_battery && battery.EstimatedTime != BATTERY_UNKNOWN_TIME {
        reading.remaining_seconds = Some(u64::from(battery.EstimatedTime));
    }
    Some(reading)
}

#[expect(unsafe_code, reason = "Win32 supplies the battery estimates")]
fn battery_state() -> Option<SYSTEM_BATTERY_STATE> {
    // SAFETY: this level fills a SYSTEM_BATTERY_STATE.
    unsafe { power_information(SystemBatteryState) }
}

#[expect(unsafe_code, reason = "Win32 supplies Modern Standby support")]
fn modern_standby_present() -> bool {
    // SAFETY: this level fills a SYSTEM_POWER_CAPABILITIES.
    let capabilities: Option<SYSTEM_POWER_CAPABILITIES> =
        unsafe { power_information(SystemPowerCapabilities) };
    capabilities.is_some_and(|capabilities| capabilities.AoAc)
}

/// # Safety
///
/// `level` must take no input and fill a `T`.
#[expect(unsafe_code, reason = "Win32 has one call for all power information")]
unsafe fn power_information<T: Default>(level: POWER_INFORMATION_LEVEL) -> Option<T> {
    let mut output = T::default();
    let size = u32::try_from(size_of::<T>()).ok()?;
    // SAFETY: the caller pairs the level with its type, and the buffer has the size of it.
    let status =
        unsafe { CallNtPowerInformation(level, None, 0, Some((&raw mut output).cast()), size) };
    status.is_ok().then_some(output)
}

/// The returned future holds the request, and never ends.
pub(super) async fn hold_idle_request(
    request: IdleRequest,
    reason: &'static str,
) -> Result<impl Future<Output = anyhow::Error>> {
    let kinds: &[_] = match request {
        IdleRequest::DisplayAndSystem => &[PowerRequestDisplayRequired, PowerRequestSystemRequired],
        IdleRequest::SystemOnly => &[PowerRequestSystemRequired],
    };
    let requests = IdlePowerRequests::acquire(kinds, reason)?;
    Ok(async move {
        let _requests = requests;
        std::future::pending().await
    })
}

struct IdlePowerRequests {
    // Drop the handle before the UTF-16 reason it borrows.
    handle: Owned<HANDLE>,
    active: Vec<POWER_REQUEST_TYPE>,
    _reason: Vec<u16>,
}

impl IdlePowerRequests {
    #[expect(unsafe_code, reason = "GPUI has no Windows display idle request")]
    fn acquire(kinds: &[POWER_REQUEST_TYPE], reason: &str) -> Result<Self> {
        let mut reason: Vec<u16> = reason.encode_utf16().chain([0]).collect();
        let context = REASON_CONTEXT {
            Version: POWER_REQUEST_CONTEXT_VERSION,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 {
                SimpleReasonString: PWSTR(reason.as_mut_ptr()),
            },
        };
        // SAFETY: this simple-string context has a UTF-16 reason that outlives the handle,
        // and `Owned` closes the handle once.
        let handle = unsafe {
            Owned::new(PowerCreateRequest(&context).context("could not create power request")?)
        };
        let mut requests = Self {
            handle,
            active: Vec::new(),
            _reason: reason,
        };
        for &kind in kinds {
            // SAFETY: the live handle is owned by `requests` and the request type is valid.
            unsafe { PowerSetRequest(*requests.handle, kind) }
                .context("could not set idle power request")?;
            requests.active.push(kind);
        }
        Ok(requests)
    }
}

impl Drop for IdlePowerRequests {
    #[expect(unsafe_code, reason = "Win32 requires clearing each active request")]
    fn drop(&mut self) {
        for &kind in &self.active {
            // SAFETY: every cleared request was set on this live handle.
            if let Err(error) = unsafe { PowerClearRequest(*self.handle, kind) } {
                log::warn!("could not clear idle power request: {error}");
            }
        }
    }
}

/// Counts each monitor of a clone group, which GPUI shows as one.
pub(crate) fn connected_display_count(_: &App) -> usize {
    active_display_target_count().unwrap_or(0)
}

/// On a Modern Standby computer on battery, Windows ends the request to stay awake a few
/// minutes after the sleep timeout. Camera wake would then stop.
pub(crate) fn display_sleep_power_limit() -> Option<String> {
    let plugged_in = battery_state().is_some_and(|battery| battery.AcOnLine);
    (!plugged_in && modern_standby_present()).then(|| {
        "Sleep needs AC power on this computer. On battery, Windows can go to standby.".into()
    })
}

/// Only a Modern Standby computer locks a set time after the display turns off.
pub(crate) fn stay_signed_in_supported() -> bool {
    modern_standby_present()
}

/// Turns all monitors off or on. The computer stays awake. With `stay_signed_in`, Windows
/// does not lock until the display is on again.
pub(crate) fn set_display_power(
    on: bool,
    stay_signed_in: bool,
    cx: &mut App,
) -> Task<Result<(), DisplayPowerError>> {
    let window = status_window(cx);
    cx.background_spawn(async move {
        let restore_lock = || SignInDelay::of_user()?.restore();
        if on {
            // Only input wakes a dark display, also while the session is locked.
            let woke = send_wake_input().and_then(|()| idle_display::ensure_display_turns_on());
            // Also after a failed wake, so a dark computer can lock.
            return restore_lock().and(woke).map_err(Failed);
        }
        let modern_standby = modern_standby_present();
        let sleep = || {
            if stay_signed_in && modern_standby {
                SignInDelay::of_user()?.suspend()?;
            } else {
                restore_lock()?;
            }
            // The monitor command would start Modern Standby, which pauses the app.
            if modern_standby {
                idle_display::turn_display_off_when_idle()
            } else {
                turn_monitors_off(window)
            }
        };
        sleep().map_err(|error| {
            if let Err(error) = restore_lock() {
                log::warn!("{error:#}");
            }
            Refused(error)
        })
    })
}

/// The handle of a window of this app, as a number that can move to another thread.
fn status_window(cx: &mut App) -> Option<isize> {
    cx.windows().into_iter().find_map(|window| {
        let handle = window.update(cx, |_, window, _| {
            // GPUI's own `Window::window_handle` returns its window ID.
            let handle = HasWindowHandle::window_handle(window).ok()?.as_raw();
            let RawWindowHandle::Win32(handle) = handle else {
                return None;
            };
            Some(handle.hwnd.get())
        });
        handle.ok().flatten()
    })
}

/// The documented way to turn the monitors off. SendMessage returns after the window handled
/// the command, so no sleep can arrive after a wake.
/// https://learn.microsoft.com/en-us/windows/win32/menurc/wm-syscommand
#[expect(unsafe_code, reason = "GPUI has no Windows monitor power command")]
fn turn_monitors_off(window: Option<isize>) -> Result<()> {
    const MONITOR_OFF: isize = 2;
    let window = window.ok_or_else(|| anyhow!("no status window can send the monitor command"))?;
    let command = Some(WPARAM(SC_MONITORPOWER as usize));
    let window = HWND(window as *mut _);
    // SAFETY: the message has no pointer arguments. A closed window makes the call return 0.
    unsafe { SendMessageW(window, WM_SYSCOMMAND, command, Some(LPARAM(MONITOR_OFF))) };
    Ok(())
}

/// Sends a mouse move of zero, which is input but does not move the pointer. Windows 8 and
/// later ignore the monitor-on command.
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
    // SAFETY: one initialized input record with its exact size.
    let sent = unsafe { SendInput(&[input], i32::try_from(size_of::<INPUT>())?) };
    ensure!(sent == 1, "could not send the wake input");
    Ok(())
}
