use std::time::Duration;

/// Waits for the power helper to exit successfully.
pub(super) fn run_display_power_command(program: &str, args: &[&str]) -> anyhow::Result<()> {
    run_display_helper(program, args, false, DISPLAY_HELPER_TIMEOUT).map(drop)
}

/// Returns the query helper's standard output after a successful exit.
#[cfg(target_os = "linux")]
pub(super) fn run_display_query_command(program: &str, args: &[&str]) -> anyhow::Result<Vec<u8>> {
    run_display_helper(program, args, true, DISPLAY_HELPER_TIMEOUT)
}

const DISPLAY_HELPER_TIMEOUT: Duration = Duration::from_secs(10);

/// Runs a helper program with a deadline and requires its success.
fn run_display_helper(
    program: &str,
    args: &[&str],
    capture: bool,
    timeout: Duration,
) -> anyhow::Result<Vec<u8>> {
    let (status, output) = run_helper_with_deadline(program, args, capture, timeout)?;
    anyhow::ensure!(status.success(), "{program} failed with {status}");
    Ok(output)
}

/// Runs a helper program with a deadline. Returns its exit status and, with
/// `capture`, its standard output.
///
/// The helper runs in its own process group. When it does not finish in time,
/// or a process that it started keeps its output open, the whole group is
/// killed and the helper is reaped. One hung helper then never stalls later
/// display commands, and no reader thread or pipe stays behind.
pub(in crate::platform) fn run_helper_with_deadline(
    program: &str,
    args: &[&str],
    capture: bool,
    timeout: Duration,
) -> anyhow::Result<(std::process::ExitStatus, Vec<u8>)> {
    use anyhow::{Context as _, bail};
    use rustix::process::{Pid, Signal, kill_process_group};
    use std::{
        io::Read as _,
        os::unix::process::CommandExt as _,
        process::{Command, Stdio},
        time::Instant,
    };

    /// Wait for the output reader after the group is killed.
    const READER_CLEANUP: Duration = Duration::from_millis(500);
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(if capture {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .with_context(|| format!("could not start {program}"))?;
    let group = Pid::from_child(&child);
    let stop_group = || {
        // The group is gone once every process in it has exited.
        if let Err(error) = kill_process_group(group, Signal::KILL)
            && error != rustix::io::Errno::SRCH
        {
            log::debug!("could not stop {program}: {error}");
        }
    };
    // Read the output on another thread, so a full pipe never blocks the helper.
    let (output_sender, output) = std::sync::mpsc::channel();
    if let Some(mut stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let read = stdout.read_to_end(&mut bytes).map(|_| bytes);
            // The caller stops listening after the deadline.
            output_sender.send(read).ok();
        });
    }
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child
            .try_wait()
            .with_context(|| format!("could not wait for {program}"))?
        {
            break status;
        }
        if Instant::now() >= deadline {
            stop_group();
            if let Err(error) = child.wait() {
                log::debug!("could not reap {program}: {error}");
            }
            // The pipe closes with the group, so the reader ends.
            output.recv_timeout(READER_CLEANUP).ok();
            bail!("{program} did not finish");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    if !capture {
        return Ok((status, Vec::new()));
    }
    // A process that the helper started can keep the pipe open after the
    // helper exits. Wait for the output only until the deadline.
    let read = match output.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(read) => read,
        Err(_) => {
            stop_group();
            output.recv_timeout(READER_CLEANUP).ok();
            bail!("{program} did not finish");
        }
    };
    let output = read.with_context(|| format!("could not read the output of {program}"))?;
    Ok((status, output))
}

#[cfg(test)]
mod tests;
