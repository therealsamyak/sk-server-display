//! Poll the configured T3 environments, then combine their session histories.

use std::{
    collections::{HashMap, HashSet},
    net::{TcpStream, ToSocketAddrs as _},
    sync::Mutex,
    thread,
    time::{Duration as Timeout, Instant},
};

use anyhow::{Context as _, ensure};
use jiff::{Timestamp, tz::TimeZone};
use serde::Deserialize;
use serde_json::{Value, json};
use time::{Date, Duration, OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};
use tungstenite::{Message, client::IntoClientRequest as _, protocol::WebSocketConfig};
use url::{Host, Url};

use super::{
    Tokens, UsageHistory, UsageRange, UsageSummary, hours_since, proxy::is_tailscale_address,
};

use crate::config::T3UsageConfig;

mod auth;
#[cfg(test)]
mod tests;

const TIMEOUT: Timeout = Timeout::from_secs(12);
const MAX_SERVERS: usize = 8;
const MAX_MESSAGE: usize = 16 * 1024 * 1024;
const USAGE_CONTRACT: u32 = 6;

time::serde::format_description!(usage_day, Date, "[year]-[month]-[day]");

pub(super) struct T3Usage {
    agent: ureq::Agent,
    peers: Vec<Peer>,
    zone: TimeZone,
    time_zone: String,
}

struct Peer {
    base: Url,
    // Range changes can overlap a poll. Serialize reads and credential renewal per server.
    reading: Mutex<()>,
}

impl T3Usage {
    pub fn new(config: T3UsageConfig) -> anyhow::Result<Self> {
        if let Some((_, problem)) = check_t3_servers(&config).into_iter().next() {
            anyhow::bail!("{problem}");
        }
        let zone = check_t3_time_zone(&config.time_zone)?;
        let peers = config
            .servers
            .iter()
            .map(|server| {
                Ok(Peer {
                    base: endpoint(server, config.allow_http)?,
                    reading: Mutex::new(()),
                })
            })
            .collect::<anyhow::Result<_>>()?;
        Ok(Self {
            agent: ureq::Agent::config_builder()
                .timeout_global(Some(TIMEOUT))
                .max_redirects(0)
                .proxy(None)
                .build()
                .into(),
            peers,
            zone,
            time_zone: config.time_zone,
        })
    }

    pub fn reads_same_servers(&self, other: &Self) -> bool {
        let same_servers = self
            .peers
            .iter()
            .map(|peer| &peer.base)
            .eq(other.peers.iter().map(|peer| &peer.base));
        same_servers && self.time_zone == other.time_zone
    }

    pub fn pair(&self, server: usize, code: &str) -> anyhow::Result<()> {
        let peer = server
            .checked_sub(1)
            .and_then(|index| self.peers.get(index))
            .context("no T3 server at that position in the profile")?;
        auth::pair(&self.agent, &peer.base, code)
    }

    pub fn read(&self, range: UsageRange) -> Result<UsageSummary, &'static str> {
        let window = Window::new(range, OffsetDateTime::now_utc(), &self.zone);
        let input = window.input(&self.time_zone);
        let summaries = thread::scope(|scope| {
            let tasks: Vec<_> = self
                .peers
                .iter()
                .map(|peer| {
                    let input = &input;
                    scope.spawn(move || self.read_peer(peer, input))
                })
                .collect();
            // Join every read even if one failed. The total must cover all selected environments.
            tasks
                .into_iter()
                .map(|task| task.join().unwrap_or(Err("T3 usage could not be read.")))
                .collect::<Vec<_>>()
        })
        .into_iter()
        .collect::<Result<Vec<_>, _>>()?;

        pool(&window, &self.zone, &self.time_zone, &summaries)
    }

    fn read_peer(&self, peer: &Peer, input: &Value) -> Result<Summary, &'static str> {
        let _guard = peer
            .reading
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let credentials = auth::credentials(&self.agent, &peer.base)?;
        let mut url = peer.base.join("/ws").expect("a validated T3 server URL");
        let proof = credentials.proof("GET", url.as_str(), true)?;
        url.set_scheme(if url.scheme() == "https" { "wss" } else { "ws" })
            .expect("compatible WebSocket scheme");
        url.set_query(Some("orchestrationProtocol=2"));
        let mut request = url
            .as_str()
            .into_client_request()
            .map_err(|_| "Invalid T3 usage connection.")?;
        request.headers_mut().insert(
            "authorization",
            format!("DPoP {}", credentials.token())
                .parse()
                .map_err(|_| "Invalid T3 usage credential.")?,
        );
        request.headers_mut().insert(
            "dpop",
            proof
                .parse()
                .map_err(|_| "Could not sign the T3 usage request.")?,
        );

        let address = (
            url.host_str()
                .expect("validated host")
                .trim_matches(['[', ']']),
            url.port_or_known_default().expect("validated port"),
        );
        let started = Instant::now();
        let stream = address
            .to_socket_addrs()
            .ok()
            .and_then(|mut addresses| {
                addresses.find_map(|address| {
                    let left = TIMEOUT.checked_sub(started.elapsed())?;
                    TcpStream::connect_timeout(&address, left).ok()
                })
            })
            .ok_or("A T3 usage server is unreachable.")?;
        stream
            .set_read_timeout(Some(TIMEOUT))
            .map_err(|_| "Could not open the T3 usage connection.")?;
        stream
            .set_write_timeout(Some(TIMEOUT))
            .map_err(|_| "Could not open the T3 usage connection.")?;
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_MESSAGE))
            .max_frame_size(Some(MAX_MESSAGE));
        let (mut socket, _) =
            tungstenite::client_tls_with_config(request, stream, Some(config), None).map_err(
                |error| match error {
                    tungstenite::HandshakeError::Failure(tungstenite::Error::Http(response))
                        if matches!(response.status().as_u16(), 401 | 403) =>
                    {
                        "T3 denied usage access. Pair the display again."
                    }
                    tungstenite::HandshakeError::Failure(tungstenite::Error::Http(response))
                        if response.status().as_u16() == 426 =>
                    {
                        "The T3 server uses a different connection protocol."
                    }
                    _ => "Could not connect to T3 usage.",
                },
            )?;

        socket
            .send(Message::Text(
                json!({
                    "_tag": "Request", "id": "1", "tag": "server.getUsageSummary",
                    "payload": input, "headers": [],
                })
                .to_string()
                .into(),
            ))
            .map_err(|_| "Could not request T3 usage.")?;
        let requested = Instant::now();
        while requested.elapsed() < TIMEOUT {
            let message = socket
                .read()
                .map_err(|_| "T3 did not return usage in time.")?;
            if let Message::Text(text) = message
                && let Some(summary) = decode_reply(&text)?
            {
                let _ = socket.close(None);
                return Ok(summary);
            }
        }
        Err("T3 did not return usage in time.")
    }
}

pub(crate) fn check_t3_time_zone(name: &str) -> anyhow::Result<TimeZone> {
    TimeZone::get(name)
        .with_context(|| format!("{name:?} is not a time zone, such as \"America/New_York\""))
}

/// Problems of the server list, with the index of the server.
pub(crate) fn check_t3_servers(config: &T3UsageConfig) -> Vec<(Option<usize>, String)> {
    let mut problems = Vec::new();
    if !(1..=MAX_SERVERS).contains(&config.servers.len()) {
        problems.push((None, format!("use 1 to {MAX_SERVERS} servers")));
    }
    let mut seen = HashSet::new();
    for (index, server) in config.servers.iter().enumerate() {
        match endpoint(server, config.allow_http) {
            Ok(base) => {
                if !seen.insert(base) {
                    problems.push((Some(index), "this server is listed twice".into()));
                }
            }
            Err(error) => problems.push((Some(index), format!("{error:#}"))),
        }
    }
    problems
}

fn endpoint(value: &str, allow_http: bool) -> anyhow::Result<Url> {
    let url = Url::parse(value).map_err(|_| anyhow::anyhow!("expected a T3 Code server URL"))?;
    let private = match url.host() {
        Some(Host::Domain(host)) => host == "localhost" || host.ends_with(".ts.net"),
        Some(Host::Ipv4(ip)) => ip.is_loopback() || is_tailscale_address(ip.into()),
        Some(Host::Ipv6(ip)) => ip.is_loopback() || is_tailscale_address(ip.into()),
        None => false,
    };
    ensure!(
        url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none(),
        "use a T3 server origin without credentials, a path, a query or a fragment"
    );
    ensure!(
        url.scheme() == "https" || (url.scheme() == "http" && (private || allow_http)),
        "T3 usage requires HTTPS, or HTTP over loopback or Tailscale. Set allow_http = true to use HTTP on a network you trust"
    );
    Ok(url)
}

#[derive(Clone, Copy)]
struct Window {
    start: Date,
    end: Date,
    hours: Option<(OffsetDateTime, OffsetDateTime)>,
    count: usize,
}

impl Window {
    fn new(range: UsageRange, now: OffsetDateTime, zone: &TimeZone) -> Self {
        let now = now.replace_nanosecond(0).expect("valid UTC timestamp");
        let offset = |instant: OffsetDateTime| {
            let stamp =
                Timestamp::from_second(instant.unix_timestamp()).expect("current timestamp");
            UtcOffset::from_whole_seconds(zone.to_offset(stamp).seconds()).unwrap_or(UtcOffset::UTC)
        };
        let end = now.to_offset(offset(now)).date();
        let start = end - Duration::days(range.days() as i64 - 1);
        let hours = (range == UsageRange::Hours).then(|| {
            // The offset can change between midnight and now.
            let midnight = end.midnight().assume_offset(offset(now));
            let midnight = end
                .midnight()
                .assume_offset(offset(midnight))
                .to_offset(UtcOffset::UTC);
            // T3 accepts more than zero and at most 24 hours. The last hour of
            // a day with 25 hours is not counted.
            let until = now.clamp(midnight + Duration::SECOND, midnight + Duration::DAY);
            (midnight, until)
        });
        Self {
            start,
            end,
            hours,
            count: hours.map_or(range.days(), |(midnight, until)| {
                hours_since(midnight, until - Duration::SECOND)
            }),
        }
    }

    fn input(self, zone: &str) -> Value {
        let mut input = json!({
            "sinceDay": self.start.to_string(), "untilDay": self.end.to_string(),
            "timeZone": zone, "resolution": if self.hours.is_some() { "hour" } else { "day" },
        });
        if let Some((since, until)) = self.hours {
            input["sinceTime"] = json!(since.format(&Rfc3339).expect("current UTC timestamp"));
            input["untilTime"] = json!(until.format(&Rfc3339).expect("current UTC timestamp"));
        }
        input
    }

    fn index(self, bucket: &Bucket) -> Option<usize> {
        let index = match (self.hours, bucket.hour_start) {
            (Some((start, _)), Some(hour)) => {
                let elapsed = hour - start;
                if elapsed != Duration::hours(elapsed.whole_hours()) {
                    return None;
                }
                elapsed.whole_hours()
            }
            (None, None) => (bucket.day - self.start).whole_days(),
            _ => return None,
        };
        (0..self.count as i64)
            .contains(&index)
            .then_some(index as usize)
    }
}

fn decode_reply(text: &str) -> Result<Option<Summary>, &'static str> {
    let frame: Value = serde_json::from_str(text).map_err(|_| "Invalid T3 usage response.")?;
    let frames = frame
        .as_array()
        .map_or(std::slice::from_ref(&frame), Vec::as_slice);
    for frame in frames {
        if frame["_tag"] == "Defect" {
            return Err("T3 could not read usage.");
        }
        if frame["_tag"] == "Exit" && frame["requestId"] == "1" {
            if frame["exit"]["_tag"] != "Success" {
                return Err("T3 rejected the usage request.");
            }
            let value = &frame["exit"]["value"];
            if value["contractVersion"].as_u64() != Some(u64::from(USAGE_CONTRACT)) {
                return Err("The T3 server uses a different usage format.");
            }
            return Summary::deserialize(value)
                .map(Some)
                .map_err(|_| "Invalid T3 usage response.");
        }
    }
    Ok(None)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Summary {
    #[serde(with = "time::serde::rfc3339")]
    read_at: OffsetDateTime,
    time_zone: String,
    since_day: String,
    until_day: String,
    sources: Vec<Source>,
    buckets: Vec<Bucket>,
}

#[derive(Deserialize)]
struct Source {
    fingerprint: Fingerprint,
    status: SourceStatus,
}

#[derive(Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
enum SourceStatus {
    Ok,
    Partial,
    Failed,
    Missing,
}

#[derive(Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
struct Fingerprint {
    host_id: String,
    provider: String,
    resolved_home_path: String,
    volume_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Bucket {
    #[serde(with = "usage_day")]
    day: Date,
    #[serde(default, with = "time::serde::rfc3339::option")]
    hour_start: Option<OffsetDateTime>,
    provider: String,
    model: String,
    source_path: Option<String>,
    totals: T3Tokens,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct T3Tokens {
    uncached_input_tokens: u64,
    cached_input_tokens: u64,
    cache_creation_tokens: u64,
    output_tokens: u64,
}

impl From<&T3Tokens> for Tokens {
    fn from(value: &T3Tokens) -> Self {
        // T3's total excludes the separate reasoning count, which overlaps output.
        Self {
            input: value.uncached_input_tokens,
            cached: value.cached_input_tokens,
            written: value.cache_creation_tokens,
            output: value.output_tokens,
        }
    }
}

fn pool(
    window: &Window,
    zone: &TimeZone,
    time_zone: &str,
    summaries: &[Summary],
) -> Result<UsageSummary, &'static str> {
    let start = window.start.to_string();
    let end = window.end.to_string();
    if summaries.iter().any(|summary| {
        summary.time_zone != time_zone || summary.since_day != start || summary.until_day != end
    }) {
        return Err("A T3 server reported usage for a different window.");
    }

    // T3 prefers complete sources, then the newest snapshot of a shared source.
    let mut newest: Vec<_> = (0..summaries.len()).collect();
    newest.sort_by_key(|&i| std::cmp::Reverse(summaries[i].read_at));
    let mut owners = HashMap::new();
    for status in [
        SourceStatus::Ok,
        SourceStatus::Partial,
        SourceStatus::Failed,
    ] {
        for &index in &newest {
            for source in summaries[index]
                .sources
                .iter()
                .filter(|source| source.status == status)
            {
                owners
                    .entry(&source.fingerprint)
                    .or_insert((index, &source.status));
            }
        }
    }

    let mut result = UsageSummary {
        start: window.start,
        hourly_start: window.hours.map(|(start, _)| start),
        history: UsageHistory::T3(zone.clone()),
        days: vec![0; window.count],
        codex: vec![0; window.count],
        claude: vec![0; window.count],
        antigravity: vec![0; window.count],
        tokens: Some(Tokens::default()),
        incomplete: false,
    };
    let mut tokens = Tokens::default();
    let mut used = HashSet::new();
    // A newer partial scan may add buckets absent from the older complete scan.
    for supplemental in [false, true] {
        for &index in &newest {
            let summary = &summaries[index];
            for bucket in &summary.buckets {
                let mut sources = summary.sources.iter().filter(|source| {
                    source.status != SourceStatus::Missing
                        && source.fingerprint.provider == bucket.provider
                        && bucket
                            .source_path
                            .as_ref()
                            .is_none_or(|path| path == &source.fingerprint.resolved_home_path)
                });
                let source = sources.next().ok_or("A T3 usage bucket has no source.")?;
                if sources.next().is_some() {
                    return Err("A T3 usage bucket has an ambiguous source.");
                }
                let (owner, status) = owners[&source.fingerprint];
                let include = if supplemental {
                    index != owner
                        && *status == SourceStatus::Ok
                        && source.status == SourceStatus::Partial
                        && summary.read_at > summaries[owner].read_at
                } else {
                    index == owner
                };
                if !include {
                    continue;
                }

                let slot = window
                    .index(bucket)
                    .ok_or("A T3 usage bucket is outside the requested window.")?;
                let key = (
                    &source.fingerprint,
                    bucket.day,
                    bucket.hour_start,
                    &bucket.model,
                );
                if !used.insert(key) {
                    continue;
                }
                let breakdown = Tokens::from(&bucket.totals);
                let total = breakdown.total();
                tokens.add(breakdown);
                result.days[slot] = result.days[slot].saturating_add(total);
                let provider = match bucket.provider.as_str() {
                    "codex" => &mut result.codex,
                    "claude" => &mut result.claude,
                    "antigravity" => &mut result.antigravity,
                    _ => continue,
                };
                provider[slot] = provider[slot].saturating_add(total);
            }
        }
    }
    result.tokens = Some(tokens);
    Ok(result)
}
