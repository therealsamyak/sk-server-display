//! PackageKit: an update that is prepared for the next restart, and cached updates.

use std::{path::Path, time::Duration};

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use ashpd::zbus::{self, Connection, Proxy, fdo::DBusProxy, zvariant::OwnedObjectPath};
use futures_lite::{StreamExt as _, future::race};

use super::{dbus_proxy, is_kernel_package};

const PACKAGEKIT: &str = "org.freedesktop.PackageKit";
const PACKAGEKIT_PATH: &str = "/org/freedesktop/PackageKit";
/// Exists while an update waits that installs during the next restart.
const PREPARED_UPDATE: &str = "var/lib/PackageKit/prepared-update";
const CALL_TIMEOUT: Duration = Duration::from_secs(10);
const LIST_DEADLINE: Duration = Duration::from_secs(60);

/// Whether PackageKit has a new kernel ready to install during a restart.
pub(super) async fn kernel_update_prepared(root: &Path) -> Result<bool> {
    // The file avoids a start of the PackageKit service for each check.
    if !root.join(PREPARED_UPDATE).exists() {
        return Ok(false);
    }
    let Some(bus) = open_packagekit().await? else {
        return Ok(false);
    };
    let offline = offline_updates(&bus).await?;
    if !offline.get_property::<bool>("UpdatePrepared").await? {
        return Ok(false);
    }
    let packages: Vec<String> = offline.call("GetPrepared", &()).await?;
    Ok(packages
        .iter()
        .any(|id| is_kernel_package(split_package_id(id).0)))
}

/// Installs the prepared update during the next restart. Returns whether
/// another app had already asked for that.
pub(super) async fn trigger_prepared_update(bus: &Connection) -> zbus::Result<bool> {
    let offline = offline_updates(bus).await?;
    let triggered = offline.get_property("UpdateTriggered").await?;
    offline.call::<_, _, ()>("Trigger", &("reboot",)).await?;
    Ok(triggered)
}

/// Takes back [`trigger_prepared_update`].
pub(super) async fn cancel_prepared_update(bus: &Connection) -> zbus::Result<()> {
    offline_updates(bus).await?.call("Cancel", &()).await
}

async fn offline_updates(bus: &Connection) -> zbus::Result<Proxy<'static>> {
    dbus_proxy(
        bus,
        PACKAGEKIT,
        PACKAGEKIT_PATH,
        "org.freedesktop.PackageKit.Offline",
    )
    .await
}

/// Opens the system bus if PackageKit is installed.
pub(super) async fn open_packagekit() -> Result<Option<Connection>> {
    let bus = zbus::connection::Builder::system()?
        .method_timeout(CALL_TIMEOUT)
        .build()
        .await
        .context("could not open the system bus")?;
    let installed = DBusProxy::new(&bus)
        .await?
        .list_activatable_names()
        .await?
        .iter()
        .any(|name| name.as_str() == PACKAGEKIT);
    Ok(installed.then_some(bus))
}

/// Package IDs of the updates in the lists that PackageKit already has. Empty
/// unless PackageKit uses DNF. Its other backends lock the package manager or
/// are not checked for a kernel.
pub(super) async fn list_cached_dnf_updates() -> Result<Vec<String>> {
    let Some(bus) = open_packagekit().await? else {
        return Ok(Vec::new());
    };
    let packagekit = dbus_proxy(&bus, PACKAGEKIT, PACKAGEKIT_PATH, PACKAGEKIT).await?;
    let backend: String = packagekit.get_property("BackendName").await?;
    if !backend.starts_with("dnf") {
        return Ok(Vec::new());
    }
    race(list_updates(&bus, &packagekit), async {
        async_io::Timer::after(LIST_DEADLINE).await;
        bail!("PackageKit did not list the updates in time")
    })
    .await
}

async fn list_updates(bus: &Connection, packagekit: &Proxy<'_>) -> Result<Vec<String>> {
    // The bit of PK_FILTER_ENUM_NONE.
    const NO_FILTER: u64 = 1 << 1;
    // An age of UINT_MAX does not refresh the package lists.
    const HINTS: &[&str] = &[
        "background=true",
        "interactive=false",
        "cache-age=4294967295",
    ];

    let path: OwnedObjectPath = packagekit.call("CreateTransaction", &()).await?;
    let interface = "org.freedesktop.PackageKit.Transaction";
    let transaction = dbus_proxy(bus, PACKAGEKIT, path.as_str(), interface).await?;
    let mut signals = transaction.receive_all_signals().await?;
    transaction.call::<_, _, ()>("SetHints", &(HINTS,)).await?;
    transaction
        .call::<_, _, ()>("GetUpdates", &(NO_FILTER,))
        .await?;
    let mut packages = Vec::new();
    while let Some(signal) = signals.next().await {
        match signal.header().member().map(|member| member.as_str()) {
            Some("Package") => {
                let (info, package_id, _summary): (u32, String, String) =
                    signal.body().deserialize()?;
                if !update_is_blocked(info) {
                    packages.push(package_id);
                }
            }
            Some("Finished") => {
                const EXIT_SUCCESS: u32 = 1;
                let (exit, _runtime): (u32, u32) = signal.body().deserialize()?;
                ensure!(
                    exit == EXIT_SUCCESS,
                    "PackageKit could not list the updates"
                );
                return Ok(packages);
            }
            _ => {}
        }
    }
    Err(anyhow!("PackageKit stopped while it listed the updates"))
}

/// Whether PackageKit knows an update that it cannot install.
fn update_is_blocked(info: u32) -> bool {
    const PK_INFO_ENUM_BLOCKED: u32 = 9;
    // The upper 16 bits hold the severity.
    info & 0xffff == PK_INFO_ENUM_BLOCKED
}

/// Name and version from a `name;version;arch;data` package ID.
pub(super) fn split_package_id(package_id: &str) -> (&str, &str) {
    let mut parts = package_id.split(';');
    (
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocked_update_ignores_the_severity() {
        assert!(update_is_blocked(9));
        assert!(update_is_blocked(9 | 3 << 16));
        assert!(!update_is_blocked(8 | 3 << 16));
    }

    #[test]
    fn missing_prepared_update_needs_no_service() {
        let root = tempfile::tempdir().unwrap();
        let prepared = futures_lite::future::block_on(kernel_update_prepared(root.path()));
        assert!(!prepared.unwrap());
    }
}
