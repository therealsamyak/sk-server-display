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

use super::SystemUpdateNotice;
pub(super) use restart_request::request_system_restart;
pub(super) use update_app::open_update_screen;

pub(super) async fn read_waiting_restart() -> Result<Option<SystemUpdateNotice>> {
    // A failure of PackageKit must not hide a mark from the files.
    let prepared = packagekit::kernel_update_prepared().await;
    if matches!(prepared, Ok(true)) {
        return Ok(Some(SystemUpdateNotice::RestartWaiting { installs: true }));
    }
    let mark = restart_marks::read_restart_mark(Path::new("/"))
        .context("could not read the restart marks")?;
    match mark {
        Some(notice) => Ok(Some(notice)),
        None => prepared.map(|_| None),
    }
}

pub(super) async fn find_available_update() -> Result<Option<SystemUpdateNotice>> {
    let titles = kernel_updates::find_kernel_or_release_updates().await?;
    let has_update_screen = update_app::system_update_command().is_some();
    Ok(SystemUpdateNotice::available(titles, has_update_screen))
}

/// Whether a package has the kernel image of Debian and Ubuntu, Fedora, or openSUSE.
fn is_kernel_package(name: &str) -> bool {
    name.starts_with("linux-image-") || matches!(name, "kernel-core" | "kernel-default")
}
