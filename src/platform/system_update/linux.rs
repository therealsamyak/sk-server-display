//! Linux system updates: the kernel package, or a new release of the distribution.
//!
//! The checks use facts and not the distribution name. They need no root,
//! never change the package database and never take its lock.

mod kernel_updates;
mod packagekit;
mod restart_marks;
mod restart_request;
mod update_app;

use std::path::Path;

use anyhow::{Context as _, Result};
use ashpd::zbus::{
    self, Connection, Proxy,
    proxy::{Builder, CacheProperties},
};

use super::SystemUpdateNotice;
pub(super) use restart_request::request_system_restart;
pub(super) use update_app::open_update_screen;

const ROOT: &str = "/";

pub(super) async fn read_waiting_restart() -> Result<Option<SystemUpdateNotice>> {
    let mark = restart_marks::read_restart_mark(Path::new(ROOT))
        .context("could not read the restart marks")?;
    // A failure here must not hide a mark from the files.
    let prepared = packagekit::kernel_update_prepared(Path::new(ROOT)).await;
    let installs = match (mark, &prepared) {
        (Some(true), _) | (_, Ok(true)) => true,
        (Some(false), _) => false,
        (None, _) => return prepared.map(|_| None),
    };
    Ok(Some(SystemUpdateNotice::RestartWaiting { installs }))
}

pub(super) async fn find_available_update() -> Result<Option<SystemUpdateNotice>> {
    let titles = kernel_updates::find_kernel_or_release_updates(Path::new(ROOT)).await?;
    Ok((!titles.is_empty()).then(|| SystemUpdateNotice::Available {
        titles,
        has_update_screen: update_app::system_update_command().is_some(),
    }))
}

/// Whether a package has the kernel image of Debian and Ubuntu, Fedora, or openSUSE.
fn is_kernel_package(name: &str) -> bool {
    name.starts_with("linux-image-") || matches!(name, "kernel-core" | "kernel-default")
}

async fn dbus_proxy<'a>(
    bus: &Connection,
    destination: &'a str,
    path: &'a str,
    interface: &'a str,
) -> zbus::Result<Proxy<'a>> {
    Builder::<Proxy<'_>>::new(bus)
        .destination(destination)?
        .path(path)?
        .interface(interface)?
        .cache_properties(CacheProperties::No)
        .build()
        .await
}
