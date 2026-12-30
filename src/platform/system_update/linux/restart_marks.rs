//! Files that show that a Linux system needs a restart after an update.

use std::{
    fs,
    io::{self, ErrorKind},
    path::Path,
};

use super::is_kernel_package;

/// Debian and Ubuntu, and `dnf needs-restarting` as root.
const REBOOT_REQUIRED: &str = "run/reboot-required";
/// Packages that set [`REBOOT_REQUIRED`], one on each line.
const REBOOT_REQUIRED_PACKAGES: &str = "run/reboot-required.pkgs";
/// openSUSE, as in `zypper needs-rebooting`.
const REBOOT_NEEDED: &str = "run/reboot-needed";
/// A new system version that ostree or bootc writes to the boot menu during the restart.
const OSTREE_STAGED_DEPLOYMENT: &str = "run/ostree/staged-deployment";
const CONTAINER_MARKS: &[&str] = &["run/.containerenv", ".dockerenv", "run/systemd/container"];
const MODULE_FOLDERS: &[&str] = &["usr/lib/modules", "lib/modules"];

/// Whether a restart waits below `root`, which is `/` outside the tests.
/// `Some(true)` means that the restart also installs the update.
pub(super) fn read_restart_mark(root: &Path) -> io::Result<Option<bool>> {
    if root.join(OSTREE_STAGED_DEPLOYMENT).try_exists()? {
        return Ok(Some(true));
    }
    let waits = kernel_restart_required(root)?
        || root.join(REBOOT_NEEDED).try_exists()?
        || nixos_kernel_replaced(root)?
        || kernel_modules_removed(root)?;
    Ok(waits.then_some(false))
}

/// Whether a new kernel set the Debian mark. A library alone also sets it.
fn kernel_restart_required(root: &Path) -> io::Result<bool> {
    if !root.join(REBOOT_REQUIRED).try_exists()? {
        return Ok(false);
    }
    let packages = existing(fs::read_to_string(root.join(REBOOT_REQUIRED_PACKAGES)))?;
    // Without the list, the mark can come from the kernel.
    Ok(packages.is_none_or(|packages| {
        packages
            .lines()
            .any(|name| is_kernel_package(name.trim()) || name.trim() == "linux-base")
    }))
}

/// Whether NixOS switched to a system with another kernel than the booted one.
fn nixos_kernel_replaced(root: &Path) -> io::Result<bool> {
    for part in ["kernel", "initrd", "kernel-modules"] {
        let link = |system| existing(fs::read_link(root.join("run").join(system).join(part)));
        if let (Some(booted), Some(current)) = (link("booted-system")?, link("current-system")?)
            && booted != current
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether an update removed the modules of the running kernel, as on Arch Linux.
fn kernel_modules_removed(root: &Path) -> io::Result<bool> {
    // A container uses the kernel of its host. A kernel can also have no modules.
    if !root.join("proc/modules").try_exists()? {
        return Ok(false);
    }
    for mark in CONTAINER_MARKS {
        if root.join(mark).try_exists()? {
            return Ok(false);
        }
    }
    let release = fs::read_to_string(root.join("proc/sys/kernel/osrelease"))?;
    let release = release.trim();
    // Windows supplies the kernel of WSL.
    if release.contains("WSL") || release.contains("Microsoft") {
        return Ok(false);
    }
    let mut other_kernel_installed = false;
    for folder in MODULE_FOLDERS {
        let Some(kernels) = existing(fs::read_dir(root.join(folder)))? else {
            continue;
        };
        for kernel in kernels {
            if kernel?.file_name() == release {
                return Ok(false);
            }
            other_kernel_installed = true;
        }
    }
    Ok(other_kernel_installed)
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

    /// A fake root folder with a running kernel `7.0.1-1`.
    struct FakeRoot(tempfile::TempDir);

    impl FakeRoot {
        fn new() -> Self {
            let root = Self(tempfile::tempdir().unwrap());
            root.write("proc/modules", "");
            root.write("proc/sys/kernel/osrelease", "7.0.1-1\n");
            root
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.0.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        fn mark(&self) -> Option<bool> {
            read_restart_mark(self.0.path()).unwrap()
        }
    }

    #[test]
    fn distribution_marks_show_a_waiting_restart() {
        assert_eq!(FakeRoot::new().mark(), None);
        for (path, expected) in [
            ("run/reboot-required", Some(false)),
            ("run/reboot-needed", Some(false)),
            ("run/ostree/staged-deployment", Some(true)),
            ("run/reboot-required.pkgs", None),
        ] {
            let root = FakeRoot::new();
            root.write(path, "");
            assert_eq!(root.mark(), expected, "{path}");
        }
    }

    #[test]
    fn debian_library_alone_needs_no_restart_notice() {
        let root = FakeRoot::new();
        root.write("run/reboot-required", "*** System restart required ***");
        root.write("run/reboot-required.pkgs", "libc6\ndbus\nlinux-firmware\n");
        assert_eq!(root.mark(), None);
        root.write(
            "run/reboot-required.pkgs",
            "libc6\nlinux-image-6.8.0-51-generic\n",
        );
        assert_eq!(root.mark(), Some(false));
    }

    #[test]
    fn removed_modules_of_the_running_kernel_show_a_waiting_restart() {
        for folder in MODULE_FOLDERS {
            let root = FakeRoot::new();
            root.write(&format!("{folder}/7.0.2-1/modules.dep"), "");
            assert_eq!(root.mark(), Some(false));
            root.write(&format!("{folder}/7.0.1-1/modules.dep"), "");
            assert_eq!(root.mark(), None);
        }
    }

    #[test]
    fn missing_modules_without_an_own_kernel_show_nothing() {
        for (path, text) in [
            ("run/.containerenv", ""),
            (".dockerenv", ""),
            ("run/systemd/container", "lxc"),
            ("proc/sys/kernel/osrelease", "6.6.1-microsoft-standard-WSL2"),
        ] {
            let root = FakeRoot::new();
            root.write("usr/lib/modules/7.0.2-1/modules.dep", "");
            root.write(path, text);
            assert_eq!(root.mark(), None, "{path}");
        }
        let root = FakeRoot::new();
        root.write("usr/lib/modules/7.0.2-1/modules.dep", "");
        fs::remove_file(root.0.path().join("proc/modules")).unwrap();
        assert_eq!(root.mark(), None);
        // An empty folder is not a sign of another installed kernel.
        let root = FakeRoot::new();
        fs::create_dir_all(root.0.path().join("usr/lib/modules")).unwrap();
        assert_eq!(root.mark(), None);
    }

    #[test]
    fn another_nixos_kernel_shows_a_waiting_restart() {
        let root = FakeRoot::new();
        let link = |system: &str, part: &str, target: &str| {
            let folder = root.0.path().join("run").join(system);
            fs::create_dir_all(&folder).unwrap();
            let _ = fs::remove_file(folder.join(part));
            symlink(target, folder.join(part)).unwrap();
        };
        for system in ["booted-system", "current-system"] {
            link(system, "kernel", "/nix/store/one-linux/bzImage");
            link(system, "initrd", "/nix/store/one-initrd/initrd");
        }
        assert_eq!(root.mark(), None);
        link("current-system", "initrd", "/nix/store/two-initrd/initrd");
        assert_eq!(root.mark(), Some(false));
    }
}
