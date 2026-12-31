use std::{
    io::Read as _,
    os::unix::process::CommandExt as _,
    process::{Command, ExitStatus, Stdio},
    time::Duration,
};

use anyhow::{Context as _, Result, anyhow, ensure};
use rustix::process::{Pid, Signal, kill_process_group};

/// Runs a display helper, and gives its output if it succeeds.
pub(super) fn run_display_helper(program: &str, args: &[&str]) -> Result<Vec<u8>> {
    let (status, output) = run_helper(program, args, Duration::from_secs(10))?;
    ensure!(status.success(), "{program} failed with {status}");
    Ok(output)
}

/// Runs a helper program, and gives its exit status and output.
///
/// It runs in its own process group. If the group still has the output open at the deadline,
/// the whole group is killed, so one hung helper never stalls later commands.
pub(in crate::platform) fn run_helper(
    program: &str,
    args: &[&str],
    timeout: Duration,
) -> Result<(ExitStatus, Vec<u8>)> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .with_context(|| format!("could not start {program}"))?;
    let group = Pid::from_child(&child);
    let mut stdout = child.stdout.take().context("the helper has no output")?;
    let (sender, output) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        sender.send(stdout.read_to_end(&mut bytes).map(|_| bytes))
    });
    let output = output.recv_timeout(timeout);
    if output.is_err() {
        // This fails if every process of the group has ended.
        kill_process_group(group, Signal::KILL).ok();
    }
    let status = child.wait()?;
    let output = output.map_err(|_| anyhow!("{program} did not finish"))?;
    Ok((status, output?))
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{run_display_helper, run_helper};

    #[test]
    fn helper_returns_its_output_or_its_failed_status() {
        let output = run_display_helper("sh", &["-c", "echo one display"]).unwrap();
        assert_eq!(output, b"one display\n");
        let error = run_display_helper("sh", &["-c", "exit 3"]).unwrap_err();
        assert!(error.to_string().contains("failed"), "{error:#}");
    }

    #[test]
    fn hung_helper_is_stopped_with_its_children() {
        let folder = tempfile::tempdir().unwrap();
        let pid_file = folder.path().join("pid");
        // The shell of the second script exits at once, but its child keeps the output open.
        let child = format!("sleep 30 & echo $! > '{}'", pid_file.display());
        for script in ["sleep 30", &child] {
            let started = Instant::now();
            let error = run_helper("sh", &["-c", script], Duration::from_millis(300)).unwrap_err();
            assert!(error.to_string().contains("did not finish"), "{error:#}");
            assert!(started.elapsed() < Duration::from_secs(5));
        }
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        // A killed child can remain a zombie until its new parent reaps it.
        let runs = || {
            let ps = ["-o", "state=", "-p", pid.trim()];
            let output = std::process::Command::new("ps").args(ps).output().unwrap();
            !matches!(output.stdout.trim_ascii(), b"" | [b'Z', ..])
        };
        let started = Instant::now();
        while runs() {
            assert!(started.elapsed() < Duration::from_secs(2), "the child runs");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
