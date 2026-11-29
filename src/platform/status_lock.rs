//! Lock when I return: ask the operating system to lock the session when
//! the away screen ends.
//!
//! The away screen is not a lock. The desktop stays unlocked behind it, so
//! the app requests the system lock screen before it removes the away screen.
//! Linux asks systemd-logind, which tells the desktop's locker. Windows calls
//! `LockWorkStation`. macOS calls the private `SACLockScreenImmediate`, as
//! Hammerspoon does, because macOS has no public lock function.

use std::time::Duration;

use gpui::BackgroundExecutor;

/// Time to wait for the lock screen before the away screen closes.
const LOCK_CONFIRM_TIMEOUT: Duration = Duration::from_secs(5);

/// Requests the system lock screen and waits until it shows, or up to five seconds.
///
/// Run it on the background executor.
pub(crate) async fn lock_status_session(executor: BackgroundExecutor) -> anyhow::Result<()> {
    platform::lock_session(LOCK_CONFIRM_TIMEOUT, &executor).await
}

#[cfg(target_os = "linux")]
mod platform {
    use std::time::{Duration, Instant};

    use anyhow::{Context as _, Result};
    use ashpd::zbus::{
        Connection, Proxy,
        proxy::{Builder, CacheProperties},
    };
    use gpui::BackgroundExecutor;

    const LOGIN1: &str = "org.freedesktop.login1";
    /// logind resolves `auto` to the caller's graphical session.
    const LOGIN1_SESSION_PATH: &str = "/org/freedesktop/login1/session/auto";
    const LOGIN1_SESSION: &str = "org.freedesktop.login1.Session";
    const LOCK_POLL_INTERVAL: Duration = Duration::from_millis(100);

    pub(super) async fn lock_session(
        timeout: Duration,
        executor: &BackgroundExecutor,
    ) -> Result<()> {
        let connection = Connection::system()
            .await
            .context("could not connect to the system bus")?;
        let session = Builder::<Proxy<'_>>::new(&connection)
            .destination(LOGIN1)?
            .path(LOGIN1_SESSION_PATH)?
            .interface(LOGIN1_SESSION)?
            .cache_properties(CacheProperties::No)
            .build()
            .await
            .context("could not find the login session")?;
        session
            .call_method("Lock", &())
            .await
            .context("logind refused to lock the session")?;
        // Lockers set LockedHint when the lock screen shows. Some lockers
        // never set it, so stop waiting after the timeout.
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            match session.get_property::<bool>("LockedHint").await {
                Ok(true) => return Ok(()),
                Ok(false) => {}
                Err(error) => {
                    log::debug!("could not read the session lock state: {error}");
                    return Ok(());
                }
            }
            executor.timer(LOCK_POLL_INTERVAL).await;
        }
        log::info!("the locker did not report a locked session in time");
        Ok(())
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use std::time::Duration;

    use anyhow::{Context as _, Result};
    use gpui::BackgroundExecutor;
    use windows::Win32::System::Shutdown::LockWorkStation;

    /// The lock switches to the secure desktop within a moment. Wait this long
    /// so the away screen does not show the unlocked desktop while it closes.
    const LOCK_SETTLE_TIME: Duration = Duration::from_secs(1);

    #[expect(unsafe_code, reason = "GPUI has no session lock request")]
    pub(super) async fn lock_session(
        _timeout: Duration,
        executor: &BackgroundExecutor,
    ) -> Result<()> {
        // Temporary unsafe for the lock request. Lively calls the same function.
        // https://github.com/rocksdanister/lively/blob/25a0a5f4ed1988ff42117d3a17feb321062237fe/src/Lively/Lively/Services/ScreensaverService.cs#L128
        // SAFETY: LockWorkStation takes no arguments and only starts the lock.
        unsafe { LockWorkStation() }.context("Windows refused to lock the session")?;
        executor.timer(LOCK_SETTLE_TIME).await;
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::{ffi::CStr, time::Duration};

    use anyhow::{Result, bail};
    use gpui::BackgroundExecutor;

    const LOGIN_FRAMEWORK: &CStr =
        c"/System/Library/PrivateFrameworks/login.framework/Versions/Current/login";
    const LOCK_FUNCTION: &CStr = c"SACLockScreenImmediate";
    /// Wait this long so the away screen does not show the desktop while it closes.
    const LOCK_SETTLE_TIME: Duration = Duration::from_secs(1);

    #[expect(unsafe_code, reason = "macOS has no public session lock function")]
    pub(super) async fn lock_session(
        _timeout: Duration,
        executor: &BackgroundExecutor,
    ) -> Result<()> {
        // Temporary unsafe for the private lock call. Hammerspoon uses the same function.
        // https://github.com/Hammerspoon/hammerspoon/blob/f3928953b584a91ed74d0402ddd6dfb2f9b97629/extensions/caffeinate/libcaffeinate.m#L253
        // SAFETY: both strings are NUL-terminated. The framework stays loaded
        // for the life of the process, and the symbol is a function with no
        // arguments, which Hammerspoon calls the same way.
        unsafe {
            let framework = libc::dlopen(LOGIN_FRAMEWORK.as_ptr(), libc::RTLD_LAZY);
            if framework.is_null() {
                bail!("could not load the macOS login framework");
            }
            let symbol = libc::dlsym(framework, LOCK_FUNCTION.as_ptr());
            if symbol.is_null() {
                bail!("this macOS version has no lock function");
            }
            let lock: extern "C" fn() = std::mem::transmute(symbol);
            lock();
        }
        executor.timer(LOCK_SETTLE_TIME).await;
        Ok(())
    }
}
