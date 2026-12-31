//! Updates of the kernel package, and new releases of the distribution.

use std::{fs, path::Path, time::Duration};

use anyhow::{Context as _, Result, ensure};

use super::{is_kernel_package, packagekit::list_cached_dnf_updates};
use crate::{platform::power::run_helper, t3_code::find_program};

/// `checkupdates` downloads the package lists first.
const LIST_DEADLINE: Duration = Duration::from_secs(120);

/// Names with the old and the new version. Empty if the system is current, or if its package
/// manager is not known.
pub(super) async fn find_kernel_or_release_updates() -> Result<Vec<String>> {
    let release = fs::read_to_string("/proc/sys/kernel/osrelease")
        .context("could not read the kernel version")?;
    let release = release.trim();
    let arch_package = fs::read_to_string(format!("/usr/lib/modules/{release}/pkgbase"));
    let titles = if let Ok(package) = arch_package {
        let updates = list_arch_updates()?;
        vec![kernel_update(&updates, |name| name == package.trim())]
    } else if Path::new("/var/lib/dpkg/status").exists() {
        let updates = list_debian_updates()?;
        vec![
            kernel_update(&updates, is_kernel_package),
            new_ubuntu_release(),
        ]
    } else {
        let updates = list_cached_dnf_updates().await?;
        vec![fedora_kernel_update(release, &updates)]
    };
    Ok(titles.into_iter().flatten().collect())
}

fn update_title(name: &str, old: &str, new: &str) -> String {
    format!("{name} {old} → {new}")
}

/// Asks `checkupdates`, which keeps package lists of its own. They are not in its default
/// folder, which another update tool can use at the same time.
fn list_arch_updates() -> Result<String> {
    const NO_UPDATES: i32 = 2;
    if find_program("checkupdates", &[]).is_none() {
        return Ok(String::new());
    }
    let folder = dirs::cache_dir()
        .context("no cache folder")?
        .join("server-status-display/checkupdates");
    let folder = format!("CHECKUPDATES_DB={}", folder.display());
    let command = [&*folder, "checkupdates", "--nocolor"];
    let output = run_helper("env", &command, LIST_DEADLINE)?;
    let listed = matches!(output.status.code(), Some(0 | NO_UPDATES));
    ensure!(listed, "checkupdates failed with {}", output.status);
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Simulates an upgrade with the package lists that the system refreshed itself. A
/// simulation takes no lock and changes nothing.
fn list_debian_updates() -> Result<String> {
    let command = "LC_ALL=C apt-get --simulate --quiet dist-upgrade";
    let command: Vec<_> = command.split(' ').collect();
    let output = run_helper("env", &command, LIST_DEADLINE)?;
    ensure!(
        output.status.success(),
        "the apt-get simulation failed with {}",
        output.status
    );
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Finds an installed kernel package in the lines of `checkupdates` or `apt-get`.
fn kernel_update(updates: &str, is_kernel: impl Fn(&str) -> bool) -> Option<String> {
    let (name, old, new) = updates
        .lines()
        .filter_map(package_update)
        .filter(|(name, ..)| is_kernel(name))
        // The package that follows new kernels has a shorter name than one kernel.
        .min_by_key(|(name, ..)| name.len())?;
    Some(update_title(name, old, new))
}

/// Name, old version and new version from `linux 7.0.1-1 -> 7.0.2-1`, or from
/// `Inst linux-image-generic [6.8.0-50.51] (6.8.0-51.52 Ubuntu:24.04/noble [amd64])`. Without
/// an old version, the package is a new dependency.
fn package_update(line: &str) -> Option<(&str, &str, &str)> {
    let words: Vec<_> = line.split_whitespace().take(4).collect();
    match words[..] {
        [name, old, "->", new] => Some((name, old, new)),
        ["Inst", name, old, new] => {
            let old = old.strip_prefix('[')?.strip_suffix(']')?;
            Some((name, old, new.strip_prefix('(')?))
        }
        _ => None,
    }
}

/// A new Ubuntu release from the notice that the system prepares for the login.
fn new_ubuntu_release() -> Option<String> {
    let notice = "/var/lib/ubuntu-release-upgrader/release-upgrade-available";
    let notice = fs::read_to_string(notice).ok()?;
    ubuntu_release_update(&notice, &fs::read_to_string("/etc/os-release").ok()?)
}

/// Reads `New release '26.04.1 LTS' available.`
fn ubuntu_release_update(notice: &str, os_release: &str) -> Option<String> {
    let value = |key| {
        let line = os_release.lines().find_map(|line| line.strip_prefix(key));
        Some(line?.trim_matches('"'))
    };
    let new = notice.trim().strip_prefix("New release '")?;
    let (new, _) = new.split_once('\'')?;
    let (name, installed) = (value("NAME=")?, value("VERSION_ID=")?);
    // The notice can stay for some time after the upgrade.
    (!new.starts_with(installed)).then(|| update_title(name, installed, new))
}

/// Finds the kernel among PackageKit IDs. `release` is the running kernel, such as
/// `7.0.1-200.fc43.x86_64`.
fn fedora_kernel_update(release: &str, package_ids: &[String]) -> Option<String> {
    let running = release.trim_end_matches(std::env::consts::ARCH);
    package_ids.iter().find_map(|id| {
        let mut parts = id.split(';');
        let name = parts.next().filter(|name| is_kernel_package(name))?;
        Some(update_title(
            name,
            running.trim_end_matches('.'),
            parts.next()?,
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_installed_kernel_package_counts() {
        let arch = "bash 5.3-1 -> 5.3-2\nlinux-firmware 1-1 -> 2-1\nlinux-lts 6.12-1 -> 6.12-2\n";
        let debian = "NOTE: This is only a simulation!\n\
            Inst libc6 [2.39-1] (2.39-2 Ubuntu:24.04/noble-updates [amd64])\n\
            Inst linux-libc-dev [6.8.0-50.51] (6.8.0-51.52 Ubuntu:24.04/noble-updates [amd64])\n\
            Inst linux-image-6.8.0-51-generic (6.8.0-51.52 Ubuntu:24.04/noble-updates [amd64])\n\
            Conf libc6 (2.39-2 Ubuntu:24.04/noble-updates [amd64])\n";
        let arch_kernel = "linux 7.0.1-1 -> 7.0.2-1\n";
        let debian_kernel = "Inst linux-image-6.8.0-50-generic [6.8.0-50.51] (6.8.0-50.52 Ubuntu)\n\
            Inst linux-image-generic [6.8.0-50.51] (6.8.0-51.52 Ubuntu [amd64]) []\n";
        let is_arch_kernel = |name: &str| name == "linux";

        assert_eq!(kernel_update(arch, is_arch_kernel), None);
        assert_eq!(kernel_update(debian, is_kernel_package), None);
        assert_eq!(
            kernel_update(&format!("{arch}{arch_kernel}"), is_arch_kernel).as_deref(),
            Some("linux 7.0.1-1 → 7.0.2-1")
        );
        assert_eq!(
            kernel_update(&format!("{debian}{debian_kernel}"), is_kernel_package).as_deref(),
            Some("linux-image-generic 6.8.0-50.51 → 6.8.0-51.52")
        );
    }

    #[test]
    fn ubuntu_shows_a_new_release_until_it_is_installed() {
        let notice = "New release '26.04.1 LTS' available.\nRun 'do-release-upgrade' to upgrade.\n";
        let update = |notice, version| {
            let os_release = format!("NAME=\"Ubuntu\"\nVERSION_ID=\"{version}\"\n");
            ubuntu_release_update(notice, &os_release)
        };
        let expected = Some("Ubuntu 24.04 → 26.04.1 LTS".to_owned());
        assert_eq!(update(notice, "24.04"), expected);
        assert_eq!(update(notice, "26.04"), None);
        assert_eq!(update("", "24.04"), None);
    }

    #[test]
    fn fedora_shows_only_the_kernel_package() {
        let ids = [
            "kernel-headers;7.0.2-200.fc43;x86_64;updates".to_owned(),
            "kernel-core;7.0.2-200.fc43;x86_64;updates".to_owned(),
        ];
        let running = format!("7.0.1-200.fc43.{}", std::env::consts::ARCH);
        assert_eq!(fedora_kernel_update(&running, &ids[..1]), None);
        assert_eq!(
            fedora_kernel_update(&running, &ids).as_deref(),
            Some("kernel-core 7.0.1-200.fc43 → 7.0.2-200.fc43")
        );
    }
}
