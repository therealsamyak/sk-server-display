//! Files that show that a Linux system needs a restart after an update.

use std::{
    fs,
    io::{self, ErrorKind},
    path::Path,
};

use super::{super::SystemUpdateNotice, is_kernel_package};

/// Files that exist while a restart waits, and whether that restart installs the update.
const RESTART_MARKS: &[(&str, bool)] = &[
    // A new system version that ostree or bootc writes to the boot menu during the restart.
    ("run/ostree/staged-deployment", true),
    // openSUSE, as in `zypper needs-rebooting`.
    ("run/reboot-needed", false),
];
/// Debian and Ubuntu, and `dnf needs-restarting` as root.
const REBOOT_REQUIRED: &str = "run/reboot-required";
/// Packages that set [`REBOOT_REQUIRED`], one on each line.
const REBOOT_REQUIRED_PACKAGES: &str = "run/reboot-required.pkgs";
const CONTAINER_MARKS: [&str; 3] = ["run/.containerenv", ".dockerenv", "run/systemd/container"];
const MODULE_FOLDERS: [&str; 2] = ["usr/lib/modules", "lib/modules"];

/// Whether a restart waits below `root`, which is `/` outside the tests.
pub(super) fn read_restart_mark(root: &Path) -> io::Result<Option<SystemUpdateNotice>> {
    for &(mark, installs) in RESTART_MARKS {
        if root.join(mark).try_exists()? {
            return Ok(Some(SystemUpdateNotice::RestartWaiting { installs }));
        }
    }
    let waits = kernel_set_debian_mark(root)?
        || nixos_kernel_replaced(root)?
        || kernel_modules_removed(root)?;
    Ok(waits.then_some(SystemUpdateNotice::RestartWaiting { installs: false }))
}

/// A library alone also sets the Debian mark. Without the list, it can come from the kernel.
fn kernel_set_debian_mark(root: &Path) -> io::Result<bool> {
    let packages = existing(fs::read_to_string(root.join(REBOOT_REQUIRED_PACKAGES)))?;
    let from_kernel = packages.is_none_or(|packages| {
        let mut names = packages.lines().map(str::trim);
        names.any(|name| is_kernel_package(name) || name == "linux-base")
    });
    Ok(from_kernel && root.join(REBOOT_REQUIRED).try_exists()?)
}

/// Whether NixOS switched to a system with another kernel than the booted one.
fn nixos_kernel_replaced(root: &Path) -> io::Result<bool> {
    for part in ["kernel", "initrd", "kernel-modules"] {
        let link = |system| existing(fs::read_link(root.join("run").join(system).join(part)));
        let (booted, current) = (link("booted-system")?, link("current-system")?);
        if booted.is_some() && current.is_some() && booted != current {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether an update removed the modules of the running kernel, as on Arch Linux.
fn kernel_modules_removed(root: &Path) -> io::Result<bool> {
    let release = fs::read_to_string(root.join("proc/sys/kernel/osrelease"))?;
    // A container uses the kernel of its host, and WSL one of Windows. A kernel can also have
    // no modules.
    if ["WSL", "Microsoft"]
        .iter()
        .any(|name| release.contains(name))
        || CONTAINER_MARKS.iter().any(|mark| root.join(mark).exists())
        || !root.join("proc/modules").exists()
    {
        return Ok(false);
    }
    let mut kernels = Vec::new();
    for folder in MODULE_FOLDERS {
        for kernel in existing(fs::read_dir(root.join(folder)))?
            .into_iter()
            .flatten()
        {
            kernels.push(kernel?.file_name());
        }
    }
    Ok(!kernels.is_empty() && !kernels.iter().any(|kernel| kernel == release.trim()))
}

/// Separates a missing file from a failed read.
fn existing<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    /// Reads the marks of a system with these files, and with a running kernel `7.0.1-1`.
    fn mark(files: &[(&str, &str)]) -> Option<bool> {
        let root = tempfile::tempdir().unwrap();
        let kernel = [
            ("proc/modules", ""),
            ("proc/sys/kernel/osrelease", "7.0.1-1\n"),
        ];
        for (path, text) in kernel.iter().chain(files) {
            let path = root.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        match read_restart_mark(root.path()).unwrap()? {
            SystemUpdateNotice::RestartWaiting { installs } => Some(installs),
            SystemUpdateNotice::Available { .. } => panic!("not a restart"),
        }
    }

    #[test]
    fn distribution_marks_show_a_waiting_restart() {
        let library = (REBOOT_REQUIRED_PACKAGES, "libc6\ndbus\nlinux-firmware\n");
        let kernel = (
            REBOOT_REQUIRED_PACKAGES,
            "libc6\nlinux-image-6.8.0-51-generic\n",
        );
        for (files, expected) in [
            (vec![], None),
            (vec![("run/ostree/staged-deployment", "")], Some(true)),
            (vec![("run/reboot-needed", "")], Some(false)),
            (vec![(REBOOT_REQUIRED, "")], Some(false)),
            (vec![(REBOOT_REQUIRED, ""), kernel], Some(false)),
            (vec![(REBOOT_REQUIRED, ""), library], None),
            (vec![kernel], None),
        ] {
            assert_eq!(mark(&files), expected, "{files:?}");
        }
    }

    #[test]
    fn removed_modules_of_the_running_kernel_show_a_waiting_restart() {
        for folder in MODULE_FOLDERS {
            let new = format!("{folder}/7.0.2-1/modules.dep");
            let running = format!("{folder}/7.0.1-1/modules.dep");
            assert_eq!(mark(&[(&new, "")]), Some(false));
            assert_eq!(mark(&[(&new, ""), (&running, "")]), None);
            for other_kernel in [
                ("run/.containerenv", ""),
                (".dockerenv", ""),
                ("run/systemd/container", "lxc"),
                ("proc/sys/kernel/osrelease", "6.6.1-microsoft-standard-WSL2"),
            ] {
                assert_eq!(mark(&[(&new, ""), other_kernel]), None, "{other_kernel:?}");
            }
        }
    }

    #[test]
    fn another_nixos_kernel_shows_a_waiting_restart() {
        let root = tempfile::tempdir().unwrap();
        for (system, kernel) in [("booted-system", "one"), ("current-system", "two")] {
            let folder = root.path().join("run").join(system);
            fs::create_dir_all(&folder).unwrap();
            symlink(format!("/nix/store/{kernel}"), folder.join("kernel")).unwrap();
            symlink("/nix/store/one-initrd", folder.join("initrd")).unwrap();
            let replaced = nixos_kernel_replaced(root.path()).unwrap();
            assert_eq!(replaced, system == "current-system");
        }
    }
}
