//! Turns the display off through the Windows idle timer.
//!
//! On a Modern Standby computer, the monitor-off command also starts standby.
//! Windows then pauses desktop apps, even with a system power request, so the
//! camera could never wake the display. After an idle timeout, the display
//! turns off and the power request keeps the apps running.

use std::{
    sync::atomic::{AtomicU32, Ordering},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, ensure};
use windows::{
    Win32::{
        Foundation::{HANDLE, HLOCAL},
        System::{
            Power::{
                DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, HPOWERNOTIFY, POWERBROADCAST_SETTING,
                PowerGetActiveScheme, PowerReadACValueIndex, PowerReadDCValueIndex,
                PowerSetActiveScheme, PowerSettingRegisterNotification,
                PowerSettingUnregisterNotification, PowerWriteACValueIndex, PowerWriteDCValueIndex,
            },
            SystemServices::{
                GUID_CONSOLE_DISPLAY_STATE, GUID_VIDEO_POWERDOWN_TIMEOUT, GUID_VIDEO_SUBGROUP,
            },
        },
        UI::WindowsAndMessaging::DEVICE_NOTIFY_CALLBACK,
    },
    core::{GUID, Owned},
};

/// Longest wait for the display to turn off. Input restarts the idle timer.
const DISPLAY_OFF_DEADLINE: Duration = Duration::from_secs(20);
/// Longest wait for the display to turn on after input.
const DISPLAY_ON_DEADLINE: Duration = Duration::from_secs(3);
/// Longest wait for the first state from Windows.
const FIRST_STATE_DEADLINE: Duration = Duration::from_secs(2);
const DISPLAY_STATE_POLL: Duration = Duration::from_millis(50);
const DISPLAY_OFF: u32 = 0;
const DISPLAY_STATE_UNKNOWN: u32 = u32::MAX;

/// Newest state from Windows: 0 off, 1 on, 2 dimmed.
static DISPLAY_STATE: AtomicU32 = AtomicU32::new(DISPLAY_STATE_UNKNOWN);

/// Turns the display off and waits until it is off. The caller holds a system
/// power request, so the computer stays awake.
pub(super) fn turn_display_off_when_idle() -> Result<()> {
    let watch = DisplayStateWatch::start()?;
    if watch.display_is_off() {
        return Ok(());
    }
    let scheme = PowerScheme::active()?;
    let shortened = scheme.apply_one_second_display_timeout();
    let off = shortened.is_ok() && watch.wait_for_display(true, DISPLAY_OFF_DEADLINE);
    // Use the saved timeouts again.
    let restored = scheme.apply();
    shortened?;
    restored?;
    ensure!(off, "the computer is in use");
    Ok(())
}

/// Checks that the display turns on after input.
pub(super) fn ensure_display_turns_on() -> Result<()> {
    ensure!(
        DisplayStateWatch::start()?.wait_for_display(false, DISPLAY_ON_DEADLINE),
        "the display stayed off"
    );
    Ok(())
}

/// Display timeout on the lock screen, which ignores the normal timeout.
/// https://learn.microsoft.com/en-us/windows-hardware/customize/power-settings/display-settings-console-lock-display-off-timeout
const GUID_LOCK_SCREEN_DISPLAY_TIMEOUT: GUID =
    GUID::from_u128(0x8ec4b3a5_6868_48c2_be75_4f3044be88a7);
/// Settings group of both timeouts. A static has the address that Win32 needs.
static DISPLAY_SETTINGS: GUID = GUID_VIDEO_SUBGROUP;
const DISPLAY_TIMEOUTS: [GUID; 2] = [
    GUID_VIDEO_POWERDOWN_TIMEOUT,
    GUID_LOCK_SCREEN_DISPLAY_TIMEOUT,
];

/// Saved seconds of one timeout.
#[derive(Clone, Copy)]
struct DisplayTimeout {
    plugged_in: u32,
    on_battery: u32,
}

/// The active power plan of the user.
struct PowerScheme(Owned<HLOCAL>);

#[expect(unsafe_code, reason = "Win32 has the only power plan API")]
impl PowerScheme {
    fn active() -> Result<Self> {
        let mut scheme = std::ptr::null_mut::<GUID>();
        // SAFETY: Windows stores one LocalAlloc GUID pointer, which `Owned` frees.
        let scheme = unsafe {
            PowerGetActiveScheme(None, &mut scheme)
                .ok()
                .context("could not read the active power plan")?;
            Owned::new(HLOCAL(scheme.cast()))
        };
        Ok(Self(scheme))
    }

    fn id(&self) -> *const GUID {
        self.0.0.cast()
    }

    fn apply(&self) -> Result<()> {
        // SAFETY: the plan ID stays valid while `self` lives.
        unsafe { PowerSetActiveScheme(None, Some(self.id())) }
            .ok()
            .context("could not apply the power plan")
    }

    /// Windows copies the plan when it is applied. The saved timeouts return
    /// right after that, so a crash never leaves the short timeouts saved.
    fn apply_one_second_display_timeout(&self) -> Result<()> {
        let [desktop, lock_screen] = &DISPLAY_TIMEOUTS;
        let saved = [
            (desktop, self.read_timeout(desktop)?),
            (lock_screen, self.read_timeout(lock_screen)?),
        ];
        let one_second = DisplayTimeout {
            plugged_in: 1,
            on_battery: 1,
        };
        let applied = saved
            .iter()
            .try_for_each(|(setting, _)| self.write_timeout(setting, one_second))
            .and_then(|()| self.apply());
        // Try to restore both, also after a failure.
        let restored = saved.map(|(setting, timeout)| self.write_timeout(setting, timeout));
        for result in restored {
            result?;
        }
        applied
    }

    fn read_timeout(&self, setting: &GUID) -> Result<DisplayTimeout> {
        let group = Some(&raw const DISPLAY_SETTINGS);
        let setting = Some(std::ptr::from_ref(setting));
        let (mut plugged_in, mut on_battery) = (0, 0);
        // SAFETY: all IDs and both outputs are valid for each call.
        unsafe {
            PowerReadACValueIndex(None, Some(self.id()), group, setting, &mut plugged_in)
                .ok()
                .context("could not read the display timeout")?;
            ensure!(
                PowerReadDCValueIndex(None, Some(self.id()), group, setting, &mut on_battery) == 0,
                "could not read the display timeout on battery"
            );
        }
        Ok(DisplayTimeout {
            plugged_in,
            on_battery,
        })
    }

    fn write_timeout(&self, setting: &GUID, timeout: DisplayTimeout) -> Result<()> {
        let group = Some(&raw const DISPLAY_SETTINGS);
        let setting = Some(std::ptr::from_ref(setting));
        // SAFETY: all IDs are valid for each call.
        unsafe {
            PowerWriteACValueIndex(None, self.id(), group, setting, timeout.plugged_in)
                .ok()
                .context("could not change the display timeout")?;
            ensure!(
                PowerWriteDCValueIndex(None, self.id(), group, setting, timeout.on_battery) == 0,
                "could not change the display timeout on battery"
            );
        }
        Ok(())
    }
}

/// Keeps [`DISPLAY_STATE`] current.
struct DisplayStateWatch(HPOWERNOTIFY);

#[expect(unsafe_code, reason = "GPUI does not report the display state")]
impl DisplayStateWatch {
    /// Waits for the current state, which Windows reports from another thread.
    fn start() -> Result<Self> {
        unsafe extern "system" fn store_state(
            _: *const core::ffi::c_void,
            _: u32,
            setting: *const core::ffi::c_void,
        ) -> u32 {
            // SAFETY: Windows passes a POWERBROADCAST_SETTING with a u32 for this setting.
            let state = unsafe {
                let data = &raw const (*setting.cast::<POWERBROADCAST_SETTING>()).Data;
                data.cast::<u32>().read_unaligned()
            };
            DISPLAY_STATE.store(state, Ordering::Release);
            0
        }
        let mut callback = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(store_state),
            Context: std::ptr::null_mut(),
        };
        // The state from an earlier watch can be wrong now.
        DISPLAY_STATE.store(DISPLAY_STATE_UNKNOWN, Ordering::Release);
        let mut handle = std::ptr::null_mut();
        // SAFETY: Windows copies the parameters. The callback is a static function.
        unsafe {
            PowerSettingRegisterNotification(
                &GUID_CONSOLE_DISPLAY_STATE,
                DEVICE_NOTIFY_CALLBACK,
                HANDLE((&raw mut callback).cast()),
                &mut handle,
            )
        }
        .ok()
        .context("could not watch the display state")?;
        let watch = Self(HPOWERNOTIFY(handle as isize));
        ensure!(
            wait_for_display_state(FIRST_STATE_DEADLINE, |state| state != DISPLAY_STATE_UNKNOWN),
            "Windows did not report the display state"
        );
        Ok(watch)
    }

    fn display_is_off(&self) -> bool {
        DISPLAY_STATE.load(Ordering::Acquire) == DISPLAY_OFF
    }

    /// Waits until the display is off, or until it is not off.
    fn wait_for_display(&self, off: bool, deadline: Duration) -> bool {
        wait_for_display_state(deadline, |state| (state == DISPLAY_OFF) == off)
    }
}

#[expect(unsafe_code, reason = "Win32 needs each registration removed")]
impl Drop for DisplayStateWatch {
    fn drop(&mut self) {
        // SAFETY: this registration is removed once.
        if let Err(error) = unsafe { PowerSettingUnregisterNotification(self.0) }.ok() {
            log::warn!("could not stop watching the display state: {error}");
        }
    }
}

/// Polls [`DISPLAY_STATE`]. Returns whether the state arrived in time.
fn wait_for_display_state(deadline: Duration, wanted: impl Fn(u32) -> bool) -> bool {
    let started = Instant::now();
    loop {
        if wanted(DISPLAY_STATE.load(Ordering::Acquire)) {
            return true;
        }
        if started.elapsed() >= deadline {
            return false;
        }
        std::thread::sleep(DISPLAY_STATE_POLL);
    }
}
