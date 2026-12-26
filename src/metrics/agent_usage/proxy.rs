//! Read aggregate usage from a configured HTTP endpoint.

use std::{env, net::IpAddr, time::Duration};

use anyhow::{Context as _, ensure};
use serde::{Deserialize, Serialize};
use time::{Date, macros::format_description};
use ureq::http::Uri;

use super::{DailyTokens, Tokens, UsageSummary};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UsageProxyConfig {
    url: String,
    token_env: Option<String>,
}

pub(super) struct UsageProxy {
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

    pub fn read(&self) -> Result<UsageSummary, &'static str> {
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
        let private = host == "localhost"
            || host.to_ascii_lowercase().ends_with(".ts.net")
            || host
                .trim_matches(['[', ']'])
                .parse::<IpAddr>()
                .is_ok_and(|ip| ip.is_loopback() || is_tailscale_address(ip));
        ensure!(
            uri.scheme_str() == Some("https") || (uri.scheme_str() == Some("http") && private),
            "usage endpoints require HTTPS, or HTTP over loopback or Tailscale"
        );
        Ok(uri)
    }
}

/// Tailscale encrypts traffic to its own address ranges, so HTTP is safe there.
fn is_tailscale_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => matches!(ip.octets(), [100, 64..=127, ..]),
        IpAddr::V6(ip) => matches!(ip.segments(), [0xfd7a, 0x115c, 0xa1e0, ..]),
    }
}

#[derive(Deserialize)]
struct ProxySummary {
    start_date: String,
    days: DailyTokens,
    #[serde(default)]
    providers: ProviderDays,
    tokens: Option<Tokens>,
    #[serde(default)]
    incomplete: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ProviderDays {
    codex: DailyTokens,
    claude: DailyTokens,
}

impl TryFrom<ProxySummary> for UsageSummary {
    type Error = anyhow::Error;

    fn try_from(payload: ProxySummary) -> anyhow::Result<Self> {
        let start = Date::parse(
            &payload.start_date,
            format_description!("[year]-[month]-[day]"),
        )?;
        ensure!(start.checked_add(time::Duration::days(6)).is_some());
        let ProviderDays { codex, claude } = payload.providers;
        for ((total, codex), claude) in payload.days.iter().zip(codex).zip(claude) {
            ensure!(codex.checked_add(claude).is_some_and(|sum| sum <= *total));
        }
        let week = payload
            .days
            .iter()
            .try_fold(0u64, |sum, count| sum.checked_add(*count))
            .context("weekly token total overflow")?;
        ensure!(payload.tokens.is_none_or(|tokens| tokens.total() <= week));
        Ok(Self {
            start,
            days: payload.days,
            codex,
            claude,
            tokens: payload.tokens,
            incomplete: payload.incomplete,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(wire: &str) -> anyhow::Result<UsageSummary> {
        serde_json::from_str::<ProxySummary>(wire)?.try_into()
    }

    #[test]
    fn proxy_summary_needs_only_dates_and_daily_totals() {
        let report = read(r#"{"start_date":"2026-12-19","days":[1,2,3,4,5,6,7]}"#).unwrap();
        assert_eq!(report.days, [1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(report.codex, [0; 7]);
        assert!(report.tokens.is_none());
    }

    #[test]
    fn rejects_inconsistent_proxy_counts() {
        for extra in [
            r#""providers":{"codex":[1,2,3,4,5,6,8]}"#,
            r#""tokens":{"input":20,"cache_read":8,"output":1}"#,
        ] {
            let wire = format!(r#"{{"start_date":"2026-12-19","days":[1,2,3,4,5,6,7],{extra}}}"#);
            assert!(read(&wire).is_err(), "{extra}");
        }
    }

    #[test]
    fn proxy_endpoint_accepts_tls_or_private_http_without_inline_credentials() {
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
