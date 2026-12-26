use std::{
    env, fs,
    io::{BufRead as _, BufReader},
    os::unix::fs::{FileTypeExt as _, PermissionsExt as _},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, ensure};
use rustix::process::{Pid, PidfdFlags, Signal, kill_process, pidfd_open, pidfd_send_signal};

const POLL_INTERVAL: Duration = Duration::from_millis(20);
const SESSION_TIMEOUT: Duration = Duration::from_secs(10);
const SOCKET: &str = "status-bench";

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
        // Keep children in the terminal's process group so Ctrl-C reaches them too.
        match kill_process(Pid::from_child(&self.child), Signal::TERM) {
            Ok(()) | Err(rustix::io::Errno::SRCH) => {}
            Err(error) => return Err(error.into()),
        }
        if self.wait_for(Duration::from_secs(5))?.is_none() {
            self.child.kill()?;
            self.child.wait()?;
        }
        Ok(())
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if let Err(error) = self.stop() {
            eprintln!("could not stop {}: {error}", self.program);
        }
    }
}

struct PrivateBus {
    daemon: Process,
    address: String,
}

impl PrivateBus {
    fn start() -> Result<Self> {
        let mut daemon = Process::spawn(
            Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address=1"])
                .stdout(Stdio::piped()),
        )?;
        let stdout = daemon.child.stdout.take().context("missing D-Bus stdout")?;
        let (sender, receiver) = mpsc::sync_channel(1);
        thread::spawn(move || {
            let mut address = String::new();
            let result = BufReader::new(stdout)
                .read_line(&mut address)
                .map(|_| address);
            if sender.send(result).is_err() {
                eprintln!("D-Bus startup was interrupted");
            }
        });
        let address = receiver
            .recv_timeout(SESSION_TIMEOUT)
            .context("waiting for a private D-Bus address")??;
        let address = address.trim().to_owned();
        ensure!(
            !address.is_empty(),
            "private D-Bus did not report an address"
        );
        Ok(Self { daemon, address })
    }
}

impl Drop for PrivateBus {
    fn drop(&mut self) {
        // Helpers activated by D-Bus can outlive KWin and the bus daemon.
        let bus_variable = format!("DBUS_SESSION_BUS_ADDRESS={}", self.address);
        let daemon_pid = self.daemon.child.id().to_string();
        let Ok(entries) = fs::read_dir("/proc") else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(pid) = name
                .to_str()
                .and_then(|name| name.parse().ok())
                .and_then(Pid::from_raw)
            else {
                continue;
            };
            if name == daemon_pid.as_str() {
                continue;
            }
            let Ok(handle) = pidfd_open(pid, PidfdFlags::empty()) else {
                continue;
            };
            let Ok(env) = fs::read(entry.path().join("environ")) else {
                continue;
            };
            if env
                .split(|byte| *byte == 0)
                .any(|part| part == bus_variable.as_bytes())
                && let Err(error) = pidfd_send_signal(handle, Signal::TERM)
                && error != rustix::io::Errno::SRCH
            {
                eprintln!("could not stop private D-Bus helper {pid}: {error}");
            }
        }
    }
}

pub(super) struct Session {
    // Fields drop in order so the compositor stops before its private bus.
    kwin: Process,
    bus: PrivateBus,
    runtime: tempfile::TempDir,
}

impl Session {
    pub(super) fn start(width: u32, height: u32) -> Result<Self> {
        let runtime = env::var_os("XDG_RUNTIME_DIR").context("XDG_RUNTIME_DIR is unset")?;
        let runtime = tempfile::Builder::new()
            .prefix("status-bench-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(runtime)?;
        let bus = PrivateBus::start()?;
        let mut command = Command::new("kwin_wayland");
        command
            .args([
                "--virtual",
                "--no-lockscreen",
                "--socket",
                SOCKET,
                "--width",
            ])
            .arg(width.to_string())
            .arg("--height")
            .arg(height.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .env_remove("DISPLAY")
            .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
            .env("XDG_RUNTIME_DIR", runtime.path());
        let kwin = Process::spawn(&mut command)?;
        let mut session = Self { kwin, bus, runtime };
        let socket = session.runtime.path().join(SOCKET);
        let deadline = Instant::now() + SESSION_TIMEOUT;
        while Instant::now() < deadline {
            if let Some(status) = session.kwin.child.try_wait()? {
                anyhow::bail!("nested KWin exited with {status}");
            }
            if socket
                .metadata()
                .is_ok_and(|meta| meta.file_type().is_socket())
            {
                thread::sleep(Duration::from_secs(1));
                return Ok(session);
            }
            thread::sleep(Duration::from_millis(100));
        }
        anyhow::bail!("nested KWin did not open its Wayland socket");
    }

    pub(super) fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut command = Command::new(program);
        command
            .env_remove("DISPLAY")
            .env("DBUS_SESSION_BUS_ADDRESS", &self.bus.address)
            .env("XDG_RUNTIME_DIR", self.runtime.path())
            .env("WAYLAND_DISPLAY", SOCKET)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    pub(super) fn screenshot(&self, out: &Path, key: &str) -> Result<()> {
        let staging = tempfile::tempdir_in(out)?;
        let image = staging.path().join("screenshot.png");
        let mut command = self.command("spectacle");
        command.args(["-b", "-n", "-f", "-o"]).arg(&image);
        let mut process = Process::spawn(&mut command)?;
        let status = process
            .wait_for(Duration::from_secs(30))?
            .context("spectacle timed out")?;
        ensure!(status.success(), "spectacle failed with {status}");
        fs::rename(image, out.join(format!("{key}-steady.png")))
            .context("could not publish the benchmark screenshot")
    }
}
