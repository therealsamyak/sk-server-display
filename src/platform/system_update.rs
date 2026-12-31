//! Updates of the operating system itself, and the restart that finishes one.
//! Updates of other packages and products do not count.
//!
//! The app does not download or install system updates. Each system has one
//! module that reads the state, requests the restart, and opens the system's
//! own update screen.

#[cfg(debug_assertions)]
mod fixture;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(target_os = "macos", test))]
#[cfg_attr(
    not(target_os = "macos"),
    expect(dead_code, reason = "other systems only test it")
)]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(target_os = "windows")]
use windows as platform;

use gpui::App;

/// A system update that waits for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SystemUpdateNotice {
    /// The system needs a restart to finish an update.
    #[cfg_attr(
        all(target_os = "macos", not(debug_assertions)),
        expect(dead_code, reason = "macOS reports no waiting restart")
    )]
    RestartWaiting {
        /// The restart installs the update. Otherwise it is already installed.
        installs: bool,
    },
    Available {
        /// Names, with versions if known, of updates that are not installed. Never empty.
        titles: Vec<String>,
        /// Whether the app can open an update screen of the system.
        has_update_screen: bool,
    },
}

impl SystemUpdateNotice {
    fn available(titles: Vec<String>, has_update_screen: bool) -> Option<Self> {
        (!titles.is_empty()).then_some(Self::Available {
            titles,
            has_update_screen,
        })
    }
}

/// Why the system did not accept the restart for an update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SystemRestartError {
    OtherUserSignedIn,
    NotPermitted,
    /// An app holds a lock against the restart.
    #[cfg_attr(
        not(target_os = "linux"),
        expect(dead_code, reason = "only Linux names the lock of an app")
    )]
    BlockedByApp,
    AlreadyRestarting,
    /// Any other reason, such as `error 21`.
    Other(String),
}

impl SystemRestartError {
    /// Maps an error code from `winerror.h`.
    #[cfg_attr(
        not(any(target_os = "windows", debug_assertions)),
        expect(dead_code, reason = "only Windows and the QA fixture give these codes")
    )]
    fn from_win32_code(code: u32) -> Self {
        match code {
            // ERROR_ACCESS_DENIED, ERROR_NOT_ALL_ASSIGNED and ERROR_PRIVILEGE_NOT_HELD.
            5 | 1300 | 1314 => Self::NotPermitted,
            // ERROR_SHUTDOWN_IN_PROGRESS and ERROR_SHUTDOWN_IS_SCHEDULED.
            1115 | 1190 => Self::AlreadyRestarting,
            // ERROR_SHUTDOWN_USERS_LOGGED_ON.
            1191 => Self::OtherUserSignedIn,
            code => Self::Other(format!("error {code}")),
        }
    }

    /// Short text for the dialog.
    pub(crate) fn restart_error_text(&self) -> String {
        match self {
            Self::OtherUserSignedIn => {
                "Another user is signed in. Ask them to sign out, then try again.".into()
            }
            Self::NotPermitted => {
                "The system does not let this app restart the computer. Restart it yourself.".into()
            }
            Self::BlockedByApp => {
                "Another app blocks the restart. Finish its work or close it, then try again."
                    .into()
            }
            Self::AlreadyRestarting => "A restart is already in progress or scheduled.".into(),
            Self::Other(reason) => format!("The system did not accept the restart ({reason})."),
        }
    }
}

/// Reads whether a restart waits. This is cheap, but can wait for a service, so
/// run it on the background executor.
pub(crate) async fn check_waiting_restart() -> anyhow::Result<Option<SystemUpdateNotice>> {
    #[cfg(debug_assertions)]
    if let Some(folder) = fixture::system_update_fixture() {
        let notice = fixture::read_system_update_fixture(&folder)?;
        return Ok(notice.filter(|n| matches!(n, SystemUpdateNotice::RestartWaiting { .. })));
    }
    platform::read_waiting_restart().await
}

/// Finds an update of the system that is not installed yet. It can take up to
/// some minutes, so run it on the background executor.
pub(crate) async fn check_available_update() -> anyhow::Result<Option<SystemUpdateNotice>> {
    #[cfg(debug_assertions)]
    if let Some(folder) = fixture::system_update_fixture() {
        let notice = fixture::read_system_update_fixture(&folder)?;
        return Ok(notice.filter(|n| matches!(n, SystemUpdateNotice::Available { .. })));
    }
    platform::find_available_update().await
}

/// Asks the system to restart this computer. With `installs`, the restart
/// also installs the waiting update.
///
/// Success means only that the system accepted the request. Other apps can
/// still ask about unsaved work, and the user can then cancel the restart.
pub(crate) async fn restart_for_system_update(installs: bool) -> Result<(), SystemRestartError> {
    #[cfg(debug_assertions)]
    if let Some(folder) = fixture::system_update_fixture() {
        return fixture::record_system_restart(&folder, installs);
    }
    // A unit test must never restart the computer.
    if cfg!(test) {
        return Err(SystemRestartError::NotPermitted);
    }
    platform::request_system_restart(installs).await
}

/// Opens the update screen of the system.
pub(crate) fn open_system_update_screen(cx: &App) {
    #[cfg(debug_assertions)]
    if let Some(folder) = fixture::system_update_fixture() {
        fixture::record_fixture_request(&folder, "open system updates");
        return;
    }
    platform::open_update_screen(cx);
}

#[cfg(test)]
mod tests {
    use super::SystemRestartError;

    #[test]
    fn restart_errors_have_their_own_text() {
        for (code, text) in [
            (1191, "Another user"),
            (5, "does not let"),
            (1300, "does not let"),
            (1314, "does not let"),
            (1115, "already"),
            (1190, "already"),
            (21, "(error 21)"),
        ] {
            let error = SystemRestartError::from_win32_code(code);
            assert!(error.restart_error_text().contains(text), "{code}");
        }
    }
}
