//! Status display configuration: which hosts and services to read.
//!
//! The file is TOML. It stays on the display machine and never goes into
//! Git, because it names private hosts. See `config.example.toml`.

use std::{
    collections::HashSet,
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context as _, ensure};
use serde::{Deserialize, Serialize};
use ureq::http::Uri;

use crate::{
    metrics::agent_usage::{T3UsageConfig, UsageCollector, UsageProxyConfig},
    metrics::collector::StatusCollector,
    metrics::collectors::glances::GlancesCollector,
    metrics::collectors::kuma::KumaCollector,
    metrics::collectors::local::LocalCollector,
    metrics::collectors::scrutiny::ScrutinyCollector,
    metrics::collectors::tailscale::{TailnetHostCollector, TailscaleStatusReader},
};

/// Poll interval of host metrics from this machine and from Glances.
pub const HOST_POLL_INTERVAL: Duration = Duration::from_secs(2);
/// Poll interval of Tailscale device status.
pub const TAILNET_POLL_INTERVAL: Duration = Duration::from_secs(10);
/// Poll interval of Uptime Kuma. Kuma heartbeats arrive about once a minute.
pub const SERVICE_POLL_INTERVAL: Duration = Duration::from_secs(30);
/// Poll interval of Scrutiny. Scrutiny collects SMART data about once an hour.
pub const DISK_POLL_INTERVAL: Duration = Duration::from_secs(300);
/// Poll interval of coding agent usage.
pub const USAGE_POLL_INTERVAL: Duration = Duration::from_secs(60);

/// Status display configuration file contents.
#[derive(Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct StatusConfig {
    /// Folder with one wallpaper file for each status style, named after
    /// the style, such as `cyrene-bow.png`. JPEG and PNG files work. A
    /// relative path starts from the folder of the configuration file.
    /// If omitted, the preset gallery stays hidden.
    pub preset_wallpapers: Option<PathBuf>,
    pub clock_format: ClockFormat,
    pub temperature_unit: TemperatureUnit,
    /// Connect directly to metrics URLs with no proxy or redirects.
    pub direct_metrics_http: bool,
    pub(crate) usage_proxy: Option<UsageProxyConfig>,
    pub(crate) usage_t3: Option<T3UsageConfig>,
    /// Host cards, in column order. Empty: one card for this machine.
    #[serde(rename = "host")]
    pub hosts: Vec<HostConfig>,
    pub uptime_kuma: Option<KumaConfig>,
    pub scrutiny: Option<ScrutinyConfig>,
    pub tailscale: TailscaleConfig,
}

impl StatusConfig {
    /// Checks whether the host and service feeds can keep their current readings.
    pub(crate) fn has_same_status_feeds(&self, other: &Self) -> bool {
        self.hosts == other.hosts
            && self.uptime_kuma == other.uptime_kuma
            && self.scrutiny == other.scrutiny
            && self.tailscale == other.tailscale
            && self.usage_proxy == other.usage_proxy
            && self.usage_t3 == other.usage_t3
            && self.direct_metrics_http == other.direct_metrics_http
    }
}

/// How the app writes the time of day.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
pub enum ClockFormat {
    #[default]
    #[serde(rename = "24h")]
    Hours24,
    #[serde(rename = "12h")]
    Hours12,
}

/// Unit of the temperatures on screen. Readings stay in Celsius.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum TemperatureUnit {
    #[default]
    Celsius,
    Fahrenheit,
}

/// One named host card with an explicit data source.
#[derive(Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "source", rename_all = "kebab-case", deny_unknown_fields)]
pub enum HostConfig {
    Local {
        name: String,
    },
    Glances {
        name: String,
        url: String,
        fallback_device: Option<String>,
        /// Show the in-app btop window for this host.
        #[serde(default)]
        show_btop: bool,
    },
    Tailscale {
        name: String,
        device: String,
    },
}

/// Uptime Kuma public status page.
#[derive(Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct KumaConfig {
    /// Uptime Kuma URL, such as `http://server.example.ts.net:3001`.
    pub url: String,
    /// Status page slug.
    pub status_page: String,
}

/// Scrutiny web server.
#[derive(Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ScrutinyConfig {
    /// Scrutiny URL, such as `http://server.example.ts.net:8080`.
    pub url: String,
    /// Glances URL of the computer with the disks, for used space.
    pub glances_url: Option<String>,
    /// Drives to join to one shared size.
    #[serde(default, alias = "raid1", skip_serializing_if = "Vec::is_empty")]
    pub raid: Vec<RaidConfig>,
}

/// Drives in one RAID array.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RaidConfig {
    /// RAID level: 0, 1, 4, 5, 6 or 10.
    #[serde(default = "default_raid_level")]
    pub level: u8,
    /// Name in configuration errors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Device names in Scrutiny, such as `sda`.
    pub devices: Vec<String>,
}

fn default_raid_level() -> u8 {
    1
}

/// Tailscale device list.
#[derive(Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct TailscaleConfig {
    pub show_devices: bool,
    /// Tailscale command name or path.
    pub command: String,
}

impl Default for TailscaleConfig {
    fn default() -> Self {
        Self {
            show_devices: false,
            command: "tailscale".into(),
        }
    }
}

/// Default configuration file path, such as
/// `%APPDATA%\server-status-display\config.toml` on Windows.
pub fn default_status_config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("server-status-display").join("config.toml"))
}

/// Slideshow state file: favorites, slideshows, and the style on screen.
/// The app writes it next to the configuration file, such as
/// `%APPDATA%\server-status-display\status-display-state.toml`.
pub fn status_state_path(explicit_config: Option<&Path>) -> Option<PathBuf> {
    let config = match explicit_config {
        Some(path) => path.to_path_buf(),
        None => default_status_config_path()?,
    };
    Some(config.with_file_name("status-display-state.toml"))
}

/// Reads the configuration. A missing default file gives the default
/// configuration: one local host card.
pub fn load_status_config(explicit: Option<&Path>) -> anyhow::Result<StatusConfig> {
    StatusConfigFile::new(explicit.map(Path::to_path_buf)).read_status_config()
}

/// Tracks the selected profile and whether refresh requires it to exist.
#[derive(Clone, Debug)]
pub(crate) struct StatusConfigFile {
    path: Option<PathBuf>,
    explicit: bool,
    loaded: bool,
}

impl StatusConfigFile {
    /// Resolves the explicit profile or the platform's default config path.
    pub(crate) fn new(explicit: Option<PathBuf>) -> Self {
        Self {
            explicit: explicit.is_some(),
            path: explicit.or_else(default_status_config_path),
            loaded: false,
        }
    }

    /// Reuse the original config path with the startup requirement.
    #[cfg(target_os = "linux")]
    pub(crate) fn config_for_reload(mut self) -> Self {
        self.loaded = false;
        self
    }

    fn read_status_config(&mut self) -> anyhow::Result<StatusConfig> {
        let Some(path) = self.path.as_deref() else {
            return Ok(StatusConfig::default());
        };
        let text = match std::fs::read_to_string(path) {
            Err(error)
                if !self.explicit && !self.loaded && error.kind() == io::ErrorKind::NotFound =>
            {
                return Ok(StatusConfig::default());
            }
            result => {
                result.with_context(|| format!("cannot read status config {}", path.display()))?
            }
        };
        let mut config: StatusConfig = toml::from_str(&text)
            .with_context(|| format!("status config {} is not valid", path.display()))?;
        if let (Some(wallpapers), Some(folder)) = (&config.preset_wallpapers, path.parent()) {
            config.preset_wallpapers = Some(folder.join(wallpapers));
        }
        self.loaded = true;
        Ok(config)
    }

    /// Reads the active profile and validates its data sources.
    pub(crate) fn load_status_feed_config(
        &mut self,
    ) -> anyhow::Result<(StatusConfig, Vec<StatusFeedSpec>)> {
        let config = self.read_status_config()?;
        let feeds = build_status_feeds(&config)?;
        Ok((config, feeds))
    }
}

/// One status feed: a collector and the panel that shows its readings.
#[derive(Debug)]
pub struct StatusFeedSpec {
    /// Panel title, such as `server` or `Services`.
    pub title: String,
    /// Source name for the panel, such as `Glances`.
    pub source: &'static str,
    pub collector: StatusCollector,
    pub poll_interval: Duration,
}

impl StatusFeedSpec {
    fn new(title: String, collector: StatusCollector) -> Self {
        let (source, poll_interval) = match &collector {
            StatusCollector::Local(_) => ("local", HOST_POLL_INTERVAL),
            StatusCollector::Glances(_) => ("Glances", HOST_POLL_INTERVAL),
            StatusCollector::Kuma(_) => ("Uptime Kuma", SERVICE_POLL_INTERVAL),
            StatusCollector::Scrutiny(_) => ("Scrutiny", DISK_POLL_INTERVAL),
            StatusCollector::Tailscale(_) | StatusCollector::TailnetHost(_) => {
                ("Tailscale", TAILNET_POLL_INTERVAL)
            }
            StatusCollector::Usage(_) => ("sessions", USAGE_POLL_INTERVAL),
        };
        Self {
            title,
            source,
            collector,
            poll_interval,
        }
    }
}

/// Builds the status feeds in display order.
pub fn build_status_feeds(config: &StatusConfig) -> anyhow::Result<Vec<StatusFeedSpec>> {
    let agent = |interval: Duration| -> ureq::Agent {
        let builder = ureq::Agent::config_builder().timeout_global(Some(
            interval
                .mul_f32(0.75)
                .clamp(Duration::from_millis(1500), Duration::from_secs(10)),
        ));
        let builder = if config.direct_metrics_http {
            builder.proxy(None).max_redirects(0)
        } else {
            builder
        };
        builder.build().into()
    };
    // One reader for all Tailscale feeds, so they share each command run.
    let tailscale = TailscaleStatusReader::new(config.tailscale.command.clone());
    let mut feeds = Vec::new();
    for host in &config.hosts {
        feeds.push(host_feed_spec(host, &tailscale, || {
            agent(HOST_POLL_INTERVAL)
        })?);
    }
    if config.hosts.is_empty() {
        feeds.push(StatusFeedSpec::new(
            "This machine".into(),
            StatusCollector::Local(LocalCollector::default()),
        ));
    }
    if let Some(kuma) = &config.uptime_kuma {
        feeds.push(StatusFeedSpec::new(
            "Services".into(),
            StatusCollector::Kuma(KumaCollector {
                base_url: source_url(&kuma.url).context("invalid Uptime Kuma URL")?,
                status_page: kuma.status_page.clone(),
                agent: agent(SERVICE_POLL_INTERVAL),
            }),
        ));
    }
    feeds.push(StatusFeedSpec::new(
        "AI Usage".into(),
        StatusCollector::Usage(UsageCollector::new(
            config.usage_proxy.clone(),
            config.usage_t3.clone(),
        )?),
    ));
    if let Some(scrutiny) = &config.scrutiny {
        check_raid_arrays(&scrutiny.raid)?;
        let glances = scrutiny
            .glances_url
            .as_deref()
            .map(|url| {
                anyhow::Ok(GlancesCollector {
                    base_url: source_url(url).context("invalid Glances URL for Scrutiny")?,
                    agent: agent(DISK_POLL_INTERVAL),
                    show_btop: false,
                    use_v5: Default::default(),
                    presence: None,
                })
            })
            .transpose()?;
        feeds.push(StatusFeedSpec::new(
            "Disks".into(),
            StatusCollector::Scrutiny(ScrutinyCollector {
                base_url: source_url(&scrutiny.url).context("invalid Scrutiny URL")?,
                agent: agent(DISK_POLL_INTERVAL),
                glances,
                raid: scrutiny.raid.clone(),
            }),
        ));
    }
    if config.tailscale.show_devices {
        feeds.push(StatusFeedSpec::new(
            "Tailnet".into(),
            StatusCollector::Tailscale(tailscale),
        ));
    }
    Ok(feeds)
}

fn check_raid_arrays(arrays: &[RaidConfig]) -> anyhow::Result<()> {
    let mut devices = HashSet::new();
    for array in arrays {
        let level = array.level;
        let name = array.name.clone().unwrap_or(format!("RAID {level}"));
        ensure!(
            matches!(level, 0 | 1 | 4 | 5 | 6 | 10),
            "{name}: RAID level {level} is not supported, use 0, 1, 4, 5, 6 or 10"
        );
        let least = if level == 6 { 3 } else { 2 };
        ensure!(
            array.devices.len() >= least,
            "{name} needs at least {least} devices"
        );
        for device in &array.devices {
            ensure!(
                devices.insert(device),
                "device {device} is listed more than once in the RAID arrays"
            );
        }
    }
    Ok(())
}

/// Builds the feed of one host card.
fn host_feed_spec(
    host: &HostConfig,
    tailscale: &TailscaleStatusReader,
    make_agent: impl FnOnce() -> ureq::Agent,
) -> anyhow::Result<StatusFeedSpec> {
    let title = match host {
        HostConfig::Local { name }
        | HostConfig::Glances { name, .. }
        | HostConfig::Tailscale { name, .. } => name.trim(),
    };
    ensure!(!title.is_empty(), "host name must not be empty");
    let collector = match host {
        HostConfig::Local { .. } => StatusCollector::Local(LocalCollector::default()),
        HostConfig::Glances {
            url,
            fallback_device,
            show_btop,
            ..
        } => StatusCollector::Glances(GlancesCollector {
            base_url: source_url(url)
                .with_context(|| format!("invalid Glances URL for {title}"))?,
            agent: make_agent(),
            show_btop: *show_btop,
            use_v5: Default::default(),
            presence: fallback_device.as_ref().map(|name| TailnetHostCollector {
                reader: tailscale.clone(),
                name: name.clone(),
            }),
        }),
        HostConfig::Tailscale { device, .. } => {
            StatusCollector::TailnetHost(TailnetHostCollector {
                reader: tailscale.clone(),
                name: device.clone(),
            })
        }
    };
    Ok(StatusFeedSpec::new(title.into(), collector))
}

fn source_url(value: &str) -> anyhow::Result<String> {
    let uri: Uri = value.parse().context("expected an HTTP or HTTPS URL")?;
    ensure!(
        matches!(uri.scheme_str(), Some("http" | "https"))
            && uri
                .authority()
                .is_some_and(|host| !host.as_str().contains('@'))
            && uri.query().is_none()
            && !value.contains('#'),
        "use an HTTP or HTTPS base URL without credentials, query, or fragment"
    );
    Ok(value.trim_end_matches('/').into())
}

#[cfg(test)]
mod tests;
