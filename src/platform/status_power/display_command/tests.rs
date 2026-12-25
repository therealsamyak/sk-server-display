use std::time::{Duration, Instant};

use super::{run_display_helper, run_display_power_command};

#[test]
fn display_helper_returns_its_output() {
    let output = run_display_helper(
        "sh",
        &["-c", "echo one display"],
        true,
        Duration::from_secs(5),
    )
    .unwrap();
    assert_eq!(output, b"one display\n");
}

#[test]
fn display_helper_reports_a_failed_status() {
    let error =
        run_display_helper("sh", &["-c", "exit 3"], true, Duration::from_secs(5)).unwrap_err();
    assert!(error.to_string().contains("failed"), "{error:#}");
}

#[test]
fn display_power_command_checks_the_exit_status() {
    run_display_power_command("sh", &["-c", "exit 0"]).unwrap();
    let error = run_display_power_command("sh", &["-c", "exit 3"]).unwrap_err();
    assert!(error.to_string().contains("failed"), "{error:#}");
}

#[test]
fn hung_display_helper_is_stopped_at_the_deadline() {
    let started = Instant::now();
    let error = run_display_helper("sleep", &["30"], true, Duration::from_millis(200)).unwrap_err();
    assert!(error.to_string().contains("did not finish"), "{error:#}");
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn helper_children_that_keep_the_pipe_open_are_stopped() {
    // The shell exits at once, but its background `sleep` keeps stdout open.
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    let script = format!("sleep 30 & echo $! > '{}'", pid_file.display());
    let started = Instant::now();
    let error =
        run_display_helper("sh", &["-c", &script], true, Duration::from_millis(300)).unwrap_err();
    assert!(error.to_string().contains("did not finish"), "{error:#}");
    assert!(started.elapsed() < Duration::from_secs(5));
    let pid: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let pid = rustix::process::Pid::from_raw(pid).unwrap();
    let pid_arg = pid.as_raw_nonzero().to_string();
    let stopped = (0..100).any(|_| {
        if rustix::process::test_kill_process(pid) == Err(rustix::io::Errno::SRCH) {
            return true;
        }
        // The reparented child can remain a zombie until its adopter reaps it.
        let status = std::process::Command::new("ps")
            .args(["-o", "state=", "-p", &pid_arg])
            .output()
            .unwrap();
        if status.status.success()
            && String::from_utf8_lossy(&status.stdout)
                .trim()
                .starts_with('Z')
        {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
        false
    });
    assert!(stopped, "the helper's child is still running");
}
