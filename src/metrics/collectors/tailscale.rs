//! Tailscale collectors: tailnet devices from `tailscale status --json`.
//!
//! The collector only reads status. It runs the local Tailscale command
//! line tool and changes nothing.

use std::{
    collections::HashMap,
    io::{Read as _, Seek as _},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::{Context as _, bail};
use serde::Deserialize;
use time::OffsetDateTime;

use crate::metrics::{feed_spec::TAILNET_POLL_INTERVAL, model::TailnetDevice};

/// Time that one `tailscale status --json` result stays valid for other
/// feeds. The tailnet feed and the host cards poll at the same time, so they
/// share one command run instead of one run each.
const TAILSCALE_STATUS_REUSE: Duration = Duration::from_secs(2);

/// Age limit of a Tailscale result for the presence of a Glances host that
/// does not answer. It is the tailnet poll interval, so this fallback shares
/// the tailnet feed's runs. It still runs the command when no result is fresh.
const TAILSCALE_PRESENCE_MAX_AGE: Duration = TAILNET_POLL_INTERVAL;

/// Tag that Tailscale gives to each Mullvad VPN server. With the Mullvad add-on,
/// the status lists hundreds of these servers as peers.
const MULLVAD_EXIT_NODE_TAG: &str = "tag:mullvad-exit-node";

/// Last `tailscale status --json` result: the time of the run and the devices
/// or the error text.
type TailscaleStatusResult = (Instant, Result<Arc<Vec<TailnetDevice>>, String>);

/// Shared reader of `tailscale status --json` for all Tailscale feeds.
#[derive(Clone, Debug)]
pub struct TailscaleStatusReader {
    /// Command name or path, such as `tailscale`.
    command: String,
    last: Arc<Mutex<Option<TailscaleStatusResult>>>,
}

impl TailscaleStatusReader {
    pub fn new(command: String) -> Self {
        Self {
            command,
            last: Arc::default(),
        }
    }

    pub fn runs_same_command(&self, other: &Self) -> bool {
        self.command == other.command
    }

    /// Whether both readers share one command run.
    #[cfg(test)]
    pub fn shares_runs_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.last, &other.last)
    }

    /// Test reader with a fresh result that holds these devices.
    #[cfg(test)]
    pub fn tailscale_reader_with_devices(devices: Vec<TailnetDevice>) -> Self {
        let reader = Self::new("tailscale".into());
        *reader.last.lock().unwrap() = Some((Instant::now(), Ok(Arc::new(devices))));
        reader
    }

    /// Reads tailnet devices. This call blocks; run it on a background thread.
    pub fn fetch_tailnet_devices(&self) -> anyhow::Result<Vec<TailnetDevice>> {
        Ok(self
            .read_tailnet_devices(TAILSCALE_STATUS_REUSE)?
            .as_ref()
            .clone())
    }

    fn read_tailnet_device(&self, name: &str, max_age: Duration) -> anyhow::Result<TailnetDevice> {
        self.read_tailnet_devices(max_age)?
            .iter()
            .find(|device| device.name.eq_ignore_ascii_case(name))
            .cloned()
            .with_context(|| format!("{name} is not in the tailnet"))
    }

    /// Reads tailnet devices. A result newer than `max_age` is used again.
    /// This call blocks; run it on a background thread.
    fn read_tailnet_devices(&self, max_age: Duration) -> anyhow::Result<Arc<Vec<TailnetDevice>>> {
        // The lock stays held while the command runs, so feeds that poll at
        // the same time wait for one run and then share its result.
        let mut last = self
            .last
            .lock()
            .map_err(|_| anyhow::anyhow!("Tailscale status lock is poisoned"))?;
        if let Some((read_at, result)) = last.as_ref()
            && read_at.elapsed() < max_age
        {
            return result.clone().map_err(anyhow::Error::msg);
        }
        let result = read_tailscale_status(&self.command)
            .map(|status| Arc::new(tailnet_devices(status)))
            .map_err(|error| format!("{error:#}"));
        *last = Some((Instant::now(), result.clone()));
        result.map_err(anyhow::Error::msg)
    }
}

#[derive(Deserialize)]
pub(crate) struct TailscaleStatus {
    #[serde(rename = "Self")]
    pub this_machine: TailscalePeer,
    #[serde(rename = "Peer")]
    pub peers: Option<HashMap<String, TailscalePeer>>,
}

#[derive(Deserialize)]
pub(crate) struct TailscalePeer {
    #[serde(rename = "HostName")]
    pub host_name: String,
    #[serde(rename = "DNSName", default)]
    pub dns_name: String,
    #[serde(rename = "OS", default)]
    pub os: String,
    #[serde(rename = "Online", default)]
    pub online: bool,
    #[serde(rename = "LastSeen", default, with = "time::serde::rfc3339::option")]
    pub last_seen: Option<OffsetDateTime>,
    #[serde(rename = "Tags", default)]
    pub tags: Option<Vec<String>>,
}

impl TailscalePeer {
    fn is_mullvad_exit_node(&self) -> bool {
        self.tags
            .iter()
            .flatten()
            .any(|tag| tag == MULLVAD_EXIT_NODE_TAG)
    }
}

/// Tailnet host collector: one device from `tailscale status --json`, for a
/// host card without a metrics server.
#[derive(Clone, Debug)]
pub struct TailnetHostCollector {
    pub reader: TailscaleStatusReader,
    /// Device name: the first label of its MagicDNS name, such as `server`.
    pub name: String,
}

impl TailnetHostCollector {
    pub fn reads_same_device(&self, other: &Self) -> bool {
        self.name == other.name && self.reader.runs_same_command(&other.reader)
    }

    /// Reads the device. This call blocks; run it on a background thread.
    pub fn fetch_tailnet_host(&self) -> anyhow::Result<TailnetDevice> {
        self.reader
            .read_tailnet_device(&self.name, TAILSCALE_STATUS_REUSE)
    }

    /// Reads Glances fallback presence, which accepts an older result. This call blocks.
    pub fn fetch_fallback_presence(&self) -> anyhow::Result<TailnetDevice> {
        self.reader
            .read_tailnet_device(&self.name, TAILSCALE_PRESENCE_MAX_AGE)
    }
}

fn read_tailscale_status(command_name: &str) -> anyhow::Result<TailscaleStatus> {
    let mut command = Command::new(command_name);
    command.args(["status", "--json"]);
    #[cfg(target_os = "macos")]
    command.env("TAILSCALE_BE_CLI", "1");
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt as _;
        // CREATE_NO_WINDOW: do not flash a console window on each poll.
        command.creation_flags(0x0800_0000);
    }
    run_status_command(&mut command, Duration::from_secs(5))
}

fn run_status_command(command: &mut Command, timeout: Duration) -> anyhow::Result<TailscaleStatus> {
    let command_name = command.get_program().to_string_lossy().into_owned();
    // Anonymous files keep large tailnets from filling a pipe while we wait.
    let mut stdout = tempfile::tempfile()?;
    let mut stderr = tempfile::tempfile()?;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(stdout.try_clone()?)
        .stderr(stderr.try_clone()?)
        .spawn()
        .with_context(|| format!("cannot run `{command_name} status --json`"))?;
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < timeout => {
                std::thread::sleep(Duration::from_millis(20))
            }
            result => {
                let _ = child.kill();
                let _ = child.wait();
                result?;
                bail!("Tailscale status timed out after {timeout:?}");
            }
        }
    };
    if !status.success() {
        stderr.rewind()?;
        // The limit can cut a character in half, so decode lossily.
        let mut message = Vec::new();
        stderr.take(4096).read_to_end(&mut message)?;
        bail!(
            "`{command_name} status --json` failed: {}",
            String::from_utf8_lossy(&message).trim()
        );
    }
    stdout.rewind()?;
    serde_json::from_reader(std::io::BufReader::new(stdout)).context(
        "Tailscale status is not valid JSON. Check that `tailscale.command` runs the Tailscale CLI",
    )
}

/// Converts Tailscale status to devices: this machine first, then online
/// devices, then offline devices, each group by name. Mullvad VPN servers are
/// not devices of the user, so they are left out.
pub(crate) fn tailnet_devices(status: TailscaleStatus) -> Vec<TailnetDevice> {
    let device = |peer: TailscalePeer, is_self: bool| {
        let name = peer
            .dns_name
            .split('.')
            .next()
            .filter(|label| !label.is_empty())
            .unwrap_or(&peer.host_name)
            .to_string();
        let os = match peer.os.to_ascii_lowercase().as_str() {
            "android" => "Android".into(),
            "ios" => "iOS".into(),
            "ipados" => "iPadOS".into(),
            "macos" | "darwin" => "macOS".into(),
            "windows" => "Windows".into(),
            "linux" => "Linux".into(),
            _ => peer.os,
        };
        TailnetDevice {
            name,
            os,
            online: is_self || peer.online,
            is_self,
            // Tailscale reports year 1 for devices that are online now.
            last_seen: peer.last_seen.filter(|at| at.year() > 1),
        }
    };
    let mut devices: Vec<TailnetDevice> = status
        .peers
        .unwrap_or_default()
        .into_values()
        .filter(|peer| !peer.is_mullvad_exit_node())
        .map(|peer| device(peer, false))
        .collect();
    devices.sort_by(|a, b| b.online.cmp(&a.online).then(a.name.cmp(&b.name)));
    devices.insert(0, device(status.this_machine, true));
    devices
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn stalled_status_command_is_terminated() {
        use rustix::process::{Pid, Signal, kill_process, test_kill_process};

        let directory = tempfile::tempdir().unwrap();
        let pid_file = directory.path().join("pid");
        // `exec` keeps the recorded process ID and leaves no grandchild.
        let mut command = Command::new("sh");
        command
            .args(["-c", r#"echo $$ > "$1"; exec sleep 30"#, "sh"])
            .arg(&pid_file);
        let started = Instant::now();
        // Long enough for a busy host to record the process ID.
        let error = run_status_command(&mut command, Duration::from_secs(2))
            .err()
            .unwrap();
        let elapsed = started.elapsed();
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        let pid = Pid::from_raw(pid.trim().parse().unwrap()).unwrap();
        // The signal test also succeeds for an exited child that was not reaped.
        let remains = test_kill_process(pid).is_ok();
        if remains {
            let _ = kill_process(pid, Signal::KILL);
        }
        assert!(!remains, "the status command was not killed and reaped");
        assert!(elapsed < Duration::from_secs(20), "waited {elapsed:?}");
        assert!(error.to_string().contains("timed out"));
    }

    /// Windows has no process signals, so this checks only the end of the wait.
    #[cfg(windows)]
    #[test]
    fn stalled_status_command_is_terminated() {
        let mut command = Command::new("ping");
        command.args(["-n", "30", "127.0.0.1"]);
        let started = Instant::now();
        let error = run_status_command(&mut command, Duration::from_secs(1))
            .err()
            .unwrap();
        let elapsed = started.elapsed();
        assert!(elapsed < Duration::from_secs(20), "waited {elapsed:?}");
        assert!(error.to_string().contains("timed out"));
    }

    #[test]
    fn failed_status_command_reports_output_cut_inside_a_character() {
        // The last character of the message straddles the 4096-byte limit.
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("message"), format!("{:04095}é", 0)).unwrap();
        let (shell, option, script) = if cfg!(windows) {
            ("cmd", "/c", "type message 1>&2 & exit 1")
        } else {
            ("sh", "-c", "cat message >&2; exit 1")
        };
        let mut command = Command::new(shell);
        command.args([option, script]).current_dir(folder.path());
        let error = run_status_command(&mut command, Duration::from_secs(10))
            .err()
            .unwrap();
        let text = error.to_string();
        assert!(text.contains("status --json` failed: 000"), "{text}");
        assert!(text.ends_with('\u{fffd}'), "{text}");
    }

    #[test]
    fn accepts_empty_tailnet() {
        let status = serde_json::from_str(r#"{"Self":{"HostName":"only"},"Peer":null}"#).unwrap();
        assert_eq!(tailnet_devices(status).len(), 1);
    }

    #[test]
    fn leaves_out_mullvad_servers_and_keeps_own_exit_nodes() {
        let status = serde_json::from_str(
            r#"{
              "Self": {"HostName": "laptop"},
              "Peer": {
                "a": {"HostName": "us-lax-wg-402", "DNSName": "us-lax-wg-402.mullvad.ts.net.",
                      "OS": "", "Online": true, "ExitNodeOption": true,
                      "Tags": ["tag:mullvad-exit-node"]},
                "b": {"HostName": "own-exit", "Online": true, "ExitNodeOption": true,
                      "Tags": ["tag:server"]},
                "c": {"HostName": "phone", "Online": true, "Tags": null}
              }
            }"#,
        )
        .unwrap();
        let devices = tailnet_devices(status);
        let names: Vec<_> = devices.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["laptop", "own-exit", "phone"]);
    }

    #[test]
    fn orders_devices_and_formats_operating_systems() {
        let status: TailscaleStatus = serde_json::from_str(
            r#"{
              "Self": {"HostName": "Laptop", "DNSName": "laptop.example.ts.net.", "OS": "windows", "Online": true},
              "Peer": {
                "a": {"HostName": "Old Tablet", "DNSName": "old-tablet.example.ts.net.", "OS": "android",
                      "Online": false, "LastSeen": "2026-11-21T16:11:41.1Z"},
                "b": {"HostName": "Server", "DNSName": "server.example.ts.net.", "OS": "linux",
                      "Online": true, "Active": true, "CurAddr": "192.0.2.10:41641", "Relay": "lax",
                      "LastSeen": "0001-01-01T00:00:00Z"},
                "c": {"HostName": "Phone", "DNSName": "phone.example.ts.net.", "OS": "ios",
                      "Online": true, "Active": true, "CurAddr": "", "Relay": "lax"},
                "d": {"HostName": "Desk", "DNSName": "", "OS": "darwin", "Online": true}
              }
            }"#,
        )
        .unwrap();
        let devices = tailnet_devices(status);
        let names: Vec<_> = devices.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["laptop", "Desk", "phone", "server", "old-tablet"]);
        let systems: Vec<_> = devices.iter().map(|d| d.os.as_str()).collect();
        assert_eq!(systems, ["Windows", "macOS", "iOS", "Linux", "Android"]);
        assert!(devices[0].is_self);
        assert_eq!(
            devices.iter().map(|d| d.online).collect::<Vec<_>>(),
            [true, true, true, true, false]
        );
        assert_eq!(devices[3].last_seen, None);
        assert!(devices[4].last_seen.is_some());
        let reader = TailscaleStatusReader::tailscale_reader_with_devices(devices);
        let find = |name| reader.read_tailnet_device(name, Duration::MAX);
        let found = find("SERVER").unwrap();
        assert_eq!(found.name, "server");
        assert!(find("missing").is_err());
    }

    #[test]
    fn tailscale_reader_shares_one_result() {
        // A missing command fails. The second read gets the same error from
        // the shared result instead of a second run.
        let reader = TailscaleStatusReader::new("server-status-display-missing-tailscale".into());
        let first = reader
            .read_tailnet_devices(TAILSCALE_STATUS_REUSE)
            .unwrap_err()
            .to_string();
        let read_at = reader.last.lock().unwrap().as_ref().map(|(at, _)| *at);
        let second = reader
            .read_tailnet_devices(TAILSCALE_STATUS_REUSE)
            .unwrap_err()
            .to_string();
        assert_eq!(first, second);
        assert_eq!(
            reader.last.lock().unwrap().as_ref().map(|(at, _)| *at),
            read_at
        );
    }
}
