//! Read aggregate usage from a configured HTTP endpoint.

use std::{env, net::IpAddr, time::Duration};

use anyhow::{Context as _, ensure};
use serde::{Deserialize, Serialize};
use time::{Date, macros::format_description};
use ureq::http::Uri;

use super::{TokenBuckets, Tokens, UsageRange, UsageSummary};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UsageProxyConfig {
    url: String,
    token_env: Option<String>,
    /// Permit unencrypted HTTP outside loopback and Tailscale.
    #[serde(default)]
    allow_http: bool,
}

pub(super) struct UsageProxy {
    endpoint: Uri,
    token_env: Option<String>,
    agent: ureq::Agent,
}

impl UsageProxy {
    pub fn new(config: UsageProxyConfig) -> anyhow::Result<Self> {
        let endpoint = config.endpoint().context("invalid usage proxy URL")?;
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(5)))
            .max_redirects(0)
            .proxy(None)
            .build()
            .into();
        Ok(Self {
            endpoint,
            token_env: config.token_env,
            agent,
        })
    }

    pub fn reads_same_endpoint(&self, other: &Self) -> bool {
        self.endpoint == other.endpoint && self.token_env == other.token_env
    }

    pub fn read(&self, range: UsageRange) -> Result<UsageSummary, &'static str> {
        let mut request = self
            .agent
            .get(self.endpoint.clone())
            .header("Accept", "application/json");
        if range != UsageRange::Week {
            request = request.query(
                "range",
                match range {
                    UsageRange::Hours => "24h",
                    UsageRange::Month => "30d",
                    UsageRange::Quarter => "90d",
                    UsageRange::Week => unreachable!(),
                },
            );
        }
        if let Some(name) = &self.token_env {
            let token = env::var(name)
                .ok()
                .filter(|token| !token.is_empty() && token.bytes().all(|c| c.is_ascii_graphic()))
                .ok_or("The usage proxy credential is missing or invalid.")?;
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        let mut response = request.call().map_err(|error| match error {
            ureq::Error::StatusCode(401 | 403) => "The usage proxy denied access.",
            _ => "Could not reach the usage summary. Retrying every minute.",
        })?;
        if !response.status().is_success() {
            return Err("The usage summary endpoint returned an unexpected status.");
        }
        let bytes = response
            .body_mut()
            .with_config()
            .limit(16 * 1024)
            .read_to_vec()
            .map_err(|_| "Could not read the usage summary.")?;
        let payload: ProxySummary = serde_json::from_slice(&bytes)
            .map_err(|_| "The proxy returned an invalid usage summary.")?;
        // A day has 25 hours when daylight saving time ends.
        let counts = match range {
            UsageRange::Hours => 1..=25,
            _ => range.days()..=range.days(),
        };
        if !counts.contains(&payload.days.len()) {
            return Err("This proxy does not provide the selected range.");
        }
        payload
            .into_summary(range)
            .map_err(|_| "The proxy returned an invalid usage summary.")
    }
}

impl UsageProxyConfig {
    pub(crate) fn clear_credential(&mut self) {
        self.token_env = None;
    }

    fn endpoint(&self) -> anyhow::Result<Uri> {
        let uri = self.url.parse::<Uri>()?;
        let host = uri.host().context("the endpoint needs a host")?;
        ensure!(
            !uri.authority()
                .is_some_and(|authority| authority.as_str().contains('@'))
                && uri.query().is_none()
                && !self.url.contains('#'),
            "use a summary URL without credentials, a query or a fragment"
        );
        let private = host == "localhost"
            || host.to_ascii_lowercase().ends_with(".ts.net")
            || host
                .trim_matches(['[', ']'])
                .parse::<IpAddr>()
                .is_ok_and(|ip| ip.is_loopback() || is_tailscale_address(ip));
        ensure!(
            uri.scheme_str() == Some("https")
                || (uri.scheme_str() == Some("http") && (private || self.allow_http)),
            "usage endpoints require HTTPS, or HTTP over loopback or Tailscale. Set allow_http = true to use HTTP on a network you trust"
        );
        Ok(uri)
    }
}

/// Tailscale encrypts traffic to its own address ranges, so HTTP is safe there.
pub(super) fn is_tailscale_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => matches!(ip.octets(), [100, 64..=127, ..]),
        IpAddr::V6(ip) => matches!(ip.segments(), [0xfd7a, 0x115c, 0xa1e0, ..]),
    }
}

#[derive(Deserialize)]
struct ProxySummary {
    start_date: Option<String>,
    start_time: Option<String>,
    days: TokenBuckets,
    #[serde(default)]
    providers: ProviderDays,
    tokens: Option<Tokens>,
    #[serde(default)]
    incomplete: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ProviderDays {
    codex: Option<TokenBuckets>,
    claude: Option<TokenBuckets>,
    antigravity: Option<TokenBuckets>,
}

impl ProxySummary {
    fn into_summary(self, range: UsageRange) -> anyhow::Result<UsageSummary> {
        let payload = self;
        let count = payload.days.len();
        let (start, hourly_start) = if range == UsageRange::Hours {
            let time = time::OffsetDateTime::parse(
                payload
                    .start_time
                    .as_deref()
                    .context("missing start_time")?,
                &time::format_description::well_known::Rfc3339,
            )?;
            ensure!(
                time.time() == time::Time::MIDNIGHT,
                "start_time must be midnight"
            );
            ensure!(time.checked_add(time::Duration::hours(25)).is_some());
            (time.date(), Some(time))
        } else {
            let date = Date::parse(
                payload
                    .start_date
                    .as_deref()
                    .context("missing start_date")?,
                format_description!("[year]-[month]-[day]"),
            )?;
            ensure!(
                date.checked_add(time::Duration::days(count as i64 - 1))
                    .is_some()
            );
            (date, None)
        };
        let ProviderDays {
            codex,
            claude,
            antigravity,
        } = payload.providers;
        let [codex, claude, antigravity] =
            [codex, claude, antigravity].map(|days| days.unwrap_or_else(|| vec![0; count]));
        let providers = [&codex, &claude, &antigravity];
        ensure!(providers.iter().all(|days| days.len() == count));
        for (index, total) in payload.days.iter().enumerate() {
            let sum = providers
                .iter()
                .try_fold(0u64, |sum, days| sum.checked_add(days[index]));
            ensure!(sum.is_some_and(|sum| sum <= *total));
        }
        let total = payload
            .days
            .iter()
            .try_fold(0u64, |sum, count| sum.checked_add(*count))
            .context("token total overflow")?;
        ensure!(payload.tokens.is_none_or(|tokens| tokens.total() <= total));
        Ok(UsageSummary {
            history: super::UsageHistory::Proxy,
            start,
            hourly_start,
            days: payload.days,
            codex,
            claude,
            antigravity,
            tokens: payload.tokens,
            incomplete: payload.incomplete,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(wire: &str) -> anyhow::Result<UsageSummary> {
        serde_json::from_str::<ProxySummary>(wire)?.into_summary(UsageRange::Week)
    }

    #[test]
    fn proxy_summary_needs_only_dates_and_daily_totals() {
        let report = read(r#"{"start_date":"2026-12-19","days":[1,2,3,4,5,6,7]}"#).unwrap();
        assert_eq!(report.days, [1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(report.codex, [0; 7]);
        assert_eq!(report.antigravity, [0; 7]);
        assert!(report.tokens.is_none());
    }

    #[test]
    fn proxy_summary_can_name_each_provider() {
        let report = read(
            r#"{"start_date":"2026-12-19","days":[9,9,9,9,9,9,9],"providers":{
                "codex":[1,1,1,1,1,1,1],"claude":[2,2,2,2,2,2,2],"antigravity":[6,6,6,6,6,6,6]}}"#,
        )
        .unwrap();
        assert_eq!(report.codex, [1; 7]);
        assert_eq!(report.claude, [2; 7]);
        assert_eq!(report.antigravity, [6; 7]);
    }

    #[test]
    fn hourly_proxy_summary_starts_at_midnight() {
        let read = |start: &str| {
            let wire = format!(r#"{{"start_time":"{start}","days":[1,2,3]}}"#);
            serde_json::from_str::<ProxySummary>(&wire)
                .unwrap()
                .into_summary(UsageRange::Hours)
        };
        let report = read("2026-12-19T00:00:00-08:00").unwrap();
        assert_eq!(report.start, time::macros::date!(2026 - 12 - 19));
        assert_eq!(report.days, [1, 2, 3]);
        assert!(read("2026-12-19T09:30:00-08:00").is_err());
    }

    #[test]
    fn rejects_inconsistent_proxy_counts() {
        for extra in [
            r#""providers":{"codex":[1,2,3,4,5,6,8]}"#,
            r#""providers":{"antigravity":[1,2,3]}"#,
            r#""providers":{"claude":[0,0,0,0,0,0,4],"antigravity":[0,0,0,0,0,0,4]}"#,
            r#""tokens":{"input":20,"cache_read":8,"output":1}"#,
        ] {
            let wire = format!(r#"{{"start_date":"2026-12-19","days":[1,2,3,4,5,6,7],{extra}}}"#);
            assert!(read(&wire).is_err(), "{extra}");
        }
    }

    #[test]
    fn proxy_endpoint_accepts_tls_or_private_http_without_inline_credentials() {
        let check = |url: &str, allow_http| {
            UsageProxyConfig {
                url: url.to_owned(),
                token_env: None,
                allow_http,
            }
            .endpoint()
            .is_ok()
        };
        let valid = |url| check(url, false);
        assert!(!valid("http://192.0.2.10:8000/summary"));
        assert!(check("http://192.0.2.10:8000/summary", true));
        assert!(!check("ftp://192.0.2.10/summary", true));
        assert!(valid("https://usage.example.org/summary"));
        assert!(valid("http://127.0.0.1:8000/summary"));
        assert!(valid("http://[::1]:8000/summary"));
        assert!(valid("http://server.example.ts.net:8000/summary"));
        assert!(valid("http://100.64.0.1:8000/summary"));
        assert!(valid("http://[fd7a:115c:a1e0::1]:8000/summary"));
        assert!(!valid("http://usage.example.org/summary"));
        assert!(!valid("http://100.128.0.1/summary"));
        assert!(!valid("http://ts.net.example.org/summary"));
        assert!(!valid("https://user:password@usage.example.org/summary"));
        assert!(!valid("https://usage.example.org/summary?key=secret"));
        assert!(!valid("https://usage.example.org/summary#fragment"));
    }
}
