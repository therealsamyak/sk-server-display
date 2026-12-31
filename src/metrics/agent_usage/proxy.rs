//! Usage totals from a configured HTTP endpoint.

use std::{env, time::Duration as Timeout};

use anyhow::{Context as _, ensure};
use serde::Deserialize;
use time::{Date, Duration, OffsetDateTime, Time};
use url::Url;

use crate::config::UsageProxyConfig;

use super::{
    TokenBuckets, Tokens, UsageHistory, UsageRange, UsageSummary, direct_agent, is_plain_url,
    is_safe_scheme, range_total, usage_day,
};

const TIMEOUT: Timeout = Timeout::from_secs(5);
const MAX_REPLY: u64 = 16 * 1024;

pub(super) fn read(
    config: &UsageProxyConfig,
    range: UsageRange,
) -> Result<UsageSummary, &'static str> {
    let endpoint = config.endpoint().map_err(|_| "Invalid usage proxy URL.")?;
    let request = direct_agent(TIMEOUT)
        .get(endpoint.as_str())
        .header("Accept", "application/json");
    let mut request = match range {
        UsageRange::Week => request,
        UsageRange::Hours => request.query("range", "24h"),
        UsageRange::Month | UsageRange::Quarter => {
            request.query("range", format!("{}d", range.days()))
        }
    };
    if let Some(name) = &config.token_env {
        let token = env::var(name)
            .ok()
            .filter(|token| !token.is_empty() && token.bytes().all(|c| c.is_ascii_graphic()))
            .ok_or("The usage proxy credential is missing or invalid.")?;
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    let mut response = request.call().map_err(|error| {
        if matches!(error, ureq::Error::StatusCode(401 | 403)) {
            "The usage proxy denied access."
        } else {
            "Could not reach the usage summary. Retrying every minute."
        }
    })?;
    if !response.status().is_success() {
        return Err("The usage summary endpoint returned an unexpected status.");
    }
    let body = response.body_mut().with_config().limit(MAX_REPLY);
    let bytes = body
        .read_to_vec()
        .map_err(|_| "Could not read the usage summary.")?;
    let invalid = "The proxy returned an invalid usage summary.";
    let reply: Reply = serde_json::from_slice(&bytes).map_err(|_| invalid)?;
    // A day has 25 hours when daylight saving time ends.
    let counts = if range == UsageRange::Hours {
        1..=25
    } else {
        range.days()..=range.days()
    };
    if !counts.contains(&reply.days.len()) {
        return Err("This proxy does not provide the selected range.");
    }
    reply.into_summary(range).ok_or(invalid)
}

impl UsageProxyConfig {
    pub(crate) fn endpoint(&self) -> anyhow::Result<Url> {
        let url = Url::parse(&self.url).context("expected the URL of a usage summary")?;
        ensure!(
            is_plain_url(&url),
            "use a summary URL without credentials, a query or a fragment"
        );
        ensure!(
            is_safe_scheme(&url, self.allow_http),
            "usage endpoints require HTTPS, or HTTP over loopback or Tailscale. Set allow_http = true to use HTTP on a network you trust"
        );
        Ok(url)
    }
}

#[derive(Deserialize)]
struct Reply {
    #[serde(default, with = "usage_day::option")]
    start_date: Option<Date>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    start_time: Option<OffsetDateTime>,
    days: TokenBuckets,
    #[serde(default)]
    providers: ProviderDays,
    tokens: Option<Tokens>,
}

#[derive(Default, Deserialize)]
struct ProviderDays {
    codex: Option<TokenBuckets>,
    claude: Option<TokenBuckets>,
    antigravity: Option<TokenBuckets>,
}

impl Reply {
    /// Gives nothing if the reply contradicts itself.
    fn into_summary(self, range: UsageRange) -> Option<UsageSummary> {
        let is_midnight = |at: &OffsetDateTime| at.time() == Time::MIDNIGHT;
        let (start, hourly_start) = if range == UsageRange::Hours {
            let midnight = self.start_time.filter(is_midnight)?;
            (midnight.date(), Some(midnight))
        } else {
            (self.start_date?, None)
        };
        // The chart adds up to one range to the start.
        start.checked_add(Duration::days(UsageRange::Quarter.days() as i64))?;
        let count = self.days.len();
        let providers = self.providers;
        let providers = [providers.codex, providers.claude, providers.antigravity]
            .map(|days| days.unwrap_or_else(|| vec![0; count]));
        if providers.iter().any(|days| days.len() != count) {
            return None;
        }
        let providers_fit = self.days.iter().enumerate().all(|(index, total)| {
            let day = providers.each_ref().map(|days| days[index]);
            range_total(&day) <= *total
        });
        let sum = range_total(&self.days);
        let is_consistent = providers_fit && self.tokens.is_none_or(|types| types.total() <= sum);
        let [codex, claude, antigravity] = providers;
        is_consistent.then_some(UsageSummary {
            start,
            hourly_start,
            history: UsageHistory::Proxy,
            days: self.days,
            codex,
            claude,
            antigravity,
            tokens: self.tokens,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(range: UsageRange, fields: &str) -> Option<UsageSummary> {
        let reply: Reply = serde_json::from_str(&format!("{{{fields}}}")).ok()?;
        reply.into_summary(range)
    }

    #[test]
    fn a_reply_needs_only_its_start_and_totals() {
        let days = r#""start_date":"2026-12-19","days":[9,9,9,9,9,9,9]"#;
        let summary = read(UsageRange::Week, days).unwrap();
        assert_eq!((summary.days, summary.codex), (vec![9; 7], vec![0; 7]));
        assert_eq!(summary.tokens, None);

        let providers = r#""codex":[1,1,1,1,1,1,1],"antigravity":[6,6,6,6,6,6,6]"#;
        let fields = format!(r#"{days},"providers":{{{providers}}}"#);
        let summary = read(UsageRange::Week, &fields).unwrap();
        assert_eq!(summary.codex, [1; 7]);
        assert_eq!(summary.claude, [0; 7]);
        assert_eq!(summary.antigravity, [6; 7]);
    }

    #[test]
    fn hourly_totals_start_at_midnight() {
        let read = |time| {
            let fields = format!(r#""start_time":"2026-12-19T{time}-08:00","days":[1,2,3]"#);
            read(UsageRange::Hours, &fields)
        };
        let summary = read("00:00:00").unwrap();
        assert_eq!(summary.start, time::macros::date!(2026 - 12 - 19));
        assert!(read("09:30:00").is_none());
    }

    #[test]
    fn rejects_inconsistent_totals() {
        for extra in [
            r#""providers":{"codex":[1,2,3,4,5,6,8]}"#,
            r#""providers":{"antigravity":[1,2,3]}"#,
            r#""providers":{"antigravity":[1,2,3,4,5,6,7,8]}"#,
            r#""providers":{"claude":[0,0,0,0,0,0,4],"antigravity":[0,0,0,0,0,0,4]}"#,
            r#""tokens":{"input":20,"cache_read":8,"output":1}"#,
            r#""start_date":"9999-12-31""#,
        ] {
            let start = if extra.contains("start_date") {
                ""
            } else {
                r#""start_date":"2026-12-19","#
            };
            let fields = format!(r#"{start}"days":[1,2,3,4,5,6,7],{extra}"#);
            assert!(read(UsageRange::Week, &fields).is_none(), "{extra}");
        }
    }
}
