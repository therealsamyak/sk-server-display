//! Relaunch the dashboard with its original arguments after shutdown.

#[cfg(target_os = "linux")]
use std::os::unix::process::CommandExt as _;
use std::{
    env,
    ffi::{OsStr, OsString},
    io::{self, BufRead as _, BufReader, Read as _, Write as _},
    process::{ChildStdin, ChildStdout, Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

use anyhow::{Context as _, bail};
use serde::{Deserialize, Serialize};

use super::status_update::{CLEANUP_DIR, UPDATE_ERROR};

const RELOAD_ARG: &str = "--status-display-reload";
const RELOAD_COMMIT: u8 = 1;
const RELOAD_PROFILE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Deserialize, Serialize)]
enum ReloadProfile {
    Ready,
    Invalid(String),
}

fn split_reload_args() -> (bool, impl Iterator<Item = OsString>) {
    let mut args = env::args_os().skip(1).peekable();
    let reloading = args.next_if_eq(OsStr::new(RELOAD_ARG)).is_some();
    (reloading, args)
}

/// Original launch arguments without the internal reload marker or argv[0].
pub(crate) fn status_launch_args() -> impl Iterator<Item = OsString> {
    split_reload_args().1
}

/// Return the original argv and whether the process was started by Reload App.
pub(crate) fn status_startup_args() -> (bool, impl Iterator<Item = OsString>) {
    let (reloading, args) = split_reload_args();
    (reloading, env::args_os().take(1).chain(args))
}

/// Report a profile error to the still-running dashboard.
pub(crate) fn reject_reload_profile(error: &anyhow::Error) -> anyhow::Result<()> {
    send_reload_profile(&ReloadProfile::Invalid(format!("{error:#}")))
}

/// Wait for a committed reload and the old process's shutdown.
pub(crate) fn await_reload_commit() -> anyhow::Result<bool> {
    send_reload_profile(&ReloadProfile::Ready)?;
    let mut input = io::stdin().lock();
    let mut commit = [0];
    if input.read(&mut commit)? == 0 || commit != [RELOAD_COMMIT] {
        return Ok(false);
    }
    io::copy(&mut input, &mut io::sink())?;
    Ok(true)
}

fn send_reload_profile(profile: &ReloadProfile) -> anyhow::Result<()> {
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, profile)?;
    output.write_all(b"\n")?;
    output.flush()?;
    Ok(())
}

/// A reload whose profile passed startup validation.
pub(crate) struct PreparedAppReload {
    #[cfg(target_os = "linux")]
    command: Command,
    #[cfg(not(target_os = "linux"))]
    signal: ChildStdin,
}

impl PreparedAppReload {
    /// Restart the dashboard, or return a signal to hold through shutdown.
    pub(crate) fn commit_app_reload(mut self) -> anyhow::Result<ChildStdin> {
        #[cfg(target_os = "linux")]
        {
            // Keep a supervising service's main PID alive across the reload.
            Err(self.command.exec()).context("Could not restart the status display.")
        }
        #[cfg(not(target_os = "linux"))]
        {
            self.signal
                .write_all(&[RELOAD_COMMIT])
                .context("The replacement process stopped before reload.")?;
            Ok(self.signal)
        }
    }
}

/// Start a dashboard process and wait until it has loaded its profile.
pub(crate) fn start_app_reload() -> anyhow::Result<PreparedAppReload> {
    let executable = env::current_exe().context("Could not locate the status display.")?;
    let mut child = Command::new(&executable)
        .arg(RELOAD_ARG)
        .args(status_launch_args())
        .env_remove(UPDATE_ERROR)
        .env_remove(CLEANUP_DIR)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .context("Could not start the status display.")?;
    let result = (|| {
        let signal = child
            .stdin
            .take()
            .context("Could not open the reload exit signal.")?;
        let output = child
            .stdout
            .take()
            .context("Could not open the reload profile response.")?;
        wait_for_reload_profile(output)?;
        Ok::<_, anyhow::Error>(signal)
    })();
    if result.is_err() {
        if let Err(error) = child.kill() {
            log::debug!("could not stop the replacement process: {error}");
        }
        if let Err(error) = child.wait() {
            log::debug!("could not collect the replacement process: {error}");
        }
    }
    let signal = result?;
    #[cfg(target_os = "linux")]
    {
        drop(signal);
        let status = child
            .wait()
            .context("Could not collect the profile check.")?;
        anyhow::ensure!(
            status.success(),
            "The reload profile check did not exit successfully."
        );
        let mut command = Command::new(executable);
        command
            .args(status_launch_args())
            .env_remove(UPDATE_ERROR)
            .env_remove(CLEANUP_DIR);
        Ok(PreparedAppReload { command })
    }
    #[cfg(not(target_os = "linux"))]
    Ok(PreparedAppReload { signal })
}

fn wait_for_reload_profile(output: ChildStdout) -> anyhow::Result<()> {
    let (sender, receiver) = mpsc::sync_channel(1);
    thread::Builder::new().spawn(move || {
        let result = (|| {
            let mut reply = String::new();
            BufReader::new(output.take(16 * 1024)).read_line(&mut reply)?;
            Ok::<_, anyhow::Error>(serde_json::from_str::<ReloadProfile>(&reply)?)
        })();
        if let Err(error) = sender.send(result) {
            log::debug!("reload profile response was no longer needed: {error}");
        }
    })?;
    let profile = receiver
        .recv_timeout(RELOAD_PROFILE_TIMEOUT)
        .context("The replacement process did not report its profile.")?
        .context("The replacement process did not return a valid profile response.")?;
    match profile {
        ReloadProfile::Ready => Ok(()),
        ReloadProfile::Invalid(error) => bail!("{error}"),
    }
}
