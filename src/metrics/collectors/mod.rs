pub(crate) mod glances;
pub(crate) mod kuma;
pub(crate) mod local;
pub(crate) mod scrutiny;
pub(crate) mod tailscale;

use std::{sync::LazyLock, time::Duration};

use anyhow::Context as _;
use serde::de::DeserializeOwned;

use crate::config::MetricsUrl;

/// One metrics server from the configuration.
#[derive(Clone, Debug, PartialEq)]
pub struct MetricsServer {
    pub base_url: MetricsUrl,
    /// `direct_metrics_http`: use no proxy and refuse redirects.
    pub direct: bool,
    pub timeout: Duration,
}

impl MetricsServer {
    /// Reads JSON from `path`. `describe` makes the error text from the problem.
    fn get_json<T: DeserializeOwned>(
        &self,
        path: &str,
        describe: impl Fn(&str) -> String,
    ) -> anyhow::Result<T> {
        // One agent for all polls, so that connections stay open between them.
        static AGENT: LazyLock<ureq::Agent> = LazyLock::new(ureq::Agent::new_with_defaults);
        let request = AGENT
            .get(format!("{}{path}", self.base_url))
            .config()
            .timeout_global(Some(self.timeout));
        let request = if self.direct {
            request.proxy(None).max_redirects(0)
        } else {
            request
        };
        let failed = || describe("request failed");
        let mut response = request.build().call().with_context(failed)?;
        let status = response.status();
        if status.is_redirection() {
            return Err(ureq::Error::StatusCode(status.as_u16())).with_context(failed);
        }
        let reply = response.body_mut().read_json();
        reply.with_context(|| describe("response is not valid"))
    }
}

/// Loopback, VPN, container and virtual machine interfaces. The status display
/// shows the traffic of a physical interface. macOS names its tunnels `utun`
/// (Tailscale too), and its Apple wireless links `awdl` and `llw`.
fn is_virtual_network_interface(name: &str) -> bool {
    const PREFIXES: [&str; 11] = [
        "lo",
        "br-",
        "veth",
        "virbr",
        "vEthernet",
        "utun",
        "awdl",
        "llw",
        "anpi",
        "gif",
        "stf",
    ];
    const PARTS: [&str; 6] = [
        "loopback",
        "tailscale",
        "docker",
        "virtualbox",
        "vmware",
        "wsl",
    ];
    let lower = name.to_lowercase();
    PREFIXES.iter().any(|prefix| name.starts_with(prefix))
        || PARTS.iter().any(|part| lower.contains(part))
}

#[test]
fn detects_virtual_network_interfaces() {
    for name in [
        "lo",
        "tailscale0",
        "docker0",
        "br-1a2b",
        "vethab12",
        "vEthernet (Default Switch)",
        "Ethernet (WSL)",
        "utun4",
        "awdl0",
        "llw0",
    ] {
        assert!(is_virtual_network_interface(name), "{name}");
    }
    for name in ["eth0", "enp5s0", "wlan0", "Ethernet", "Wi-Fi", "en0"] {
        assert!(!is_virtual_network_interface(name), "{name}");
    }
}
