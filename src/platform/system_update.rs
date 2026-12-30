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
#[cfg_attr(
    all(target_os = "macos", not(debug_assertions)),
    allow(dead_code, reason = "macOS reports no waiting restart")
)]
pub(crate) enum SystemUpdateNotice {
    /// The system needs a restart to finish an update.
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

/// Why the system did not accept the restart for an update.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(
    not(all(target_os = "linux", debug_assertions)),
    allow(dead_code, reason = "each system reports only some of the reasons")
)]
pub(crate) enum SystemRestartError {
    OtherUserSignedIn,
    NotPermitted,
    /// An app holds a lock against the restart.
    BlockedByApp,
    AlreadyRestarting,
    /// Any other reason, such as `error 21`.
    Other(String),
}

impl SystemRestartError {
    /// Maps a Win32 error code from the restart request.
    #[cfg(any(target_os = "windows", debug_assertions, test))]
    fn from_win32_code(code: u32) -> Self {
        const ERROR_ACCESS_DENIED: u32 = 5;
        const ERROR_SHUTDOWN_IN_PROGRESS: u32 = 1115;
        const ERROR_SHUTDOWN_IS_SCHEDULED: u32 = 1190;
        const ERROR_SHUTDOWN_USERS_LOGGED_ON: u32 = 1191;
        const ERROR_NOT_ALL_ASSIGNED: u32 = 1300;
        const ERROR_PRIVILEGE_NOT_HELD: u32 = 1314;
        match code {
            ERROR_SHUTDOWN_USERS_LOGGED_ON => Self::OtherUserSignedIn,
            ERROR_ACCESS_DENIED | ERROR_NOT_ALL_ASSIGNED | ERROR_PRIVILEGE_NOT_HELD => {
                Self::NotPermitted
            }
            ERROR_SHUTDOWN_IN_PROGRESS | ERROR_SHUTDOWN_IS_SCHEDULED => Self::AlreadyRestarting,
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

/// Whether the dashboard checks for system updates and shows their button.
/// This is the one place to turn the feature off, on every system.
pub(crate) fn system_update_checks_enabled() -> bool {
    true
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
        unreachable!("system restart in a unit test");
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
    use super::*;

    #[test]
    fn restart_errors_have_their_own_text() {
        for (code, error, text) in [
            (1191, SystemRestartError::OtherUserSignedIn, "Another user"),
            (5, SystemRestartError::NotPermitted, "does not let"),
            (1300, SystemRestartError::NotPermitted, "does not let"),
            (1314, SystemRestartError::NotPermitted, "does not let"),
            (1115, SystemRestartError::AlreadyRestarting, "already"),
            (1190, SystemRestartError::AlreadyRestarting, "already"),
            (
                21,
                SystemRestartError::Other("error 21".into()),
                "(error 21)",
            ),
        ] {
            assert_eq!(SystemRestartError::from_win32_code(code), error);
            assert!(error.restart_error_text().contains(text), "{code}");
        }
        let blocked = SystemRestartError::BlockedByApp.restart_error_text();
        assert!(blocked.contains("blocks the restart"));
    }
}
