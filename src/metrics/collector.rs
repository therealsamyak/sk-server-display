//! Status collectors: what each feed reads, as plain data from the configuration.

use std::{
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use anyhow::Context as _;

use crate::config::{HostConfig, HostSource, StatusConfig, metrics_url};

use super::{
    agent_usage::{UsageRange, UsageReader, UsageSource},
    collectors::{
        MetricsServer,
        glances::{GlancesSource, GlancesState},
        kuma::KumaSource,
        local::LocalSampler,
        scrutiny::ScrutinySource,
        tailscale::{TailnetHost, read_tailnet_devices},
    },
    model::{FeedData, HostPresence},
};

const HOST_POLL_INTERVAL: Duration = Duration::from_secs(2);
pub const TAILNET_POLL_INTERVAL: Duration = Duration::from_secs(10);
/// Kuma heartbeats arrive about once a minute.
const SERVICE_POLL_INTERVAL: Duration = Duration::from_secs(30);
/// Scrutiny collects SMART data about once an hour.
const DISK_POLL_INTERVAL: Duration = Duration::from_secs(300);
const USAGE_POLL_INTERVAL: Duration = Duration::from_secs(60);

/// Request limit of a host, below its poll interval.
const HOST_TIMEOUT: Duration = Duration::from_millis(1500);
const SERVICE_TIMEOUT: Duration = Duration::from_secs(10);

/// Source of one feed. After a configuration change, a feed with an equal source
/// keeps its readings.
#[derive(Clone, Debug, PartialEq)]
pub enum StatusCollector {
    Local,
    Glances(GlancesSource),
    Kuma(KumaSource),
    Scrutiny(ScrutinySource),
    /// The Tailscale command.
    Tailscale(String),
    TailnetHost(TailnetHost),
    Usage(UsageSource),
}

/// What the polls of one feed remember. Each source uses only its own part.
#[derive(Default)]
pub struct CollectorState {
    local: Option<LocalSampler>,
    glances: GlancesState,
    pub(super) usage: UsageReader,
}

impl CollectorState {
    pub(super) fn lock(state: &Mutex<Self>) -> MutexGuard<'_, Self> {
        state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// How much of a host an open view needs. Each step includes the ones before it.
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
pub enum HostDetail {
    #[default]
    Summary,
    Cores,
    Processes,
}

/// What the views need from the next reading.
#[derive(Clone, Copy, Default)]
pub struct ReadingRequest {
    pub host_detail: HostDetail,
    pub usage_range: UsageRange,
}

/// Group of expandable cards. Each group holds at most one expanded card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedExpansionGroup {
    Devices,
    Services,
}

impl StatusCollector {
    /// Group of an expandable card. Other cards give none.
    pub fn feed_expansion_group(&self) -> Option<FeedExpansionGroup> {
        match self {
            Self::Local | Self::Glances(_) => Some(FeedExpansionGroup::Devices),
            Self::Kuma(_) | Self::Usage(_) => Some(FeedExpansionGroup::Services),
            Self::Scrutiny(_) | Self::Tailscale(_) | Self::TailnetHost(_) => None,
        }
    }

    pub fn is_host_collector(&self) -> bool {
        matches!(self, Self::Local | Self::Glances(_) | Self::TailnetHost(_))
    }

    /// Tailscale device that a host card stands for.
    pub fn tailnet_device_name(&self) -> Option<&str> {
        let host = match self {
            Self::Glances(glances) => glances.fallback.as_ref()?,
            Self::TailnetHost(host) => host,
            Self::Local
            | Self::Kuma(_)
            | Self::Scrutiny(_)
            | Self::Tailscale(_)
            | Self::Usage(_) => return None,
        };
        Some(&host.name)
    }

    /// Reads the source. This call blocks, so run it on a background thread.
    pub fn read(
        &self,
        state: &Mutex<CollectorState>,
        request: ReadingRequest,
    ) -> anyhow::Result<FeedData> {
        let lock = || CollectorState::lock(state);
        Ok(match self {
            Self::Local => {
                FeedData::Host(LocalSampler::read(&mut lock().local, request.host_detail)?)
            }
            Self::Glances(glances) => {
                glances.read_host(&mut lock().glances, request.host_detail)?
            }
            Self::Kuma(kuma) => FeedData::Services(kuma.read_services()?),
            Self::Scrutiny(scrutiny) => FeedData::Disks(scrutiny.read_disks(&mut lock().glances)?),
            Self::Tailscale(command) => FeedData::Tailnet(read_tailnet_devices(command)?),
            Self::TailnetHost(host) => FeedData::HostPresence(HostPresence {
                device: host.read_device()?,
                metrics_error: None,
            }),
            Self::Usage(source) => {
                FeedData::Usage(source.read(request.usage_range, state).map(Box::new))
            }
        })
    }
}

/// One status feed: a source and the panel that shows its readings.
#[derive(Debug)]
pub struct StatusFeedSpec {
    /// Panel title, such as `server` or `Services`.
    pub title: String,
    /// Source name for the panel, such as `Glances`.
    pub source: &'static str,
    pub collector: StatusCollector,
    pub poll_interval: Duration,
    /// Offer the btop window of this host.
    pub show_btop: bool,
}

impl StatusFeedSpec {
    fn new(title: &str, collector: StatusCollector, show_btop: bool) -> Self {
        let (source, poll_interval) = match &collector {
            StatusCollector::Local => ("local", HOST_POLL_INTERVAL),
            StatusCollector::Glances(_) => ("Glances", HOST_POLL_INTERVAL),
            StatusCollector::Kuma(_) => ("Uptime Kuma", SERVICE_POLL_INTERVAL),
            StatusCollector::Scrutiny(_) => ("Scrutiny", DISK_POLL_INTERVAL),
            StatusCollector::Tailscale(_) | StatusCollector::TailnetHost(_) => {
                ("Tailscale", TAILNET_POLL_INTERVAL)
            }
            StatusCollector::Usage(_) => ("sessions", USAGE_POLL_INTERVAL),
        };
        Self {
            title: title.into(),
            source,
            collector,
            poll_interval,
            show_btop,
        }
    }
}

/// Builds the status feeds in display order.
pub fn build_status_feeds(config: &StatusConfig) -> anyhow::Result<Vec<StatusFeedSpec>> {
    let mut feeds = match &config.hosts {
        Some(hosts) => hosts
            .iter()
            .map(|host| host_feed_spec(host, config))
            .collect::<anyhow::Result<_>>()?,
        None => vec![StatusFeedSpec::new(
            "This machine",
            StatusCollector::Local,
            true,
        )],
    };
    let mut add = |title, collector| feeds.push(StatusFeedSpec::new(title, collector, false));
    if let Some(kuma) = &config.uptime_kuma {
        let source = KumaSource {
            server: metrics_server(&kuma.url, SERVICE_TIMEOUT, config)?,
            status_page: kuma.status_page.clone(),
        };
        add("Services", StatusCollector::Kuma(source));
    }
    if config.ai_usage.enabled {
        let source = UsageSource::from_config(&config.ai_usage)?;
        add("AI Usage", StatusCollector::Usage(source));
    }
    if let Some(scrutiny) = &config.scrutiny {
        let glances = scrutiny.glances_url.as_deref();
        let source = ScrutinySource {
            server: metrics_server(&scrutiny.url, SERVICE_TIMEOUT, config)?,
            glances: glances
                .map(|url| metrics_server(url, SERVICE_TIMEOUT, config))
                .transpose()?,
            raid: scrutiny.raid.clone(),
        };
        add("Disks", StatusCollector::Scrutiny(source));
    }
    if config.tailscale.show_devices {
        let command = config.tailscale.command.clone();
        add("Tailnet", StatusCollector::Tailscale(command));
    }
    Ok(feeds)
}

fn metrics_server(
    url: &str,
    timeout: Duration,
    config: &StatusConfig,
) -> anyhow::Result<MetricsServer> {
    Ok(MetricsServer {
        base_url: metrics_url(url)?,
        direct: config.direct_metrics_http,
        timeout,
    })
}

fn host_feed_spec(host: &HostConfig, config: &StatusConfig) -> anyhow::Result<StatusFeedSpec> {
    let tailnet_host = |name: &String| TailnetHost {
        command: config.tailscale.command.clone(),
        name: name.clone(),
    };
    let (collector, btop_default) = match host.source {
        HostSource::Local => (StatusCollector::Local, true),
        HostSource::Glances => {
            let url = host.url.as_deref().context("the host needs a URL")?;
            let source = GlancesSource {
                server: metrics_server(url, HOST_TIMEOUT, config)?,
                fallback: host.fallback_device.as_ref().map(tailnet_host),
            };
            (StatusCollector::Glances(source), false)
        }
        HostSource::Tailscale => {
            let device = host.device.as_ref().context("the host needs a device")?;
            (StatusCollector::TailnetHost(tailnet_host(device)), false)
        }
    };
    let show_btop = host.show_btop.unwrap_or(btop_default);
    Ok(StatusFeedSpec::new(host.name.trim(), collector, show_btop))
}
