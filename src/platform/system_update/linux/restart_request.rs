//! Restart request to the desktop session, or to systemd-logind without one.
//!
//! No unit test may call a method in this file that sends a request.

use std::{path::Path, time::Duration};

use ashpd::zbus::{self, Connection, fdo::DBusProxy};

use super::{
    super::SystemRestartError,
    ROOT, dbus_proxy,
    packagekit::{
        cancel_prepared_update, kernel_update_prepared, open_packagekit, trigger_prepared_update,
    },
};

const DBUS_CALL_TIMEOUT: Duration = Duration::from_secs(10);

/// D-Bus service, object path, interface and restart method.
#[derive(Debug, PartialEq, Eq)]
struct SessionRestart(&'static str, &'static str, &'static str, &'static str);

/// Plasma closes all apps, so they can ask about unsaved work.
const PLASMA_RESTART: SessionRestart = SessionRestart(
    "org.kde.Shutdown",
    "/Shutdown",
    "org.kde.Shutdown",
    "logoutAndReboot",
);
/// GNOME opens its restart dialog, which lists apps with unsaved work.
const GNOME_RESTART: SessionRestart = SessionRestart(
    "org.gnome.SessionManager",
    "/org/gnome/SessionManager",
    "org.gnome.SessionManager",
    "Reboot",
);

pub(in super::super) async fn request_system_restart(
    installs: bool,
) -> Result<(), SystemRestartError> {
    let triggered = if installs {
        trigger_kernel_update().await?
    } else {
        None
    };
    let restart = restart_desktop_or_computer().await;
    if restart.is_err()
        && let Some(system) = triggered
        && let Err(error) = cancel_prepared_update(&system).await
    {
        log::warn!("could not cancel the prepared update: {error}");
    }
    restart
}

/// Tells PackageKit to install its prepared kernel during the next restart.
/// Returns the bus to take that back. `None` if the update comes from another
/// tool, such as ostree, or if another app had already asked for the install.
async fn trigger_kernel_update() -> Result<Option<Connection>, SystemRestartError> {
    let failed = |error: anyhow::Error| SystemRestartError::Other(format!("{error:#}"));
    if !kernel_update_prepared(Path::new(ROOT))
        .await
        .map_err(failed)?
    {
        return Ok(None);
    }
    let Some(system) = open_packagekit().await.map_err(failed)? else {
        return Ok(None);
    };
    let already_triggered = trigger_prepared_update(&system)
        .await
        .map_err(restart_error)?;
    Ok((!already_triggered).then_some(system))
}

async fn restart_desktop_or_computer() -> Result<(), SystemRestartError> {
    match restart_desktop_session().await {
        Ok(true) => Ok(()),
        Ok(false) => restart_with_logind().await,
        Err(error) => Err(restart_error(error)),
    }
}

/// Returns `false` if the session has no known way to restart.
async fn restart_desktop_session() -> zbus::Result<bool> {
    let Ok(builder) = zbus::connection::Builder::session() else {
        return Ok(false);
    };
    let Ok(session) = builder.method_timeout(DBUS_CALL_TIMEOUT).build().await else {
        return Ok(false);
    };
    let bus = DBusProxy::new(&session).await?;
    let mut names = bus.list_names().await?;
    names.extend(bus.list_activatable_names().await?);
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let Some(SessionRestart(service, path, interface, method)) =
        choose_session_restart(&desktop, |service| {
            names.iter().any(|name| name.as_str() == service)
        })
    else {
        return Ok(false);
    };
    let request = dbus_proxy(&session, service, path, interface)
        .await?
        .call::<_, _, ()>(method, &())
        .await;
    match request {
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

/// The restart method of the running desktop. The Plasma service can be
/// installed in other desktops, so it also needs the name of the desktop.
fn choose_session_restart(
    current_desktop: &str,
    has_service: impl Fn(&str) -> bool,
) -> Option<SessionRestart> {
    let plasma = current_desktop.split(':').any(|desktop| desktop == "KDE");
    if plasma && has_service(PLASMA_RESTART.0) {
        Some(PLASMA_RESTART)
    } else if has_service(GNOME_RESTART.0) {
        Some(GNOME_RESTART)
    } else {
        None
    }
}

async fn restart_with_logind() -> Result<(), SystemRestartError> {
    const LOGIND: &str = "org.freedesktop.login1";
    let request = async {
        let system = zbus::connection::Builder::system()?
            .method_timeout(DBUS_CALL_TIMEOUT)
            .build()
            .await?;
        let manager = dbus_proxy(
            &system,
            LOGIND,
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
        )
        .await?;
        let permission: String = manager.call("CanReboot", &()).await?;
        // Before version 257, systemd ignores the locks of the same user.
        let locks: String = manager.get_property("BlockInhibited").await?;
        if let Some(refusal) = logind_refusal(&permission, &locks) {
            return Ok(Err(refusal));
        }
        // `false` never asks for a password.
        manager.call::<_, _, ()>("Reboot", &(false,)).await?;
        Ok(Ok(()))
    };
    request
        .await
        .unwrap_or_else(|error| Err(restart_error(error)))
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
    match error {
        zbus::Error::MethodError(name, ..) => Some(name.as_str()),
        _ => None,
    }
}

fn restart_error(error: zbus::Error) -> SystemRestartError {
    match error_name(&error) {
        Some(name) => restart_error_from_name(name),
        None => SystemRestartError::Other(error.to_string()),
    }
}

fn restart_error_from_name(name: &str) -> SystemRestartError {
    match name {
        "org.freedesktop.DBus.Error.AccessDenied"
        | "org.freedesktop.DBus.Error.InteractiveAuthorizationRequired" => {
            SystemRestartError::NotPermitted
        }
        "org.freedesktop.login1.OperationInProgress" => SystemRestartError::AlreadyRestarting,
        "org.freedesktop.login1.BlockedByInhibitorLock" => SystemRestartError::BlockedByApp,
        name => SystemRestartError::Other(name.to_owned()),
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
        let both = ["org.kde.Shutdown", "org.gnome.SessionManager"];
        assert_eq!(choose("KDE", &both), Some(PLASMA_RESTART));
        assert_eq!(choose("ubuntu:GNOME", &both), Some(GNOME_RESTART));
        assert_eq!(choose("sway", &["org.kde.Shutdown"]), None);
        assert_eq!(choose("KDE", &[]), None);
    }

    #[test]
    fn logind_locks_and_missing_permission_refuse_the_restart() {
        use SystemRestartError::{BlockedByApp, NotPermitted};

        assert_eq!(logind_refusal("yes", "sleep:handle-power-key"), None);
        assert_eq!(logind_refusal("yes", "sleep:shutdown"), Some(BlockedByApp));
        assert_eq!(logind_refusal("inhibited", ""), Some(BlockedByApp));
        assert_eq!(
            logind_refusal("challenge-inhibitor-blocked", ""),
            Some(BlockedByApp)
        );
        for permission in ["no", "na", "challenge"] {
            assert_eq!(logind_refusal(permission, ""), Some(NotPermitted));
        }
    }

    #[test]
    fn dbus_errors_name_the_reason() {
        for (name, error) in [
            (
                "org.freedesktop.DBus.Error.InteractiveAuthorizationRequired",
                SystemRestartError::NotPermitted,
            ),
            (
                "org.freedesktop.login1.BlockedByInhibitorLock",
                SystemRestartError::BlockedByApp,
            ),
            (
                "org.freedesktop.login1.OperationInProgress",
                SystemRestartError::AlreadyRestarting,
            ),
            (
                "org.example.Failed",
                SystemRestartError::Other("org.example.Failed".into()),
            ),
        ] {
            assert_eq!(restart_error_from_name(name), error);
        }
    }
}
