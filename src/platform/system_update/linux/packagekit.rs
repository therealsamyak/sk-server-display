//! PackageKit: an update that is prepared for the next restart, and cached updates.

use std::{path::Path, time::Duration};

use anyhow::{Context as _, Result, bail, ensure};
use ashpd::zbus::names::MemberName;
use ashpd::zbus::{self, Connection, Proxy, fdo::DBusProxy, zvariant::OwnedObjectPath};
use futures_lite::{StreamExt as _, future::race};

use super::is_kernel_package;
use crate::platform::power::dbus_proxy;

const PACKAGEKIT: &str = "org.freedesktop.PackageKit";
const PACKAGEKIT_PATH: &str = "/org/freedesktop/PackageKit";
/// Exists while an update waits that installs during the next restart.
const PREPARED_UPDATE: &str = "/var/lib/PackageKit/prepared-update";
const CALL_TIMEOUT: Duration = Duration::from_secs(10);
const LIST_DEADLINE: Duration = Duration::from_secs(60);

/// Whether PackageKit has a new kernel ready to install during a restart.
pub(super) async fn kernel_update_prepared() -> Result<bool> {
    // The file avoids a start of the PackageKit service for each check.
    if !Path::new(PREPARED_UPDATE).exists() {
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
        .any(|id| is_kernel_package(id.split(';').next().unwrap_or_default())))
}

/// Installs the prepared update during the next restart. Returns whether another app had
/// already asked for that.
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
    let interface = "org.freedesktop.PackageKit.Offline";
    dbus_proxy(bus, PACKAGEKIT, PACKAGEKIT_PATH, interface).await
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
        let header = signal.header();
        match header.member().map(MemberName::as_str) {
            Some("Package") => {
                // The updates that PackageKit knows but cannot install.
                const PK_INFO_ENUM_BLOCKED: u32 = 9;
                let (info, package_id, _summary): (u32, String, String) =
                    signal.body().deserialize()?;
                // The upper 16 bits hold the severity.
                if info & 0xffff != PK_INFO_ENUM_BLOCKED {
                    packages.push(package_id);
                }
            }
            Some("Finished") => {
                const EXIT_SUCCESS: u32 = 1;
                let (exit, _runtime): (u32, u32) = signal.body().deserialize()?;
                let listed = exit == EXIT_SUCCESS;
                ensure!(listed, "PackageKit could not list the updates");
                return Ok(packages);
            }
            _ => {}
        }
    }
    bail!("PackageKit stopped while it listed the updates")
}
