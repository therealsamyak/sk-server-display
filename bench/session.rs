use std::{
    env, fs,
    io::{BufRead as _, BufReader},
    os::unix::fs::{FileTypeExt as _, PermissionsExt as _},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, ensure};
use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal};

use super::process::Process;

const SESSION_TIMEOUT: Duration = Duration::from_secs(10);
const SOCKET: &str = "status-bench";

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
    pub(super) fn start(width: Option<u32>, height: Option<u32>) -> Result<Self> {
        let (width, height) = (width.unwrap_or(1920), height.unwrap_or(1080));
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
            .env("XDG_RUNTIME_DIR", runtime.path())
            // KWin cannot always tell that Spectacle may take screenshots.
            .env("KWIN_SCREENSHOT_NO_PERMISSION_CHECKS", "1");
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
