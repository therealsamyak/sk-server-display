//! Verify a release binary and replace a portable executable after it exits.
//!
//! The replacement needs a process that outlives the dashboard. That worker is a
//! copy of the installed build in a staging folder beside it, so it is also the
//! backup: if the new build shows no window, the worker moves itself back.

use std::{
    env,
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Read, Seek as _},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context as _, bail, ensure};
use sha2::{Digest as _, Sha256};

use super::{
    relaunch::{
        commit_successor, reap_successor, report_start_error, start_successor, startup_args,
        stop_successor, wait_for_predecessor,
    },
    release::ReleaseUpdate,
};

const WORKER_ARG: &str = "--status-update-worker";
const STAGED_BINARY: &str = "pending-build";
const PREVIOUS_BINARY: &str = if cfg!(windows) {
    "previous-build.exe"
} else {
    "previous-build"
};
// The worker of an older build uses these four names too, so they must not change.
const STAGE_PREFIX: &str = ".server-status-update-";
/// File that the new build writes after its first frame, and the worker removes.
const READY_MARKER: &str = "first-frame";
const ACCEPTED_MARKER: &str = "update-accepted";
pub(super) const UPDATE_ERROR: &str = "STATUS_DISPLAY_UPDATE_ERROR";
pub(super) const CLEANUP_DIR: &str = "STATUS_DISPLAY_UPDATE_CLEANUP";

/// A verified build beside the installed one and its waiting update worker.
pub(crate) struct PreparedAppUpdate(Option<PendingUpdate>);

struct PendingUpdate {
    signal: ChildStdin,
    worker: Child,
    folder: tempfile::TempDir,
}

/// Download and verify the release without changing the installed binary.
pub(crate) fn prepare_app_update(update: &ReleaseUpdate) -> anyhow::Result<PreparedAppUpdate> {
    #[cfg(target_os = "linux")]
    if fs::read_to_string("/proc/self/cgroup").is_ok_and(|groups| runs_as_systemd_service(&groups))
    {
        bail!(
            "This app runs as a systemd service. Update its executable through the service manager so the update worker is not stopped on exit."
        );
    }
    let executable = env::current_exe()
        .context("Could not locate the installed status display.")?
        .canonicalize()?;
    let parent = executable
        .parent()
        .context("The app needs an install folder.")?;
    let folder = tempfile::Builder::new()
        .prefix(STAGE_PREFIX)
        .tempdir_in(parent)
        .context("The app's install folder must be writable.")?;
    let staged = folder.path().join(STAGED_BINARY);
    let download = update.download_release_asset()?.into_body().into_reader();
    save_verified_build(download, &staged, &update.sha256, update.size)?;
    fs::set_permissions(&staged, fs::metadata(&executable)?.permissions())?;
    fs::copy(&executable, folder.path().join(PREVIOUS_BINARY))
        .context("Could not prepare the update worker.")?;
    let mut command = Command::new(folder.path().join(PREVIOUS_BINARY));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command
        .arg(WORKER_ARG)
        .arg(&executable)
        .args(startup_args().1.skip(1));
    let (signal, worker) = start_successor(&mut command)?;
    Ok(PreparedAppUpdate(Some(PendingUpdate {
        signal,
        worker,
        folder,
    })))
}

impl PreparedAppUpdate {
    /// Commit the update worker and hand its exit signal to the dashboard.
    pub(crate) fn commit(mut self) -> anyhow::Result<ChildStdin> {
        let PendingUpdate {
            signal,
            mut worker,
            folder,
        } = self.0.take().context("The update was already committed.")?;
        match commit_successor(signal) {
            Ok(signal) => {
                // The worker uses the folder now, and the new build removes it.
                let _folder = folder.keep();
                reap_successor(worker);
                Ok(signal)
            }
            Err(error) => {
                stop_successor(&mut worker);
                Err(error)
            }
        }
    }
}

impl Drop for PreparedAppUpdate {
    fn drop(&mut self) {
        if let Some(PendingUpdate { worker, .. }) = &mut self.0 {
            // Windows keeps the staged executable in use until its worker exits.
            stop_successor(worker);
        }
    }
}

/// Whether a systemd service runs the app and would stop the update worker on exit.
/// XDG autostart units of the user manager do not count. The units that
/// `systemd-xdg-autostart-generator` writes set `ExitType=cgroup` (systemd 250
/// and later), so they stay active while the worker and the new app run.
#[cfg(target_os = "linux")]
fn runs_as_systemd_service(groups: &str) -> bool {
    groups
        .lines()
        .filter_map(|line| {
            let old_format = || Some(line.split_once(":name=systemd:")?.1);
            line.strip_prefix("0::").or_else(old_format)
        })
        .any(|path| {
            let mut units = path.rsplit('/');
            let unit = units.find(|unit| unit.ends_with(".service") || unit.ends_with(".scope"));
            let mut autostart = |unit: &str| {
                let of_user = units.any(|unit| unit.starts_with("user@"));
                of_user && unit.starts_with("app-") && unit.ends_with("@autostart.service")
            };
            unit.is_some_and(|unit| unit.ends_with(".service") && !autostart(unit))
        })
}

fn save_verified_build(
    mut source: impl Read,
    destination: &Path,
    expected_sha256: &str,
    expected_size: u64,
) -> anyhow::Result<()> {
    let mut header = [0; 4];
    source
        .read_exact(&mut header)
        .context("Could not read the update executable.")?;
    ensure!(
        executable_header(header),
        "Select a status display executable for this operating system."
    );
    let source = header.as_slice().chain(source);
    let mut file = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(destination)?;
    let size = io::copy(&mut source.take(expected_size + 1), &mut file)?;
    ensure!(
        size == expected_size,
        "The download does not match the release file size."
    );
    file.sync_all()?;
    file.rewind()?;
    let mut sha256 = Sha256::new();
    io::copy(&mut file, &mut sha256)?;
    ensure!(
        format!("{:x}", sha256.finalize()).eq_ignore_ascii_case(expected_sha256),
        "The download does not match the release SHA-256 checksum."
    );
    Ok(())
}

fn executable_header(header: [u8; 4]) -> bool {
    #[cfg(target_os = "windows")]
    return header.starts_with(b"MZ");
    #[cfg(target_os = "linux")]
    return header == *b"\x7fELF";
    #[cfg(target_os = "macos")]
    return matches!(
        u32::from_be_bytes(header),
        0xfeedfacf | 0xcffaedfe | 0xcafebabe | 0xcafebabf
    );
}

/// Run the staged update worker before starting GPUI.
pub(crate) fn handle_app_update_worker() -> Option<anyhow::Result<()>> {
    let mut args = env::args_os().skip(1);
    let is_worker = args.next().as_deref() == Some(OsStr::new(WORKER_ARG));
    is_worker.then(|| {
        let target = args
            .next()
            .context("Update worker needs an install path.")?;
        run_update_worker(Path::new(&target), &args.collect::<Vec<_>>())
    })
}

fn run_update_worker(target: &Path, args: &[OsString]) -> anyhow::Result<()> {
    let worker = env::current_exe()?.canonicalize()?;
    let staging = worker
        .parent()
        .filter(|folder| is_update_staging(folder, target))
        .context("Invalid update staging folder.")?;
    let _lock = lock_installation(target).inspect_err(report_start_error)?;
    if !wait_for_predecessor()? {
        return Ok(());
    }
    let launch = || {
        let mut command = Command::new(target);
        command
            .args(args)
            // The output of the worker ends at the old dashboard.
            .stdout(Stdio::null())
            .env(CLEANUP_DIR, staging)
            .env_remove(UPDATE_ERROR);
        command
    };
    let report = |error: String| {
        let launched = launch().env(UPDATE_ERROR, &error).spawn();
        launched.context(error).map(drop)
    };
    if let Err(error) = replace_executable(&staging.join(STAGED_BINARY), target) {
        return report(format!("Could not install the update. {error}"));
    }
    let started = launch().spawn().map_err(anyhow::Error::from);
    let Err(error) = started.and_then(|child| wait_for_update_window(child, staging)) else {
        return Ok(());
    };
    let restored = staging.join(STAGED_BINARY);
    fs::copy(&worker, &restored)
        .and_then(|_| replace_executable(&restored, target))
        .with_context(|| {
            let backup = worker.display();
            format!("Could not restore the previous build at {backup}")
        })?;
    report(format!(
        "The update could not start. The previous build was restored. {error}"
    ))
}

fn wait_for_update_window(mut child: Child, staging: &Path) -> anyhow::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        let ready = staging.join(READY_MARKER);
        if ready.is_file() {
            if let Err(error) = File::create_new(staging.join(ACCEPTED_MARKER)) {
                eprintln!("Could not record acceptance of the updated window: {error}");
            }
            if let Err(error) = fs::remove_file(ready)
                && error.kind() != io::ErrorKind::NotFound
            {
                eprintln!("Could not remove the first frame marker: {error}");
            }
            return Ok(());
        }
        if let Some(status) = child.try_wait()? {
            bail!("The updated build exited before its first window ({status}).");
        }
        thread::sleep(Duration::from_millis(100));
    }
    child.kill()?;
    child.wait()?;
    bail!("The updated build did not open a window within 30 seconds.")
}

/// Keeps two dashboards of one executable from updating it at the same time.
fn lock_installation(target: &Path) -> anyhow::Result<File> {
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(target.with_file_name(".server-status-update.lock"))?;
    lock.try_lock()
        .context("Another status display update is in progress.")?;
    Ok(lock)
}

/// Windows keeps the file of a closed app in use for a short time.
fn replace_executable(from: &Path, target: &Path) -> io::Result<()> {
    for _ in 0..40 {
        match fs::rename(from, target) {
            Err(error) if cfg!(windows) && error.kind() == io::ErrorKind::PermissionDenied => {
                thread::sleep(Duration::from_millis(100));
            }
            result => return result,
        }
    }
    fs::rename(from, target)
}

fn is_update_staging(folder: &Path, target: &Path) -> bool {
    let name = folder.file_name().and_then(OsStr::to_str);
    folder.is_absolute()
        && folder.parent() == target.parent()
        && name
            .and_then(|name| name.strip_prefix(STAGE_PREFIX))
            .is_some_and(|suffix| {
                !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
            })
}

/// Acknowledge the restarted window and return any update failure to show.
pub(crate) fn finish_app_update() -> Option<String> {
    // Each new window calls this, but the environment stays the same.
    static FINISHED: AtomicBool = AtomicBool::new(false);
    if FINISHED.swap(true, Ordering::Relaxed) {
        return None;
    }
    let folder = PathBuf::from(env::var_os(CLEANUP_DIR)?);
    let executable = env::current_exe().ok()?.canonicalize().ok()?;
    if !is_update_staging(&folder, &executable) {
        return None;
    }
    let error = env::var(UPDATE_ERROR).ok();
    let ready = folder.join(READY_MARKER);
    if error.is_none()
        && let Err(error) = fs::write(&ready, [])
    {
        log::warn!("Could not signal the update worker: {error}");
        return None;
    }
    thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(35);
        let accepted = folder.join(ACCEPTED_MARKER);
        while ready.exists() && !accepted.exists() {
            if Instant::now() >= deadline {
                log::warn!("The update worker did not acknowledge the new window.");
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
        remove_update_staging(&folder);
    });
    error
}

fn remove_update_staging(folder: &Path) {
    // Windows briefly keeps the worker executable in use. The older updater
    // also used a separate backup and worker, so clean up their names too.
    for _ in 0..50 {
        for file in [
            STAGED_BINARY,
            PREVIOUS_BINARY,
            "previous-build",
            "update-worker",
            "update-worker.exe",
            "worker-ready",
            "worker-error",
            READY_MARKER,
            ACCEPTED_MARKER,
        ] {
            if let Err(error) = fs::remove_file(folder.join(file))
                && !matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                )
            {
                log::debug!("Could not remove update file {file}: {error}");
            }
        }
        match fs::remove_dir(folder) {
            Ok(()) => return,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return,
            Err(_) => thread::sleep(Duration::from_millis(100)),
        }
    }
    log::warn!("Could not remove the temporary update folder.");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_only_a_build_with_the_expected_bytes() {
        let folder = tempfile::tempdir().unwrap();
        #[cfg(target_os = "linux")]
        let header = b"\x7fELF";
        #[cfg(target_os = "windows")]
        let header = b"MZ\0\0";
        #[cfg(target_os = "macos")]
        let header = b"\xfe\xed\xfa\xcf";
        let build = [header.as_slice(), b"test update bytes"].concat();
        let size = build.len() as u64;
        let sha256 = format!("{:x}", Sha256::digest(&build));
        let wrong = "0".repeat(64);
        for (name, sha256, size, verified) in [
            ("verified", &sha256, size, true),
            ("wrong digest", &wrong, size, false),
            ("too long", &sha256, size - 1, false),
            ("too short", &sha256, size + 1, false),
        ] {
            let path = folder.path().join(name);
            let saved = save_verified_build(build.as_slice(), &path, sha256, size);
            assert_eq!(saved.is_ok(), verified, "{name}");
        }
        assert_eq!(fs::read(folder.path().join("verified")).unwrap(), build);
        let wrong_format = b"test update bytes";
        let digest = format!("{:x}", Sha256::digest(wrong_format));
        let error = save_verified_build(
            wrong_format.as_slice(),
            &folder.path().join("wrong format"),
            &digest,
            wrong_format.len() as u64,
        )
        .unwrap_err();
        assert!(error.to_string().contains("operating system"), "{error}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn systemd_services_are_told_apart_from_desktop_scopes() {
        let user = "/user.slice/user-1000.slice/user@1000.service/app.slice";
        for (groups, service) in [
            ("0::/system.slice/example.service/worker".to_owned(), true),
            (format!("0::{user}/display.service"), true),
            (format!("0::{user}/app-display@other.service"), true),
            (format!("0::{user}/app-display.scope"), false),
            (format!("0::{user}/app-display@autostart.service"), false),
            (
                "0::/system.slice/app-display@autostart.service".to_owned(),
                true,
            ),
            (
                "4:memory:/other.service\n1:name=systemd:/a.service".to_owned(),
                true,
            ),
            (
                "4:memory:/other.service\n1:name=systemd:/a.scope".to_owned(),
                false,
            ),
            ("0::/".to_owned(), false),
        ] {
            assert_eq!(runs_as_systemd_service(&groups), service, "{groups}");
        }
    }

    #[test]
    fn only_one_worker_can_prepare_an_installation() {
        let install = tempfile::tempdir().unwrap();
        let target = install.path().join("app");
        let lock = lock_installation(&target).unwrap();
        assert!(lock_installation(&target).is_err());
        drop(lock);
        assert!(lock_installation(&target).is_ok());
    }

    #[test]
    fn only_an_update_folder_beside_the_executable_is_removed() {
        let install = tempfile::tempdir().unwrap();
        let executable = install.path().join("app");
        for (folder, staging) in [
            (".server-status-update-test123", true),
            ("profile", false),
            ("profile/.server-status-update-test", false),
        ] {
            let folder = install.path().join(folder);
            assert_eq!(is_update_staging(&folder, &executable), staging);
        }
    }
}
