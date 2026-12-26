//! Read aggregate usage from a configured HTTP endpoint.

use std::{env, net::IpAddr, time::Duration};

use anyhow::{Context as _, ensure};
use serde::{Deserialize, Serialize};
use time::{Date, macros::format_description};
use ureq::http::Uri;

use super::UsageSummary;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UsageProxyConfig {
    url: String,
    token_env: Option<String>,
}

pub(crate) struct UsageReport {
    pub summary: UsageSummary,
    pub has_provider_totals: bool,
    pub has_cached_total: bool,
}

impl From<UsageSummary> for UsageReport {
    fn from(summary: UsageSummary) -> Self {
        Self {
            summary,
            has_provider_totals: true,
            has_cached_total: true,
        }
    }
}

pub(crate) struct UsageProxy {
    config: UsageProxyConfig,
    agent: ureq::Agent,
}

impl UsageProxy {
    pub fn new(config: UsageProxyConfig) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(5)))
            .max_redirects(0)
            .proxy(None)
            .build()
            .into();
        Self { config, agent }
    }

    pub fn read(&self) -> Result<UsageReport, &'static str> {
        let url = self
            .config
            .endpoint()
            .map_err(|_| "Check the usage proxy URL in the profile.")?;
        let mut request = self.agent.get(url).header("Accept", "application/json");
        if let Some(name) = &self.config.token_env {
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
        payload
            .try_into()
            .map_err(|_| "The proxy returned an invalid usage summary.")
    }
}

impl UsageProxyConfig {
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
        let loopback = host == "localhost"
            || host
                .trim_matches(['[', ']'])
                .parse::<IpAddr>()
                .is_ok_and(|ip| ip.is_loopback());
        ensure!(
            uri.scheme_str() == Some("https") || (uri.scheme_str() == Some("http") && loopback),
            "usage endpoints require HTTPS or loopback HTTP"
        );
        Ok(uri)
    }
}

#[derive(Deserialize)]
struct ProxySummary {
    start_date: String,
    days: [u64; 7],
    providers_today: Option<ProviderTotals>,
    cached_today: Option<u64>,
    #[serde(default)]
    incomplete: bool,
}

#[derive(Deserialize)]
struct ProviderTotals {
    #[serde(default)]
    codex: u64,
    #[serde(default)]
    claude: u64,
}

impl TryFrom<ProxySummary> for UsageReport {
    type Error = anyhow::Error;

    fn try_from(payload: ProxySummary) -> anyhow::Result<Self> {
        let start = Date::parse(
            &payload.start_date,
            format_description!("[year]-[month]-[day]"),
        )?;
        ensure!(start.checked_add(time::Duration::days(6)).is_some());
        let today = payload.days[6];
        let (codex, claude) = payload
            .providers_today
            .as_ref()
            .map_or((0, 0), |totals| (totals.codex, totals.claude));
        let cached = payload.cached_today.unwrap_or_default();
        ensure!(
            codex
                .checked_add(claude)
                .is_some_and(|total| total <= today)
                && cached <= today
        );
        let week = payload
            .days
            .iter()
            .try_fold(0u64, |sum, count| sum.checked_add(*count))
            .context("weekly token total overflow")?;
        Ok(Self {
            summary: UsageSummary {
                today,
                week,
                start,
                days: payload.days,
                codex,
                claude,
                cached,
                incomplete: payload.incomplete,
            },
            has_provider_totals: payload.providers_today.is_some(),
            has_cached_total: payload.cached_today.is_some(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_days_define_today_and_week_even_without_optional_counts() {
        let wire = r#"{"start_date":"2026-12-19","days":[1,2,3,4,5,6,7]}"#;
        let report =
            UsageReport::try_from(serde_json::from_str::<ProxySummary>(wire).unwrap()).unwrap();
        assert_eq!(report.summary.today, 7);
        assert_eq!(report.summary.week, 28);
        assert!(!report.has_provider_totals);
        assert!(!report.has_cached_total);
    }

    #[test]
    fn rejects_inconsistent_proxy_counts() {
        let wire = r#"{"start_date":"2026-12-19","days":[1,2,3,4,5,6,7],"cached_today":8}"#;
        assert!(
            UsageReport::try_from(serde_json::from_str::<ProxySummary>(wire).unwrap()).is_err()
        );
    }

    #[test]
    fn proxy_endpoint_accepts_tls_or_loopback_without_inline_credentials() {
        let valid = |url: &str| {
            UsageProxyConfig {
                url: url.to_owned(),
                token_env: None,
            }
            .endpoint()
            .is_ok()
        };
        assert!(valid("https://usage.example.org/summary"));
        assert!(valid("http://127.0.0.1:8000/summary"));
        assert!(valid("http://[::1]:8000/summary"));
        assert!(!valid("http://usage.example.org/summary"));
        assert!(!valid("https://user:password@usage.example.org/summary"));
        assert!(!valid("https://usage.example.org/summary?key=secret"));
        assert!(!valid("https://usage.example.org/summary#fragment"));
    }
}
