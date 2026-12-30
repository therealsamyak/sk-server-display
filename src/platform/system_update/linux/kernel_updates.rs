//! Updates of the kernel package, and new releases of the distribution.
//!
//! Each package family has one small part. Other families have none, and then
//! the dashboard shows only a waiting restart.

use std::{fs, path::Path, time::Duration};

use anyhow::{Context as _, Result, ensure};

use super::{
    is_kernel_package,
    packagekit::{list_cached_dnf_updates, split_package_id},
};
use crate::{platform::power::run_helper_with_deadline, t3_code::find_program};

/// `checkupdates` downloads the package lists first.
const LIST_DEADLINE: Duration = Duration::from_secs(120);

/// Names with the old and the new version. Empty if the system is current.
pub(super) async fn find_kernel_or_release_updates(root: &Path) -> Result<Vec<String>> {
    let release = fs::read_to_string(root.join("proc/sys/kernel/osrelease"))
        .context("could not read the kernel version")?;
    let release = release.trim();
    if let Ok(package) =
        fs::read_to_string(root.join("usr/lib/modules").join(release).join("pkgbase"))
    {
        return Ok(find_arch_kernel_update(package.trim())?
            .into_iter()
            .collect());
    }
    if root.join("var/lib/dpkg/status").exists() {
        let kernel = find_debian_kernel_update()?;
        return Ok(kernel.into_iter().chain(new_ubuntu_release(root)).collect());
    }
    let updates = list_cached_dnf_updates().await?;
    Ok(fedora_kernel_update(release, &updates)
        .into_iter()
        .collect())
}

fn update_title(name: &str, old: &str, new: &str) -> String {
    format!("{name} {old} → {new}")
}

/// Asks `checkupdates`, which keeps package lists of its own.
fn find_arch_kernel_update(package: &str) -> Result<Option<String>> {
    const NO_UPDATES: i32 = 2;
    if find_program("checkupdates", &[]).is_none() {
        return Ok(None);
    }
    let folder = dirs::cache_dir()
        .context("no cache folder")?
        .join("server-status-display/checkupdates");
    // Not the default folder, which another update tool can use at the same time.
    let folder = format!("CHECKUPDATES_DB={}", folder.display());
    let (status, output) = run_helper_with_deadline(
        "env",
        &[&folder, "checkupdates", "--nocolor"],
        true,
        LIST_DEADLINE,
    )?;
    ensure!(
        status.success() || status.code() == Some(NO_UPDATES),
        "checkupdates failed with {status}"
    );
    Ok(arch_kernel_update(
        package,
        &String::from_utf8_lossy(&output),
    ))
}

/// Finds `package` in lines such as `linux 7.0.1-1 -> 7.0.2-1`.
fn arch_kernel_update(package: &str, updates: &str) -> Option<String> {
    updates.lines().find_map(|line| {
        let words: Vec<_> = line.split_whitespace().collect();
        match words[..] {
            [name, old, "->", new] if name == package => Some(update_title(name, old, new)),
            _ => None,
        }
    })
}

/// Simulates an upgrade with the package lists that the system refreshed
/// itself. A simulation takes no lock and changes nothing.
fn find_debian_kernel_update() -> Result<Option<String>> {
    let (status, output) = run_helper_with_deadline(
        "env",
        &[
            "LC_ALL=C",
            "apt-get",
            "--simulate",
            "--quiet",
            "dist-upgrade",
        ],
        true,
        LIST_DEADLINE,
    )?;
    ensure!(
        status.success(),
        "the apt-get simulation failed with {status}"
    );
    Ok(debian_kernel_update(&String::from_utf8_lossy(&output)))
}

/// Finds an installed kernel package in lines such as
/// `Inst linux-image-generic [6.8.0-50.51] (6.8.0-51.52 Ubuntu:24.04/noble [amd64])`.
fn debian_kernel_update(simulation: &str) -> Option<String> {
    let updates = simulation.lines().filter_map(|line| {
        let mut words = line.strip_prefix("Inst ")?.split_whitespace();
        let name = words.next().filter(|name| is_kernel_package(name))?;
        // A package without an old version is a new dependency of the update.
        let old = words.next()?.strip_prefix('[')?.strip_suffix(']')?;
        Some((name, old, words.next()?.strip_prefix('(')?))
    });
    // The package that follows new kernels has a shorter name than one kernel.
    let (name, old, new) = updates.min_by_key(|(name, ..)| name.len())?;
    Some(update_title(name, old, new))
}

/// A new Ubuntu release from the notice that the system prepares for the login.
fn new_ubuntu_release(root: &Path) -> Option<String> {
    let notice = "var/lib/ubuntu-release-upgrader/release-upgrade-available";
    let notice = fs::read_to_string(root.join(notice)).ok()?;
    let os_release = fs::read_to_string(root.join("etc/os-release")).ok()?;
    let value = |key: &str| {
        let line = os_release.lines().find_map(|line| line.strip_prefix(key));
        Some(line?.trim_matches('"'))
    };
    ubuntu_release_update(&notice, value("NAME=")?, value("VERSION_ID=")?)
}

/// Reads `New release '26.04.1 LTS' available.`
fn ubuntu_release_update(notice: &str, name: &str, installed: &str) -> Option<String> {
    let (new, _) = notice
        .trim()
        .strip_prefix("New release '")?
        .split_once('\'')?;
    // The notice can stay for some time after the upgrade.
    (!new.starts_with(installed)).then(|| update_title(name, installed, new))
}

/// Finds the kernel among PackageKit package IDs. `release` is the running
/// kernel, such as `7.0.1-200.fc43.x86_64`.
fn fedora_kernel_update(release: &str, package_ids: &[String]) -> Option<String> {
    let running = release
        .strip_suffix(std::env::consts::ARCH)
        .unwrap_or(release);
    package_ids
        .iter()
        .map(|id| split_package_id(id))
        .find(|(name, _)| is_kernel_package(name))
        .map(|(name, new)| update_title(name, running.trim_end_matches('.'), new))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arch_shows_only_the_package_of_the_running_kernel() {
        let others = "bash 5.3-1 -> 5.3-2\nlinux-firmware 1-1 -> 2-1\nlinux-lts 6.12-1 -> 6.12-2\n\
                      linux-custom-headers 7.0.1-1 -> 7.0.2-1\nsystemd 260-1 -> 261-1\n";
        assert_eq!(arch_kernel_update("linux-custom", others), None);
        assert_eq!(arch_kernel_update("linux-custom", ""), None);
        assert_eq!(
            arch_kernel_update(
                "linux-custom",
                &format!("{others}linux-custom 7.0.1-1 -> 7.0.2-1\n")
            )
            .as_deref(),
            Some("linux-custom 7.0.1-1 → 7.0.2-1")
        );
    }

    #[test]
    fn debian_shows_only_an_installed_kernel_package() {
        let others = "NOTE: This is only a simulation!\nCalculating upgrade...\n\
            Inst libc6 [2.39-1] (2.39-2 Ubuntu:24.04/noble-updates [amd64])\n\
            Inst linux-libc-dev [6.8.0-50.51] (6.8.0-51.52 Ubuntu:24.04/noble-updates [amd64])\n\
            Inst linux-image-6.8.0-51-generic (6.8.0-51.52 Ubuntu:24.04/noble-updates [amd64])\n\
            Conf libc6 (2.39-2 Ubuntu:24.04/noble-updates [amd64])\n";
        assert_eq!(debian_kernel_update(others), None);
        let kernel = "Inst linux-image-6.8.0-50-generic [6.8.0-50.51] (6.8.0-50.52 Ubuntu [amd64])\n\
            Inst linux-image-generic [6.8.0-50.51] (6.8.0-51.52 Ubuntu [amd64]) []\n";
        assert_eq!(
            debian_kernel_update(&format!("{others}{kernel}")).as_deref(),
            Some("linux-image-generic 6.8.0-50.51 → 6.8.0-51.52")
        );
    }

    #[test]
    fn ubuntu_shows_a_new_release_until_it_is_installed() {
        let notice = "New release '26.04.1 LTS' available.\nRun 'do-release-upgrade' to upgrade.\n";
        assert_eq!(
            ubuntu_release_update(notice, "Ubuntu", "24.04").as_deref(),
            Some("Ubuntu 24.04 → 26.04.1 LTS")
        );
        assert_eq!(ubuntu_release_update(notice, "Ubuntu", "26.04"), None);
        assert_eq!(ubuntu_release_update("", "Ubuntu", "24.04"), None);
    }

    #[test]
    fn fedora_shows_only_the_kernel_package() {
        let mut ids: Vec<String> = [
            "bash;5.3.1-1.fc43;x86_64;updates",
            "kernel-headers;7.0.2-200.fc43;x86_64;updates",
        ]
        .map(Into::into)
        .into();
        let running = format!("7.0.1-200.fc43.{}", std::env::consts::ARCH);
        assert_eq!(fedora_kernel_update(&running, &ids), None);
        ids.push("kernel-core;7.0.2-200.fc43;x86_64;updates".into());
        assert_eq!(
            fedora_kernel_update(&running, &ids).as_deref(),
            Some("kernel-core 7.0.1-200.fc43 → 7.0.2-200.fc43")
        );
    }
}
