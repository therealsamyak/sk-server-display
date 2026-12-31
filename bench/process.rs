use std::{
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result};

const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// A child process that stops when it drops.
pub(super) struct Process {
    pub(super) child: Child,
    program: String,
}

impl Process {
    pub(super) fn spawn(command: &mut Command) -> Result<Self> {
        let program = command.get_program().to_string_lossy().into_owned();
        let child = command
            .stdin(Stdio::null())
            .spawn()
            .with_context(|| format!("could not start {program}"))?;
        Ok(Self { child, program })
    }

    pub(super) fn wait_for(&mut self, timeout: Duration) -> Result<Option<ExitStatus>> {
        let start = Instant::now();
        loop {
            let status = self.child.try_wait()?;
            if status.is_some() || start.elapsed() >= timeout {
                return Ok(status);
            }
            thread::sleep(POLL_INTERVAL.min(timeout.saturating_sub(start.elapsed())));
        }
    }

    fn stop(&mut self) -> Result<()> {
        if self.child.try_wait()?.is_some() {
            return Ok(());
        }
        request_stop(&mut self.child)?;
        if self.wait_for(Duration::from_secs(5))?.is_none() {
            self.child.kill()?;
            self.child.wait()?;
        }
        Ok(())
    }
}

#[cfg(unix)]
fn request_stop(child: &mut Child) -> Result<()> {
    use rustix::process::{Pid, Signal, kill_process};

    // Keep children in the terminal's process group so Ctrl-C reaches them too.
    match kill_process(Pid::from_child(child), Signal::TERM) {
        Ok(()) | Err(rustix::io::Errno::SRCH) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Windows has no signal that asks a GUI process to exit.
#[cfg(windows)]
fn request_stop(child: &mut Child) -> Result<()> {
    Ok(child.kill()?)
}

impl Drop for Process {
    fn drop(&mut self) {
        if let Err(error) = self.stop() {
            eprintln!("could not stop {}: {error}", self.program);
        }
    }
}
