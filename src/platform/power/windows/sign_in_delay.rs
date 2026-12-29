//! Keeps Windows signed in while the camera has the display off.
//!
//! On a Modern Standby computer, Windows locks a set time after the display
//! turns off. The input that wakes the display does not cancel that lock, so a
//! person who returns would find the sign-in page. No app can unlock Windows.
//!
//! The delay is one setting of the user. The app saves the user's value before
//! it changes the setting. After a crash, the next start wakes the display, which
//! restores the value.

use anyhow::{Context as _, Result};
use windows_registry::{CURRENT_USER, Key};

const DESKTOP_KEY: &str = r"Control Panel\Desktop";
const APP_KEY: &str = r"Software\server-status-display";
/// Seconds from display off to the lock. Windows Settings shows it as "If
/// you've been away, when should Windows require you to sign in again?".
const DELAY_VALUE: &str = "DelayLockInterval";
const DELAY_NEVER: u32 = u32::MAX;
/// The user's delay while the app has changed it.
const SAVED_DELAY_VALUE: &str = "SavedDelayLockInterval";
/// Saved when the user has no delay set. Larger than every delay.
const SAVED_DELAY_UNSET: u64 = u64::MAX;
const FILE_NOT_FOUND: i32 = 0x8007_0002_u32.cast_signed();

/// Stops the lock after display off until [`restore_sign_in_delay`].
pub(super) fn suspend_sign_in_delay() -> Result<()> {
    SignInDelay::open(DESKTOP_KEY, APP_KEY)?.suspend()
}

/// Puts back the user's delay, if the app changed it.
pub(super) fn restore_sign_in_delay() -> Result<()> {
    SignInDelay::open(DESKTOP_KEY, APP_KEY)?.restore()
}

/// Whether an earlier run ended before it put back the user's delay.
pub(crate) fn sign_in_delay_suspended() -> bool {
    SignInDelay::open(DESKTOP_KEY, APP_KEY)
        .and_then(|setting| setting.saved_delay())
        .unwrap_or_else(|error| {
            log::warn!("{error:#}");
            None
        })
        .is_some()
}

struct SignInDelay {
    desktop: Key,
    app: Key,
}

impl SignInDelay {
    fn open(desktop: &str, app: &str) -> Result<Self> {
        let open = |path| {
            CURRENT_USER
                .create(path)
                .context("could not open the Windows sign-in setting")
        };
        Ok(Self {
            desktop: open(desktop)?,
            app: open(app)?,
        })
    }

    fn delay(&self) -> Result<Option<u32>> {
        existing_value(self.desktop.get_u32(DELAY_VALUE))
    }

    fn saved_delay(&self) -> Result<Option<u64>> {
        existing_value(self.app.get_u64(SAVED_DELAY_VALUE))
    }

    fn suspend(&self) -> Result<()> {
        let delay = self.delay()?;
        if delay == Some(DELAY_NEVER) {
            return Ok(());
        }
        // Save first, so a crash between the writes loses nothing.
        self.app
            .set_u64(
                SAVED_DELAY_VALUE,
                delay.map_or(SAVED_DELAY_UNSET, u64::from),
            )
            .context("could not save the Windows sign-in setting")?;
        self.desktop
            .set_u32(DELAY_VALUE, DELAY_NEVER)
            .context("could not change the Windows sign-in setting")
    }

    fn restore(&self) -> Result<()> {
        let Some(saved) = self.saved_delay()? else {
            return Ok(());
        };
        // Keep a delay that the user chose in the meantime.
        if self.delay()? == Some(DELAY_NEVER) {
            match u32::try_from(saved) {
                Ok(delay) => self.desktop.set_u32(DELAY_VALUE, delay),
                Err(_) => self.desktop.remove_value(DELAY_VALUE),
            }
            .context("could not restore the Windows sign-in setting")?;
        }
        self.app
            .remove_value(SAVED_DELAY_VALUE)
            .context("could not remove the saved Windows sign-in setting")
    }
}

/// Separates a missing value from a failed read.
fn existing_value<T>(value: windows_registry::Result<T>) -> Result<Option<T>> {
    match value {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code().0 == FILE_NOT_FOUND => Ok(None),
        Err(error) => Err(error).context("could not read the Windows sign-in setting"),
    }
}

#[cfg(test)]
mod tests {
    use super::{CURRENT_USER, DELAY_NEVER, DELAY_VALUE, SignInDelay};

    /// Runs on test keys, never on the user's own setting.
    fn with_test_keys(name: &str, test: impl Fn(&SignInDelay)) {
        let root = format!(
            r"Software\server-status-display-test-{}-{name}",
            std::process::id()
        );
        let open =
            || SignInDelay::open(&format!(r"{root}\desktop"), &format!(r"{root}\app")).unwrap();
        test(&open());
        CURRENT_USER.remove_tree(&root).unwrap();
    }

    #[test]
    fn restore_returns_the_delay_of_the_user() {
        with_test_keys("round-trip", |setting| {
            for delay in [Some(900), Some(0), None, Some(DELAY_NEVER)] {
                match delay {
                    Some(seconds) => setting.desktop.set_u32(DELAY_VALUE, seconds).unwrap(),
                    None => setting.desktop.remove_value(DELAY_VALUE).unwrap(),
                }
                // The sleep repeats while no one is in view.
                setting.suspend().unwrap();
                setting.suspend().unwrap();
                assert_eq!(setting.delay().unwrap(), Some(DELAY_NEVER));
                setting.restore().unwrap();
                assert_eq!(setting.delay().unwrap(), delay);
                setting.restore().unwrap();
                assert_eq!(setting.delay().unwrap(), delay);
            }
        });
    }

    #[test]
    fn restore_keeps_a_delay_that_the_user_chose_meanwhile() {
        with_test_keys("user-change", |setting| {
            setting.desktop.set_u32(DELAY_VALUE, 900).unwrap();
            setting.suspend().unwrap();
            setting.desktop.set_u32(DELAY_VALUE, 60).unwrap();
            setting.restore().unwrap();
            assert_eq!(setting.delay().unwrap(), Some(60));
        });
    }
}
