//! Verify a release binary and replace a portable executable after it exits.
//!
//! The replacement needs a process that outlives the dashboard. That worker is a
//! copy of the installed build in a staging folder beside it, so it is also the
//! backup: if the new build shows no window, the worker moves itself back.

use std::{
    env,
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Read, Seek as _, Write as _},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context as _, bail, ensure};
use sha2::{Digest as _, Sha256};

use super::release::ReleaseUpdate;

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
pub(super) const UPDATE_ERROR: &str = "STATUS_DISPLAY_UPDATE_ERROR";
pub(super) const CLEANUP_DIR: &str = "STATUS_DISPLAY_UPDATE_CLEANUP";

/// A verified build beside the installed one. Dropping it removes the build.
pub(crate) struct PreparedAppUpdate {
    folder: tempfile::TempDir,
    executable: PathBuf,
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
    Ok(PreparedAppUpdate { folder, executable })
}

impl PreparedAppUpdate {
    /// Start the worker, which installs the build when the returned signal closes.
    /// Hold the signal until the application exits.
    pub(crate) fn start_update_worker(self) -> anyhow::Result<ChildStdin> {
        let mut command = Command::new(self.folder.path().join(PREVIOUS_BINARY));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut worker = command
            .arg(WORKER_ARG)
            .arg(&self.executable)
            .args(env::args_os().skip(1))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("Could not start the update worker.")?;
        let signal = worker
            .stdin
            .take()
            .context("Could not open the update worker's exit signal.")?;
        let mut output = worker
            .stdout
            .take()
            .context("Could not open the output of the update worker.")?;
        // The dashboard must not quit for a worker that the system stopped.
        if output.read_exact(&mut [0]).is_err() {
            let status = worker.wait()?;
            bail!("The update worker stopped before it was ready ({status}).");
        }
        // The worker uses the folder now, and the new build removes it.
        let _folder = self.folder.keep();
        Ok(signal)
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
        .filter_map(|path| {
            path.rsplit('/')
                .find(|unit| unit.ends_with(".service") || unit.ends_with(".scope"))
        })
        .any(|unit| {
            let autostart = unit.starts_with("app-") && unit.ends_with("@autostart.service");
            unit.ends_with(".service") && !autostart
        })
}

fn save_verified_build(
    source: impl Read,
    destination: &Path,
    expected_sha256: &str,
    expected_size: u64,
) -> anyhow::Result<()> {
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
    // The dashboard waits for this byte, and holds the input open until it exits.
    io::stdout().write_all(b"\n")?;
    io::copy(&mut io::stdin().lock(), &mut io::sink())?;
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
    replace_executable(&worker, target).with_context(|| {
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
        if fs::remove_file(staging.join(READY_MARKER)).is_ok() {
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
        && name.is_some_and(|name| name.starts_with(STAGE_PREFIX))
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
        // The worker removes the marker and then exits. Windows keeps its file until then.
        while ready.exists() || fs::remove_dir_all(&folder).is_err() {
            if Instant::now() > deadline {
                log::warn!("Could not remove the temporary update folder.");
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
    });
    error
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_only_a_build_with_the_expected_bytes() {
        let folder = tempfile::tempdir().unwrap();
        let build = b"test update bytes";
        let sha256 = format!("{:x}", Sha256::digest(build));
        let wrong = "0".repeat(64);
        for (name, sha256, size, verified) in [
            ("verified", &sha256, 17, true),
            ("wrong digest", &wrong, 17, false),
            ("too long", &sha256, 16, false),
            ("too short", &sha256, 18, false),
        ] {
            let path = folder.path().join(name);
            let saved = save_verified_build(build.as_slice(), &path, sha256, size);
            assert_eq!(saved.is_ok(), verified, "{name}");
        }
        assert_eq!(fs::read(folder.path().join("verified")).unwrap(), build);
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
