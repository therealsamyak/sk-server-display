//! Verify a release binary and replace a portable executable after it exits.

use std::{
    env,
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write as _},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context as _, ensure};
use sha2::{Digest as _, Sha256};

use super::status_release::ReleaseUpdate;
#[cfg(not(target_os = "linux"))]
use super::status_reload::status_startup_args;

const WORKER_ARG: &str = "--status-update-worker";
const STAGE_PREFIX: &str = ".server-status-update-";
const STAGED_BINARY: &str = "pending-build";
#[cfg(windows)]
const WORKER_BINARY: &str = "update-worker.exe";
#[cfg(not(windows))]
const WORKER_BINARY: &str = "update-worker";
const BACKUP_BINARY: &str = "previous-build";
const WORKER_READY: &str = "worker-ready";
const WORKER_ERROR: &str = "worker-error";
const UPDATE_COMMIT: u8 = 1;
const READY_MARKER: &str = "first-frame";
const ACCEPTED_MARKER: &str = "update-accepted";
pub(super) const UPDATE_ERROR: &str = "STATUS_DISPLAY_UPDATE_ERROR";
pub(super) const CLEANUP_DIR: &str = "STATUS_DISPLAY_UPDATE_CLEANUP";

/// A verified build and a worker holding its installation lock.
pub(crate) struct PreparedAppUpdate(Option<PendingUpdate>);

struct PendingUpdate {
    folder: tempfile::TempDir,
    child: Child,
    signal: ChildStdin,
}

/// Download and verify the release without changing the installed binary.
pub(crate) fn prepare_app_update(update: &ReleaseUpdate) -> anyhow::Result<PreparedAppUpdate> {
    #[cfg(target_os = "linux")]
    if fs::read_to_string("/proc/self/cgroup").is_ok_and(|groups| runs_as_systemd_service(&groups))
    {
        anyhow::bail!(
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
    let response = update.download_release_asset()?;
    copy_verified_build(
        response.into_body().into_reader(),
        &staged,
        &update.sha256,
        update.size,
    )?;
    fs::set_permissions(&staged, fs::metadata(&executable)?.permissions())?;

    let worker = folder.path().join(WORKER_BINARY);
    fs::copy(&executable, &worker).context("Could not prepare the update worker.")?;
    let mut command = Command::new(worker);
    #[cfg(target_os = "linux")]
    let args = env::args_os().skip(1);
    #[cfg(not(target_os = "linux"))]
    let args = status_startup_args().1.skip(1);
    command
        .arg(WORKER_ARG)
        .arg(&executable)
        .args(args)
        .stdin(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let mut child = command
        .spawn()
        .context("Could not start the update worker.")?;
    let prepared = child
        .stdin
        .take()
        .context("Could not open the update worker's exit signal.")
        .and_then(|signal| wait_for_worker(&mut child, folder.path()).map(|()| signal));
    match prepared {
        Ok(signal) => Ok(PreparedAppUpdate(Some(PendingUpdate {
            folder,
            child,
            signal,
        }))),
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            Err(error)
        }
    }
}

#[cfg(target_os = "linux")]
fn runs_as_systemd_service(groups: &str) -> bool {
    groups.lines().any(|line| {
        let mut fields = line.splitn(3, ':');
        let hierarchy = fields.next();
        let controllers = fields.next();
        let Some(path) = fields.next() else {
            return false;
        };
        if (hierarchy, controllers) != (Some("0"), Some("")) && controllers != Some("name=systemd")
        {
            return false;
        }
        path.rsplit('/')
            .find(|component| component.ends_with(".service") || component.ends_with(".scope"))
            .is_some_and(|unit| unit.ends_with(".service"))
    })
}

fn wait_for_worker(child: &mut Child, staging: &Path) -> anyhow::Result<()> {
    let ready = staging.join(WORKER_READY);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = child.try_wait()? {
            if let Ok(error) = fs::read_to_string(staging.join(WORKER_ERROR)) {
                anyhow::bail!("{error}");
            }
            anyhow::bail!("The update worker stopped before it was ready ({status}).");
        }
        if ready.is_file() {
            return Ok(());
        }
        ensure!(
            Instant::now() < deadline,
            "The update worker did not get ready within 5 seconds."
        );
        thread::sleep(Duration::from_millis(25));
    }
}

impl PreparedAppUpdate {
    /// Commit the update and return the signal to hold until application shutdown.
    pub(crate) fn start_update_worker(mut self) -> anyhow::Result<ChildStdin> {
        let pending = self.0.as_mut().expect("prepared update owns its worker");
        pending
            .signal
            .write_all(&[UPDATE_COMMIT])
            .context("The worker stopped before the update could start.")?;
        let PendingUpdate { folder, signal, .. } =
            self.0.take().expect("prepared update owns its worker");
        let _ = folder.keep();
        Ok(signal)
    }
}

impl Drop for PreparedAppUpdate {
    fn drop(&mut self) {
        if let Some(PendingUpdate {
            folder,
            mut child,
            signal,
        }) = self.0.take()
        {
            // The worker exits when the signal closes. Wait here, so the
            // folder is gone even if the app is quitting.
            drop(signal);
            let _ = child.wait();
            drop(folder);
        }
    }
}

fn copy_verified_build(
    source: impl Read,
    destination: &Path,
    expected: &str,
    expected_size: u64,
) -> anyhow::Result<()> {
    let mut source = source.take(expected_size + 1);
    let mut header = [0; 4];
    source
        .read_exact(&mut header)
        .context("Could not read the update executable.")?;
    #[cfg(target_os = "windows")]
    let executable = header.starts_with(b"MZ");
    #[cfg(target_os = "linux")]
    let executable = header == *b"\x7fELF";
    #[cfg(target_os = "macos")]
    let executable = matches!(
        u32::from_be_bytes(header),
        0xfeedfacf | 0xcffaedfe | 0xcafebabe | 0xcafebabf
    );
    ensure!(
        executable,
        "Select a status display executable for this operating system."
    );
    let mut file = File::create_new(destination)?;
    let mut sha256 = Sha256::new();
    sha256.update(header);
    file.write_all(&header)?;
    let mut size = header.len() as u64;
    let mut buffer = vec![0; 128 * 1024];
    loop {
        let count = source.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        let bytes = &buffer[..count];
        sha256.update(bytes);
        size += count as u64;
        file.write_all(bytes)?;
    }
    ensure!(
        size == expected_size,
        "The download does not match the release file size."
    );
    let actual = format!("{:x}", sha256.finalize());
    ensure!(
        actual.eq_ignore_ascii_case(expected),
        "The download does not match the release SHA-256 checksum."
    );
    file.sync_all()?;
    Ok(())
}

/// Run the staged update worker before starting GPUI.
pub(crate) fn handle_app_update_worker() -> Option<anyhow::Result<()>> {
    let mut args = env::args_os().skip(1);
    if args.next().as_deref() != Some(OsStr::new(WORKER_ARG)) {
        return None;
    }
    Some((|| {
        let target = PathBuf::from(
            args.next()
                .context("Update worker needs an install path.")?,
        );
        let worker = env::current_exe()?.canonicalize()?;
        let args: Vec<_> = args.collect();
        let staging = worker
            .parent()
            .context("Update worker needs a staging folder.")?;
        ensure!(
            is_update_staging(staging, &target)
                && worker.file_name() == Some(OsStr::new(WORKER_BINARY)),
            "Invalid update staging folder."
        );
        let _install_lock = lock_installation(&target).inspect_err(|error| {
            let _ = fs::write(staging.join(WORKER_ERROR), format!("{error:#}"));
        })?;
        File::create_new(staging.join(WORKER_READY))?;
        let mut input = io::stdin().lock();
        let mut commit = [0];
        if input.read(&mut commit)? == 0 || commit != [UPDATE_COMMIT] {
            return Ok(());
        }
        // The GPUI process owns the writing end until shutdown.
        io::copy(&mut input, &mut io::sink())?;
        let launch = |error: Option<&str>| -> io::Result<Child> {
            let mut command = Command::new(&target);
            command.args(&args);
            command.env_remove(UPDATE_ERROR);
            if let Some(error) = error {
                command.env(UPDATE_ERROR, error);
            }
            command.env(CLEANUP_DIR, staging);
            command.spawn()
        };
        let report_error = |message: String| launch(Some(&message)).context(message).map(drop);
        let backup = staging.join(BACKUP_BINARY);
        let install = fs::copy(&target, &backup)
            .and_then(|_| replace_executable(&staging.join(STAGED_BINARY), &target));
        if let Err(error) = install {
            return report_error(format!("Could not install the update. {error}"));
        }
        let Err(error) = launch(None)
            .map_err(anyhow::Error::from)
            .and_then(|child| wait_for_update_window(child, staging))
        else {
            return Ok(());
        };
        replace_executable(&backup, &target).with_context(|| {
            format!(
                "Could not restore the previous build at {}",
                backup.display()
            )
        })?;
        report_error(format!(
            "The update could not start. The previous build was restored. {error}"
        ))
    })())
}

fn wait_for_update_window(mut child: Child, staging: &Path) -> anyhow::Result<()> {
    let ready = staging.join(READY_MARKER);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if ready.is_file() {
            if let Err(error) = File::create_new(staging.join(ACCEPTED_MARKER)) {
                eprintln!("Could not record acceptance of the updated window: {error}");
            }
            // Keep accepting completion from builds that only watch for removal.
            if let Err(error) = fs::remove_file(&ready)
                && error.kind() != io::ErrorKind::NotFound
            {
                eprintln!("Could not remove the first frame marker: {error}");
            }
            return Ok(());
        }
        if let Some(status) = child.try_wait()? {
            anyhow::bail!("The updated build exited before its first window ({status}).");
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            child.wait()?;
            anyhow::bail!("The updated build did not open a window within 30 seconds.");
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn lock_installation(target: &Path) -> anyhow::Result<File> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(target.with_file_name(".server-status-update.lock"))?;
    lock.try_lock()
        .context("Another status display update is in progress.")?;
    Ok(lock)
}

fn replace_executable(from: &Path, target: &Path) -> io::Result<()> {
    #[cfg(windows)]
    for _ in 0..40 {
        match fs::rename(from, target) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                thread::sleep(Duration::from_millis(100));
            }
            Err(error) => return Err(error),
        }
    }
    fs::rename(from, target)
}

fn is_update_staging(folder: &Path, target: &Path) -> bool {
    folder.is_absolute()
        && folder.parent() == target.parent()
        && folder
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| {
                name.strip_prefix(STAGE_PREFIX).is_some_and(|suffix| {
                    !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
                })
            })
}

/// Acknowledge the restarted window and return any update failure to show.
pub(crate) fn finish_app_update() -> Option<String> {
    use std::sync::atomic::{AtomicBool, Ordering};

    static FINISHED: AtomicBool = AtomicBool::new(false);
    if FINISHED.swap(true, Ordering::Relaxed) {
        return None;
    }
    let folder = PathBuf::from(env::var_os(CLEANUP_DIR)?);
    let executable = env::current_exe()
        .and_then(|path| path.canonicalize())
        .ok()?;
    if !is_update_staging(&folder, &executable) {
        return None;
    }
    let error = env::var(UPDATE_ERROR).ok();
    let ready = folder.join(READY_MARKER);
    let updated = error.is_none();
    if updated && let Err(error) = fs::write(&ready, []) {
        log::warn!("Could not signal the update worker: {error}");
        return None;
    }
    thread::spawn(move || {
        if updated {
            let accepted = folder.join(ACCEPTED_MARKER);
            let deadline = Instant::now() + Duration::from_secs(35);
            while !accepted.is_file() && ready.exists() {
                if Instant::now() >= deadline {
                    log::warn!("The update worker did not acknowledge the new window.");
                    return;
                }
                thread::sleep(Duration::from_millis(100));
            }
        }
        for _ in 0..50 {
            for file in [
                STAGED_BINARY,
                BACKUP_BINARY,
                WORKER_BINARY,
                WORKER_READY,
                READY_MARKER,
                ACCEPTED_MARKER,
            ] {
                let _ = fs::remove_file(folder.join(file));
            }
            match fs::remove_dir(&folder) {
                Ok(()) => return,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return,
                Err(_) => thread::sleep(Duration::from_millis(100)),
            }
        }
        log::warn!("Could not remove the temporary update folder.");
    });
    error
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_exact_update_bytes_before_use() {
        let directory = tempfile::tempdir().unwrap();
        #[cfg(target_os = "windows")]
        let content = b"MZ\0\0test update bytes";
        #[cfg(target_os = "linux")]
        let content = b"\x7fELFtest update bytes";
        #[cfg(target_os = "macos")]
        let content = b"\xfe\xed\xfa\xcftest update bytes";
        let destination = directory.path().join("verified");
        let sha256 = format!("{:x}", Sha256::digest(content));
        copy_verified_build(
            content.as_slice(),
            &destination,
            &sha256,
            content.len() as u64,
        )
        .unwrap();
        assert_eq!(fs::read(&destination).unwrap(), content);
        let incorrect = directory.path().join("incorrect");
        assert!(
            copy_verified_build(
                content.as_slice(),
                &incorrect,
                &"0".repeat(64),
                content.len() as u64
            )
            .is_err()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn systemd_services_are_told_apart_from_desktop_scopes() {
        for (groups, service) in [
            ("0::/system.slice/example.service", true),
            ("0::/system.slice/example.service/worker", true),
            (
                "0::/user.slice/user-1000.slice/user@1000.service/app.slice/display.service",
                true,
            ),
            (
                "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-display.scope",
                false,
            ),
            ("0::/user.slice/user-1000.slice/session-2.scope", false),
            (
                "4:memory:/other.service\n1:name=systemd:/system.slice/example.service",
                true,
            ),
            (
                "4:memory:/other.service\n1:name=systemd:/user.slice/session-2.scope",
                false,
            ),
            ("0::/", false),
        ] {
            assert_eq!(runs_as_systemd_service(groups), service, "{groups}");
        }
    }

    #[test]
    fn scopes_cleanup_to_an_update_folder_beside_the_executable() {
        let directory = tempfile::tempdir().unwrap();
        let executable = directory.path().join("app");
        assert!(is_update_staging(
            &directory.path().join(".server-status-update-test123"),
            &executable
        ));
        assert!(!is_update_staging(
            &directory.path().join("profile"),
            &executable
        ));
        assert!(!is_update_staging(
            &directory.path().join("profile/.server-status-update-test"),
            &executable
        ));
    }
}
