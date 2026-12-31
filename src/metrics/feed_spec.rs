//! Status feed list: which hosts and services the configuration asks for.

use std::time::Duration;

use crate::{
    config::{HostConfig, HostSource, StatusConfig},
    metrics::agent_usage::UsageCollector,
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
    if let Some(hosts) = &config.hosts {
        for host in hosts {
            feeds.push(host_feed_spec(host, &tailscale, || {
                agent(HOST_POLL_INTERVAL)
            }));
        }
    } else {
        feeds.push(StatusFeedSpec::new(
            "This machine".into(),
            StatusCollector::Local(LocalCollector::new(true)),
        ));
    }
    if let Some(kuma) = &config.uptime_kuma {
        feeds.push(StatusFeedSpec::new(
            "Services".into(),
            StatusCollector::Kuma(KumaCollector {
                base_url: kuma.url.to_string(),
                status_page: kuma.status_page.clone(),
                agent: agent(SERVICE_POLL_INTERVAL),
            }),
        ));
    }
    if config.ai_usage.enabled {
        feeds.push(StatusFeedSpec::new(
            "AI Usage".into(),
            StatusCollector::Usage(UsageCollector::new(&config.ai_usage)?),
        ));
    }
    if let Some(scrutiny) = &config.scrutiny {
        let glances = scrutiny.glances_url.as_ref().map(|url| GlancesCollector {
            base_url: url.to_string(),
            agent: agent(DISK_POLL_INTERVAL),
            show_btop: false,
            processes: Default::default(),
            cores: Default::default(),
            slow_readings: Default::default(),
            use_v5: Default::default(),
            presence: None,
        });
        feeds.push(StatusFeedSpec::new(
            "Disks".into(),
            StatusCollector::Scrutiny(ScrutinyCollector {
                base_url: scrutiny.url.to_string(),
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

/// Builds the feed of one host card.
fn host_feed_spec(
    host: &HostConfig,
    tailscale: &TailscaleStatusReader,
    make_agent: impl FnOnce() -> ureq::Agent,
) -> StatusFeedSpec {
    let tailnet_host = |name: &String| TailnetHostCollector {
        reader: tailscale.clone(),
        name: name.clone(),
    };
    let collector = match &host.source {
        HostSource::Local { show_btop } => StatusCollector::Local(LocalCollector::new(*show_btop)),
        HostSource::Glances {
            url,
            fallback_device,
            show_btop,
        } => StatusCollector::Glances(GlancesCollector {
            base_url: url.to_string(),
            agent: make_agent(),
            show_btop: *show_btop,
            processes: Default::default(),
            cores: Default::default(),
            slow_readings: Default::default(),
            use_v5: Default::default(),
            presence: fallback_device.as_ref().map(tailnet_host),
        }),
        HostSource::Tailscale { device } => StatusCollector::TailnetHost(tailnet_host(device)),
    };
    StatusFeedSpec::new(host.name.trim().into(), collector)
}
