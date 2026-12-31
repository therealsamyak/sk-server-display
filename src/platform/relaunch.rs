//! Hands over to another process of the app, which continues after this one exits.
//! The other process first says that it is ready, so after a failure this one stays.

use std::{
    env,
    ffi::{OsStr, OsString},
    io::{self, BufRead as _, BufReader, Read as _, Write as _},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

use super::update::{CLEANUP_DIR, UPDATE_ERROR};

const RELOAD_ARG: &str = "--status-display-reload";
const COMMIT: u8 = 1;
const READY_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Deserialize, Serialize)]
enum Reply {
    Ready,
    Invalid(String),
}

/// Separates the internal reload marker from the original command line.
pub(crate) fn startup_args() -> (bool, impl Iterator<Item = OsString>) {
    let mut args = env::args_os().peekable();
    let program = args.next();
    let reloading = args.next_if_eq(OsStr::new(RELOAD_ARG)).is_some();
    (reloading, program.into_iter().chain(args))
}

/// Starts the installed app again, which also takes a new build and environment.
pub(crate) fn start_reload() -> Result<ChildStdin> {
    let executable = env::current_exe().context("Could not locate the status display.")?;
    let (signal, process) = start_successor(
        Command::new(executable)
            .arg(RELOAD_ARG)
            .args(startup_args().1.skip(1))
            .env_remove(UPDATE_ERROR)
            .env_remove(CLEANUP_DIR),
    )?;
    reap_successor(process);
    Ok(signal)
}

/// Starts a process, and waits until it can take over. It ends if the returned
/// signal closes without [`commit_successor`].
pub(super) fn start_successor(command: &mut Command) -> Result<(ChildStdin, Child)> {
    let mut process = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .context("Could not start the replacement process.")?;
    let prepared = (|| {
        let signal = process
            .stdin
            .take()
            .context("No exit signal from the replacement.")?;
        let output = process
            .stdout
            .take()
            .context("No output from the replacement.")?;
        match read_reply(output)? {
            Reply::Ready => Ok(signal),
            Reply::Invalid(error) => bail!("{error}"),
        }
    })();
    match prepared {
        Ok(signal) => Ok((signal, process)),
        Err(error) => {
            stop_successor(&mut process);
            Err(error)
        }
    }
}

pub(super) fn stop_successor(process: &mut Child) {
    if let Err(error) = process.kill() {
        log::debug!("Could not stop the replacement process: {error}");
    }
    collect_successor(process);
}

pub(super) fn reap_successor(mut process: Child) {
    // A canceled handoff can end while the current dashboard is still running.
    thread::spawn(move || collect_successor(&mut process));
}

fn collect_successor(process: &mut Child) {
    if let Err(error) = process.wait() {
        log::debug!("Could not collect the replacement process: {error}");
    }
}

fn read_reply(output: ChildStdout) -> Result<Reply> {
    let (sender, receiver) = mpsc::sync_channel(1);
    thread::Builder::new().spawn(move || {
        let result = (|| {
            let mut reply = String::new();
            BufReader::new(output.take(16 * 1024)).read_line(&mut reply)?;
            Ok::<_, anyhow::Error>(serde_json::from_str(&reply)?)
        })();
        if let Err(error) = sender.send(result) {
            log::debug!("Replacement response was no longer needed: {error}");
        }
    })?;
    receiver
        .recv_timeout(READY_TIMEOUT)
        .context("The replacement process did not report that it was ready.")?
        .context("The replacement process stopped before it was ready.")
}

/// Lets the process continue after this one exits. Hold the signal until then.
pub(crate) fn commit_successor(mut signal: ChildStdin) -> Result<ChildStdin> {
    signal
        .write_all(&[COMMIT])
        .context("The replacement process stopped.")?;
    Ok(signal)
}

/// Tells the old process that this one is ready, and waits until it exits.
/// Returns `false` if the old one does not hand over.
pub(crate) fn wait_for_predecessor() -> Result<bool> {
    send_reply(&Reply::Ready)?;
    let mut input = io::stdin().lock();
    let mut commit = [0];
    if input.read(&mut commit)? == 0 || commit != [COMMIT] {
        return Ok(false);
    }
    io::copy(&mut input, &mut io::sink())?;
    Ok(true)
}

pub(crate) fn report_start_error(error: &anyhow::Error) {
    if let Err(error) = send_reply(&Reply::Invalid(format!("{error:#}"))) {
        log::debug!("Could not report a replacement error: {error:#}");
    }
}

fn send_reply(reply: &Reply) -> Result<()> {
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, reply)?;
    output.write_all(b"\n")?;
    output.flush()?;
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_successor_continues_only_after_its_commit() {
        let folder = tempfile::tempdir().unwrap();
        let run = |name: &str, script: &str| {
            let mut command = Command::new("sh");
            let script = format!("{script}; test -n \"$(cat)\" && touch {name}; touch {name}-end");
            command.args(["-c", &script]).current_dir(folder.path());
            start_successor(&mut command).map(|(signal, process)| {
                reap_successor(process);
                signal
            })
        };
        let exists = |name: &str| folder.path().join(name).exists();
        let wait_for = |name: &str| {
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while !exists(name) && std::time::Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            assert!(exists(name), "{name}");
        };
        let committed = commit_successor(run("new", "printf '\"Ready\"\n'").unwrap()).unwrap();
        assert!(!exists("new"), "this process still runs");
        drop(committed);
        wait_for("new");

        drop(run("canceled", "printf '\"Ready\"\n'").unwrap());
        wait_for("canceled-end");
        assert!(!exists("canceled"));

        let error = run("busy", "printf '{\"Invalid\":\"busy\"}\n'; exit 1").unwrap_err();
        assert_eq!(error.to_string(), "busy");
        let error = run("broken", "exit 3").unwrap_err();
        assert!(
            error.to_string().contains("stopped before it was ready"),
            "{error}"
        );
    }
}
