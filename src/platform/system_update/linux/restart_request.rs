//! Restart request to the desktop session, or to systemd-logind without one.
//!
//! No unit test may call a method in this file that sends a request.

use std::time::Duration;

use ashpd::zbus::{self, Connection, connection::Builder, fdo::DBusProxy};

use super::{
    super::SystemRestartError,
    packagekit::{
        cancel_prepared_update, kernel_update_prepared, open_packagekit, trigger_prepared_update,
    },
};
use crate::platform::power::dbus_proxy;

const DBUS_CALL_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, PartialEq, Eq)]
struct SessionRestart {
    /// The name of the D-Bus service and of its interface.
    service: &'static str,
    path: &'static str,
    method: &'static str,
}

/// Plasma closes all apps, so they can ask about unsaved work.
const PLASMA_RESTART: SessionRestart = SessionRestart {
    service: "org.kde.Shutdown",
    path: "/Shutdown",
    method: "logoutAndReboot",
};
/// GNOME opens its restart dialog, which lists apps with unsaved work.
const GNOME_RESTART: SessionRestart = SessionRestart {
    service: "org.gnome.SessionManager",
    path: "/org/gnome/SessionManager",
    method: "Reboot",
};

pub(in super::super) async fn request_system_restart(
    installs: bool,
) -> Result<(), SystemRestartError> {
    let other = |error: anyhow::Error| SystemRestartError::Other(format!("{error:#}"));
    // Without a kernel from PackageKit, another tool installs the update, such as ostree.
    let packagekit = if installs && kernel_update_prepared().await.map_err(other)? {
        open_packagekit().await.map_err(other)?
    } else {
        None
    };
    if let Some(bus) = &packagekit {
        trigger_prepared_update(bus).await?;
    }
    let restart = restart_desktop_or_computer().await;
    if restart.is_err()
        && let Some(bus) = &packagekit
        && let Err(error) = cancel_prepared_update(bus).await
    {
        log::warn!("could not cancel the prepared update: {error}");
    }
    restart
}

async fn open_bus(builder: zbus::Result<Builder<'_>>) -> zbus::Result<Connection> {
    builder?.method_timeout(DBUS_CALL_TIMEOUT).build().await
}

async fn restart_desktop_or_computer() -> Result<(), SystemRestartError> {
    if let Ok(session) = open_bus(Builder::session()).await
        && restart_desktop_session(&session).await?
    {
        return Ok(());
    }
    restart_with_logind().await
}

/// Returns `false` if the session has no known way to restart.
async fn restart_desktop_session(session: &Connection) -> zbus::Result<bool> {
    let bus = DBusProxy::new(session).await?;
    let mut names = bus.list_names().await?;
    names.extend(bus.list_activatable_names().await?);
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let has_service = |service: &str| names.iter().any(|name| name.as_str() == service);
    let Some(restart) = choose_session_restart(&desktop, has_service) else {
        return Ok(false);
    };
    let service = dbus_proxy(session, restart.service, restart.path, restart.service).await?;
    match service.call::<_, _, ()>(restart.method, &()).await {
        Err(error) if error_name(&error) == Some("org.freedesktop.DBus.Error.UnknownMethod") => {
            Ok(false)
        }
        // The session can wait for the user before it replies.
        Err(zbus::Error::InputOutput(error)) if error.kind() == std::io::ErrorKind::TimedOut => {
            Ok(true)
        }
        result => result.map(|()| true),
    }
}

/// The Plasma service can be installed in other desktops, so it also needs the name of the
/// desktop.
fn choose_session_restart(
    current_desktop: &str,
    has_service: impl Fn(&str) -> bool,
) -> Option<SessionRestart> {
    let plasma = current_desktop.split(':').any(|desktop| desktop == "KDE");
    [PLASMA_RESTART, GNOME_RESTART]
        .into_iter()
        .filter(|restart| plasma || *restart != PLASMA_RESTART)
        .find(|restart| has_service(restart.service))
}

async fn restart_with_logind() -> Result<(), SystemRestartError> {
    const LOGIND: &str = "org.freedesktop.login1";
    let system = open_bus(Builder::system()).await?;
    let interface = "org.freedesktop.login1.Manager";
    let manager = dbus_proxy(&system, LOGIND, "/org/freedesktop/login1", interface).await?;
    let permission: String = manager.call("CanReboot", &()).await?;
    // Before version 257, systemd ignores the locks of the same user.
    let locks: String = manager.get_property("BlockInhibited").await?;
    if let Some(refusal) = logind_refusal(&permission, &locks) {
        return Err(refusal);
    }
    // `false` never asks for a password.
    Ok(manager.call("Reboot", &(false,)).await?)
}

/// Why the app must not call `Reboot`, from the `CanReboot` answer and the
/// `BlockInhibited` locks of systemd-logind.
fn logind_refusal(permission: &str, locks: &str) -> Option<SystemRestartError> {
    if permission.contains("inhibit") || locks.split(':').any(|lock| lock == "shutdown") {
        return Some(SystemRestartError::BlockedByApp);
    }
    (permission != "yes").then_some(SystemRestartError::NotPermitted)
}

fn error_name(error: &zbus::Error) -> Option<&str> {
    if let zbus::Error::MethodError(name, ..) = error {
        Some(name.as_str())
    } else {
        None
    }
}

impl From<zbus::Error> for SystemRestartError {
    fn from(error: zbus::Error) -> Self {
        match error_name(&error) {
            Some(
                "org.freedesktop.DBus.Error.AccessDenied"
                | "org.freedesktop.DBus.Error.InteractiveAuthorizationRequired",
            ) => Self::NotPermitted,
            Some("org.freedesktop.login1.OperationInProgress") => Self::AlreadyRestarting,
            Some("org.freedesktop.login1.BlockedByInhibitorLock") => Self::BlockedByApp,
            Some(name) => Self::Other(name.to_owned()),
            None => Self::Other(error.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_asks_the_running_desktop_first() {
        let choose = |desktop, services: &[&str]| {
            choose_session_restart(desktop, |service| services.contains(&service))
        };
        let both = [PLASMA_RESTART.service, GNOME_RESTART.service];
        assert_eq!(choose("KDE", &both), Some(PLASMA_RESTART));
        assert_eq!(choose("ubuntu:GNOME", &both), Some(GNOME_RESTART));
        assert_eq!(choose("sway", &both[..1]), None);
        assert_eq!(choose("KDE", &[]), None);
    }

    #[test]
    fn logind_locks_and_missing_permission_refuse_the_restart() {
        use SystemRestartError::{BlockedByApp, NotPermitted};

        for (permission, locks, expected) in [
            ("yes", "sleep:handle-power-key", None),
            ("yes", "sleep:shutdown", Some(BlockedByApp)),
            ("inhibited", "", Some(BlockedByApp)),
            ("challenge-inhibitor-blocked", "", Some(BlockedByApp)),
            ("no", "", Some(NotPermitted)),
            ("challenge", "", Some(NotPermitted)),
        ] {
            assert_eq!(logind_refusal(permission, locks), expected, "{permission}");
        }
    }
}
