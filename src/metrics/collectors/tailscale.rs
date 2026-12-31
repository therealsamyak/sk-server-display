//! Tailnet devices from `tailscale status --json`. The app only reads the status.

use std::{
    collections::{BTreeMap, HashMap},
    io::{Read as _, Seek as _},
    process::{Command, Stdio},
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use anyhow::{Context as _, bail};
use serde::Deserialize;
use time::OffsetDateTime;

use crate::metrics::model::TailnetDevice;

/// The tailnet feed and the host cards poll at the same time, so they share one
/// run of the command.
const STATUS_REUSE: Duration = Duration::from_secs(2);

/// Tag that Tailscale gives to each Mullvad VPN server. With the Mullvad add-on,
/// the status lists hundreds of these servers as peers.
const MULLVAD_EXIT_NODE_TAG: &str = "tag:mullvad-exit-node";

/// Time and result of a run.
type StatusRun = (Instant, Result<Vec<TailnetDevice>, String>);

/// Last run of each command.
static LAST_RUNS: Mutex<BTreeMap<String, StatusRun>> = Mutex::new(BTreeMap::new());

/// One device of the tailnet.
#[derive(Clone, Debug, PartialEq)]
pub struct TailnetHost {
    /// Tailscale command name or path.
    pub command: String,
    /// The first label of the MagicDNS name, such as `server`.
    pub name: String,
}

impl TailnetHost {
    pub fn read_device(&self) -> anyhow::Result<TailnetDevice> {
        self.read_device_within(STATUS_REUSE)
    }

    pub fn read_device_within(&self, max_age: Duration) -> anyhow::Result<TailnetDevice> {
        read_devices_within(&self.command, max_age)?
            .into_iter()
            .find(|device| device.name.eq_ignore_ascii_case(&self.name))
            .with_context(|| format!("{} is not in the tailnet", self.name))
    }
}

pub fn read_tailnet_devices(command: &str) -> anyhow::Result<Vec<TailnetDevice>> {
    read_devices_within(command, STATUS_REUSE)
}

/// Runs the command, or uses a result again that is newer than `max_age`.
fn read_devices_within(command: &str, max_age: Duration) -> anyhow::Result<Vec<TailnetDevice>> {
    // The lock stays held while the command runs, so feeds that poll at the same
    // time wait for one run and then share its result.
    let mut runs = LAST_RUNS.lock().unwrap_or_else(PoisonError::into_inner);
    let recent = runs.get(command).filter(|(at, _)| at.elapsed() < max_age);
    let result = if let Some((_, result)) = recent {
        result.clone()
    } else {
        let result = read_tailscale_status(command)
            .map(tailnet_devices)
            .map_err(|error| format!("{error:#}"));
        runs.insert(command.into(), (Instant::now(), result.clone()));
        result
    };
    result.map_err(anyhow::Error::msg)
}

#[derive(Deserialize)]
struct TailscaleStatus {
    #[serde(rename = "Self")]
    this_machine: TailscalePeer,
    #[serde(rename = "Peer")]
    peers: Option<HashMap<String, TailscalePeer>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct TailscalePeer {
    host_name: String,
    #[serde(rename = "DNSName", default)]
    dns_name: String,
    #[serde(rename = "OS", default)]
    os: String,
    #[serde(default)]
    online: bool,
    #[serde(default, with = "time::serde::rfc3339::option")]
    last_seen: Option<OffsetDateTime>,
    tags: Option<Vec<String>>,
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
                child.kill().ok();
                child.wait().ok();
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
fn tailnet_devices(status: TailscaleStatus) -> Vec<TailnetDevice> {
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
        .filter(|peer| {
            let mut tags = peer.tags.iter().flatten();
            !tags.any(|tag| tag == MULLVAD_EXIT_NODE_TAG)
        })
        .map(|peer| device(peer, false))
        .collect();
    devices.sort_by(|a, b| b.online.cmp(&a.online).then(a.name.cmp(&b.name)));
    devices.insert(0, device(status.this_machine, true));
    devices
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::{
        FeedData, HostDetail,
        collectors::{
            MetricsServer,
            glances::{GlancesSource, GlancesState},
        },
    };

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
            kill_process(pid, Signal::KILL).ok();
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
    fn orders_devices_and_leaves_out_mullvad_servers() {
        let status = serde_json::from_str(
            r#"{
              "Self": {"HostName": "Laptop", "DNSName": "laptop.example.ts.net.", "OS": "windows", "Online": true},
              "Peer": {
                "a": {"HostName": "Old Tablet", "DNSName": "old-tablet.example.ts.net.", "OS": "android",
                      "Online": false, "LastSeen": "2026-11-21T16:11:41.1Z"},
                "b": {"HostName": "Server", "DNSName": "server.example.ts.net.", "OS": "linux",
                      "Online": true, "LastSeen": "0001-01-01T00:00:00Z", "Tags": ["tag:server"]},
                "c": {"HostName": "Phone", "DNSName": "phone.example.ts.net.", "OS": "ios",
                      "Online": true, "Tags": null},
                "d": {"HostName": "Desk", "DNSName": "", "OS": "darwin", "Online": true},
                "e": {"HostName": "us-lax-wg-402", "DNSName": "us-lax-wg-402.mullvad.ts.net.",
                      "OS": "", "Online": true, "Tags": ["tag:mullvad-exit-node"]}
              }
            }"#,
        );
        let devices = tailnet_devices(status.unwrap());
        let shown: Vec<_> = devices
            .iter()
            .map(|device| {
                let last_seen = device.last_seen.is_some();
                (
                    device.name.as_str(),
                    device.os.as_str(),
                    device.online,
                    last_seen,
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("laptop", "Windows", true, false),
                ("Desk", "macOS", true, false),
                ("phone", "iOS", true, false),
                ("server", "Linux", true, false),
                ("old-tablet", "Android", false, true),
            ]
        );
        assert!(devices[0].is_self);

        let alone = serde_json::from_str(r#"{"Self":{"HostName":"only"},"Peer":null}"#);
        assert_eq!(tailnet_devices(alone.unwrap()).len(), 1);
    }

    #[test]
    fn feeds_share_one_run_and_find_their_device() {
        let command = "server-status-display-missing-tailscale".to_owned();
        let host = |name: &str| TailnetHost {
            command: command.clone(),
            name: name.into(),
        };
        // The command does not exist, so only the shared result can answer.
        assert!(read_tailnet_devices(&command).is_err());
        let device = TailnetDevice {
            name: "server".into(),
            os: "Linux".into(),
            online: true,
            is_self: false,
            last_seen: None,
        };
        let run = (Instant::now(), Ok(vec![device.clone()]));
        LAST_RUNS.lock().unwrap().insert(command.clone(), run);
        assert_eq!(read_tailnet_devices(&command).unwrap()[0], device);
        assert_eq!(host("SERVER").read_device().unwrap(), device);
        assert!(host("missing").read_device().is_err());

        let glances = GlancesSource {
            server: MetricsServer {
                // Port 9 on the loopback address refuses the connection.
                base_url: "http://127.0.0.1:9".into(),
                direct: true,
                timeout: Duration::from_secs(1),
            },
            fallback: Some(host("server")),
        };
        let read = glances.read_host(&mut GlancesState::default(), HostDetail::Summary);
        let Ok(FeedData::HostPresence(presence)) = read else {
            panic!("expected the Tailscale presence of the host");
        };
        assert_eq!(presence.device, device);
        assert!(
            presence
                .metrics_error
                .unwrap()
                .starts_with("Glances request failed: cpu")
        );
    }
}
