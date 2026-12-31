//! Coding agent tokens from the sessions on this computer, from T3 servers or
//! from a proxy. Each source gives one [`UsageSummary`].

use std::{sync::Mutex, time::Duration as Timeout};

use jiff::{Timestamp, tz::TimeZone};
use time::{Date, Duration, OffsetDateTime, UtcOffset};
use url::{Host, Url};

use crate::config::{AiUsageConfig, T3UsageConfig, UsageProxyConfig};

mod local;
mod proxy;
mod records;
mod t3;

use super::collector::CollectorState;
pub(super) use local::UsageReader;
pub(crate) use records::Tokens;
pub(crate) use t3::{check_t3_servers, check_t3_time_zone};

time::serde::format_description!(usage_day, Date, "[year]-[month]-[day]");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(crate) enum UsageRange {
    #[serde(rename = "24h")]
    Hours,
    #[default]
    #[serde(rename = "7d")]
    Week,
    #[serde(rename = "30d")]
    Month,
    #[serde(rename = "90d")]
    Quarter,
}

impl UsageRange {
    pub const ALL: [Self; 4] = [Self::Hours, Self::Week, Self::Month, Self::Quarter];

    pub fn label(self) -> &'static str {
        match self {
            Self::Hours => "Past 24h",
            Self::Week => "7 days",
            Self::Month => "30 days",
            Self::Quarter => "90 days",
        }
    }

    /// Calendar days in the range, including today.
    fn days(self) -> usize {
        match self {
            Self::Hours => 1,
            Self::Week => 7,
            Self::Month => 30,
            Self::Quarter => 90,
        }
    }
}

/// Hourly or daily totals, oldest first.
pub(crate) type TokenBuckets = Vec<u64>;

/// Where a summary comes from. It decides the time zone of its hours.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum UsageHistory {
    Local(LocalRecords),
    Proxy,
    T3(TimeZone),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LocalRecords {
    /// This computer has no agent sessions.
    NoSessions,
    Complete,
    /// Some records could not be read or verified.
    Incomplete,
}

impl UsageHistory {
    /// UTC offset of the reporting time zone at `at`.
    pub fn offset_at(&self, at: OffsetDateTime) -> UtcOffset {
        let offset = match self {
            Self::Local(_) => UtcOffset::local_offset_at(at).ok(),
            Self::Proxy => None,
            Self::T3(zone) => Timestamp::from_second(at.unix_timestamp())
                .ok()
                .and_then(|at| UtcOffset::from_whole_seconds(zone.to_offset(at).seconds()).ok()),
        };
        offset.unwrap_or(at.offset())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Provider {
    Codex,
    Claude,
    Antigravity,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct UsageSummary {
    pub start: Date,
    /// Midnight today, when the totals are hourly.
    pub hourly_start: Option<OffsetDateTime>,
    pub history: UsageHistory,
    /// All providers. The provider totals below can add up to less.
    pub days: TokenBuckets,
    pub codex: TokenBuckets,
    pub claude: TokenBuckets,
    pub antigravity: TokenBuckets,
    /// The selected range by token type, when the source reports it.
    pub tokens: Option<Tokens>,
}

impl UsageSummary {
    /// An empty summary of the calendar days in `range`, up to `now`.
    fn new(history: UsageHistory, range: UsageRange, now: OffsetDateTime) -> Self {
        let today = now.to_offset(history.offset_at(now)).date();
        let hourly_start = (range == UsageRange::Hours).then(|| {
            // The offset can change between midnight and now.
            let midnight = today.midnight();
            let near = midnight.assume_offset(history.offset_at(now));
            midnight.assume_offset(history.offset_at(near))
        });
        let count = hourly_start.map_or(range.days(), |midnight| {
            (now - midnight).whole_hours().max(0) as usize + 1
        });
        Self {
            start: today - Duration::days(range.days() as i64 - 1),
            hourly_start,
            history,
            days: vec![0; count],
            codex: vec![0; count],
            claude: vec![0; count],
            antigravity: vec![0; count],
            tokens: Some(Tokens::default()),
        }
    }

    /// `true` on a computer without agent sessions.
    pub fn is_empty(&self) -> bool {
        self.history == UsageHistory::Local(LocalRecords::NoSessions)
    }

    /// Bucket of a record from the local day `day`.
    fn slot(&self, day: Date, at: OffsetDateTime) -> Option<usize> {
        let index = match self.hourly_start {
            Some(start) => (at - start).whole_seconds().div_euclid(3600),
            None => (day - self.start).whole_days(),
        };
        let index = usize::try_from(index).ok()?;
        (index < self.days.len()).then_some(index)
    }

    fn add(&mut self, slot: usize, provider: Option<Provider>, tokens: Tokens) {
        let provider = provider.map(|provider| match provider {
            Provider::Codex => &mut self.codex,
            Provider::Claude => &mut self.claude,
            Provider::Antigravity => &mut self.antigravity,
        });
        for days in std::iter::once(&mut self.days).chain(provider) {
            days[slot] = days[slot].saturating_add(tokens.total());
        }
        self.tokens.get_or_insert_default().add(tokens);
    }
}

pub(crate) fn range_total(days: &[u64]) -> u64 {
    days.iter().copied().fold(0, u64::saturating_add)
}

/// Only the configured source is read. A failed one stays visible as its error.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum UsageSource {
    Local,
    Proxy(UsageProxyConfig),
    T3(T3UsageConfig),
}

impl UsageSource {
    pub fn from_config(config: &AiUsageConfig) -> anyhow::Result<Self> {
        match (config.proxy.clone(), config.t3.clone()) {
            (None, None) => Ok(Self::Local),
            (Some(proxy), None) => Ok(Self::Proxy(proxy)),
            (None, Some(t3)) => Ok(Self::T3(t3)),
            (Some(_), Some(_)) => {
                anyhow::bail!("use only one of [ai_usage.t3] and [ai_usage.proxy]")
            }
        }
    }

    pub(super) fn read(
        &self,
        range: UsageRange,
        state: &Mutex<CollectorState>,
    ) -> Result<UsageSummary, &'static str> {
        match self {
            Self::Local => Ok(CollectorState::lock(state).usage.read(range)),
            Self::Proxy(config) => proxy::read(config, range),
            Self::T3(config) => {
                // A range change can overlap a poll, and only one of them may renew
                // the credentials.
                let _renewal = CollectorState::lock(state);
                t3::read(config, range)
            }
        }
    }
}

pub(crate) fn pair_t3_usage(
    config: &T3UsageConfig,
    server: usize,
    code: &str,
) -> anyhow::Result<()> {
    t3::pair(config, server, code).map_err(anyhow::Error::msg)
}

pub(crate) fn check_t3_usage(config: &T3UsageConfig) -> anyhow::Result<()> {
    for range in UsageRange::ALL {
        t3::read(config, range).map_err(anyhow::Error::msg)?;
        println!("T3 Usage OK · {}", range.label());
    }
    Ok(())
}

/// Agent for requests with credentials: no proxy and no redirects.
fn direct_agent(timeout: Timeout) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .max_redirects(0)
        .proxy(None)
        .build()
        .into()
}

/// A URL has only a server and a path, and no credentials.
fn is_plain_url(url: &Url) -> bool {
    url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
}

/// HTTPS, or HTTP that stays on this computer or in the encrypted network of
/// Tailscale. `allow_http` permits HTTP everywhere.
fn is_safe_scheme(url: &Url, allow_http: bool) -> bool {
    let private = match url.host() {
        Some(Host::Domain(host)) => host == "localhost" || host.ends_with(".ts.net"),
        Some(Host::Ipv4(ip)) => ip.is_loopback() || matches!(ip.octets(), [100, 64..=127, ..]),
        Some(Host::Ipv6(ip)) => {
            ip.is_loopback() || matches!(ip.segments(), [0xfd7a, 0x115c, 0xa1e0, ..])
        }
        None => false,
    };
    match url.scheme() {
        "https" => true,
        "http" => private || allow_http,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_servers_need_tls_or_private_http_without_credentials() {
        // (URL, valid for a proxy, valid for a proxy with allow_http, valid for T3)
        for (url, proxy, proxy_with_http, t3) in [
            ("https://usage.example.org/", true, true, true),
            ("http://127.0.0.1:3773", true, true, true),
            ("http://[::1]:3773", true, true, true),
            ("http://server.example.ts.net:8000", true, true, true),
            ("http://100.64.0.1:8000", true, true, true),
            ("http://[fd7a:115c:a1e0::1]:8000", true, true, true),
            ("https://usage.example.org/summary", true, true, false),
            ("http://usage.example.org", false, true, false),
            ("http://192.0.2.10:8000", false, true, false),
            ("http://100.128.0.1", false, true, false),
            ("http://ts.net.example.org", false, true, false),
            ("ftp://127.0.0.1", false, false, false),
            ("https://user:password@example.org", false, false, false),
            ("https://example.org/?key=secret", false, false, false),
            ("https://example.org/#fragment", false, false, false),
            ("not a URL", false, false, false),
        ] {
            let check_proxy = |allow_http| {
                let config = UsageProxyConfig {
                    url: url.into(),
                    token_env: None,
                    allow_http,
                };
                config.endpoint().is_ok()
            };
            let config = T3UsageConfig {
                time_zone: "UTC".into(),
                servers: vec![url.into()],
                allow_http: false,
            };
            let checks = (
                check_proxy(false),
                check_proxy(true),
                check_t3_servers(&config).is_empty(),
            );
            assert_eq!(checks, (proxy, proxy_with_http, t3), "{url}");
        }
    }

    #[test]
    fn ranges_are_calendar_days_in_the_reporting_zone() {
        let zone = UsageHistory::T3(TimeZone::get("America/Los_Angeles").unwrap());
        let now = time::macros::datetime!(2026-11-02 05:01:00 UTC);
        for (range, count) in [(UsageRange::Week, 7), (UsageRange::Quarter, 90)] {
            let summary = UsageSummary::new(zone.clone(), range, now);
            let today = time::macros::date!(2026 - 11 - 01);
            assert_eq!(summary.days.len(), count);
            assert_eq!(summary.slot(today, now), Some(count - 1));
            assert_eq!(summary.slot(today.next_day().unwrap(), now), None);
            assert_eq!(
                summary.slot(summary.start.previous_day().unwrap(), now),
                None
            );
        }
        // Daylight saving time ended two hours after this midnight.
        let hours = UsageSummary::new(zone, UsageRange::Hours, now);
        let midnight = time::macros::datetime!(2026-11-01 07:00:00 UTC);
        assert_eq!(hours.hourly_start, Some(midnight));
        assert_eq!(hours.days.len(), 23);
        for (at, slot) in [
            (now, Some(22)),
            (midnight, Some(0)),
            (midnight - Duration::SECOND, None),
            (now + Duration::HOUR, None),
        ] {
            assert_eq!(hours.slot(hours.start, at), slot, "{at}");
        }
    }
}
