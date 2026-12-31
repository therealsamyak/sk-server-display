//! Usage of the configured T3 servers, added up.

use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    net::TcpStream,
    thread,
    time::{Duration as Timeout, Instant},
};

use anyhow::{Context as _, ensure};
use jiff::tz::TimeZone;
use serde::Deserialize;
use serde_json::{Value, json};
use time::{Date, Duration, OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};
use tungstenite::{
    Error as SocketError, HandshakeError, Message, client::IntoClientRequest as _,
    handshake::client::Request, protocol::WebSocketConfig,
};
use url::Url;

use crate::config::T3UsageConfig;

use super::{
    Provider, Tokens, UsageHistory, UsageRange, UsageSummary, direct_agent, is_plain_url,
    is_safe_scheme, usage_day,
};

mod auth;

const TIMEOUT: Timeout = Timeout::from_secs(12);
const MAX_SERVERS: usize = 8;
const MAX_MESSAGE: usize = 16 * 1024 * 1024;
const USAGE_CONTRACT: u32 = 6;

pub(crate) fn pair_t3_usage(
    config: &T3UsageConfig,
    server: usize,
    code: &str,
) -> anyhow::Result<()> {
    let server = server
        .checked_sub(1)
        .and_then(|index| config.servers.get(index))
        .context("no T3 server at that position in the profile")?;
    let base = endpoint(server, config.allow_http)?;
    let path = auth::credential_path(&base).map_err(anyhow::Error::msg)?;
    auth::pair(&direct_agent(TIMEOUT), &base, code, &path).map_err(anyhow::Error::msg)
}

pub(crate) fn check_t3_usage(config: &T3UsageConfig) -> anyhow::Result<()> {
    for range in UsageRange::ALL {
        read(config, range).map_err(anyhow::Error::msg)?;
        println!("T3 Usage OK · {}", range.label());
    }
    Ok(())
}

pub(super) fn read(
    config: &T3UsageConfig,
    range: UsageRange,
) -> Result<UsageSummary, &'static str> {
    let zone = check_t3_time_zone(&config.time_zone).map_err(|_| "Invalid T3 time zone.")?;
    let now = OffsetDateTime::now_utc().truncate_to_second();
    let summary = UsageSummary::new(UsageHistory::T3(zone), range, now);
    let input = usage_request(&summary, range, now, &config.time_zone);
    let read_server = |server: &String| {
        let base = endpoint(server, config.allow_http).map_err(|_| "Invalid T3 server URL.")?;
        read_server(&base, &input)
    };
    // The total must cover all servers, so one failure fails the reading.
    let replies = thread::scope(|scope| {
        let servers = config.servers.iter();
        let tasks: Vec<_> = servers
            .map(|server| scope.spawn(move || read_server(server)))
            .collect();
        let replies = tasks.into_iter().map(|task| {
            let joined = task.join();
            joined.unwrap_or(Err("T3 usage could not be read."))
        });
        replies.collect::<Result<Vec<_>, _>>()
    })?;
    if replies.iter().any(|reply| !reply.covers(&input)) {
        return Err("A T3 server reported usage for a different window.");
    }
    add_replies(summary, &replies)
}

/// The window of an empty `summary`, as T3 takes it.
fn usage_request(
    summary: &UsageSummary,
    range: UsageRange,
    now: OffsetDateTime,
    zone: &str,
) -> Value {
    let today = summary.start + Duration::days(range.days() as i64 - 1);
    let mut input = json!({
        "sinceDay": summary.start.to_string(), "untilDay": today.to_string(),
        "timeZone": zone, "resolution": "day",
    });
    if let Some(midnight) = summary.hourly_start {
        // T3 accepts more than zero and at most 24 hours. The last hour of a day
        // with 25 hours is not counted.
        let until = now.clamp(midnight + Duration::SECOND, midnight + Duration::DAY);
        let format = |at: OffsetDateTime| at.to_offset(UtcOffset::UTC).format(&Rfc3339).ok();
        input["resolution"] = json!("hour");
        input["sinceTime"] = json!(format(midnight));
        input["untilTime"] = json!(format(until));
    }
    input
}

fn read_server(base: &Url, input: &Value) -> Result<Reply, &'static str> {
    let credentials = auth::load(&direct_agent(TIMEOUT), base, &auth::credential_path(base)?)?;
    let (request, stream) = connect(base, &credentials)?;
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE));
    let (mut socket, _) = tungstenite::client_tls_with_config(request, stream, Some(config), None)
        .map_err(|error| {
            let status = match error {
                HandshakeError::Failure(SocketError::Http(response)) => response.status().as_u16(),
                HandshakeError::Failure(_) | HandshakeError::Interrupted(_) => 0,
            };
            match status {
                401 | 403 => "T3 denied usage access. Pair the display again.",
                426 => "The T3 server uses a different connection protocol.",
                _ => "Could not connect to T3 usage.",
            }
        })?;
    let request = json!({
        "_tag": "Request", "id": "1", "tag": "server.getUsageSummary",
        "payload": input, "headers": [],
    });
    socket
        .send(Message::text(request.to_string()))
        .map_err(|_| "Could not request T3 usage.")?;
    let requested = Instant::now();
    let late = "T3 did not return usage in time.";
    while requested.elapsed() < TIMEOUT {
        if let Message::Text(text) = socket.read().map_err(|_| late)?
            && let Some(reply) = decode_reply(&text)?
        {
            socket.close(None).ok();
            return Ok(reply);
        }
    }
    Err(late)
}

/// Opens the connection, and signs the WebSocket request for it.
fn connect(
    base: &Url,
    credentials: &auth::Credentials,
) -> Result<(Request, TcpStream), &'static str> {
    let invalid = "Invalid T3 usage connection.";
    let mut url = base.join("/ws").map_err(|_| invalid)?;
    let proof = credentials.proof("GET", url.as_str(), true)?;
    let addresses = url.socket_addrs(|| None);
    let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
    url.set_scheme(scheme).map_err(|()| invalid)?;
    url.set_query(Some("orchestrationProtocol=2"));
    let mut request = url.as_str().into_client_request().map_err(|_| invalid)?;
    let authorization = format!("DPoP {}", credentials.token());
    for (name, value) in [("authorization", authorization), ("dpop", proof)] {
        let value = value.parse().map_err(|_| "Invalid T3 usage credential.")?;
        request.headers_mut().insert(name, value);
    }

    let started = Instant::now();
    let stream = addresses
        .into_iter()
        .flatten()
        .find_map(|address| {
            let left = TIMEOUT.checked_sub(started.elapsed())?;
            TcpStream::connect_timeout(&address, left).ok()
        })
        .ok_or("A T3 usage server is unreachable.")?;
    stream
        .set_read_timeout(Some(TIMEOUT))
        .and_then(|()| stream.set_write_timeout(Some(TIMEOUT)))
        .map_err(|_| "Could not open the T3 usage connection.")?;
    Ok((request, stream))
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
        let problem = match endpoint(server, config.allow_http) {
            Ok(base) if seen.insert(base.clone()) => continue,
            Ok(_) => "this server is listed twice".into(),
            Err(error) => format!("{error:#}"),
        };
        problems.push((Some(index), problem));
    }
    problems
}

fn endpoint(value: &str, allow_http: bool) -> anyhow::Result<Url> {
    let url = Url::parse(value).context("expected a T3 Code server URL")?;
    ensure!(
        is_plain_url(&url) && url.path() == "/",
        "use a T3 server origin without credentials, a path, a query or a fragment"
    );
    ensure!(
        is_safe_scheme(&url, allow_http),
        "T3 usage requires HTTPS, or HTTP over loopback or Tailscale. Set allow_http = true to use HTTP on a network you trust"
    );
    Ok(url)
}

/// Finds the usage reply in one message, which can hold several frames.
fn decode_reply(text: &str) -> Result<Option<Reply>, &'static str> {
    let invalid = "Invalid T3 usage response.";
    let message: Value = serde_json::from_str(text).map_err(|_| invalid)?;
    let frames = message
        .as_array()
        .map_or(std::slice::from_ref(&message), Vec::as_slice);
    if frames.iter().any(|frame| frame["_tag"] == "Defect") {
        return Err("T3 could not read usage.");
    }
    let is_reply = |frame: &&Value| frame["_tag"] == "Exit" && frame["requestId"] == "1";
    let Some(frame) = frames.iter().find(is_reply) else {
        return Ok(None);
    };
    if frame["exit"]["_tag"] != "Success" {
        return Err("T3 rejected the usage request.");
    }
    let reply = &frame["exit"]["value"];
    if reply["contractVersion"] != USAGE_CONTRACT {
        return Err("The T3 server uses a different usage format.");
    }
    Reply::deserialize(reply).map(Some).map_err(|_| invalid)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reply {
    #[serde(with = "time::serde::rfc3339")]
    read_at: OffsetDateTime,
    time_zone: String,
    since_day: String,
    until_day: String,
    sources: Vec<Source>,
    buckets: Vec<Bucket>,
}

impl Reply {
    fn covers(&self, input: &Value) -> bool {
        input["timeZone"] == *self.time_zone
            && input["sinceDay"] == *self.since_day
            && input["untilDay"] == *self.until_day
    }
}

#[derive(Deserialize)]
struct Source {
    fingerprint: Fingerprint,
    status: SourceStatus,
}

/// Ordered from the most to the least complete.
#[derive(Clone, Copy, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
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
    /// The separate count of reasoning tokens overlaps the output.
    totals: Tokens,
}

impl Bucket {
    fn is_from(&self, source: &Fingerprint) -> bool {
        let path = self.source_path.as_ref();
        source.provider == self.provider
            && path.is_none_or(|path| *path == source.resolved_home_path)
    }
}

/// Adds the buckets of all replies. Several servers can read the same source, so
/// only its most complete and then newest scan counts. A newer partial scan can add
/// buckets that a complete scan does not have yet.
fn add_replies(mut summary: UsageSummary, replies: &[Reply]) -> Result<UsageSummary, &'static str> {
    let rank = |reply: &Reply, source: &Source| (source.status, Reverse(reply.read_at));
    let mut best = HashMap::new();
    for reply in replies {
        for source in &reply.sources {
            let rank = rank(reply, source);
            let held = best.entry(&source.fingerprint).or_insert(rank);
            *held = rank.min(*held);
        }
    }
    let mut buckets = Vec::new();
    for reply in replies {
        for bucket in &reply.buckets {
            let is_source = |source: &&Source| {
                source.status != SourceStatus::Missing && bucket.is_from(&source.fingerprint)
            };
            let sources: Vec<_> = reply.sources.iter().filter(is_source).collect();
            let [source] = sources[..] else {
                return Err("A T3 usage bucket has no clear source.");
            };
            let rank = rank(reply, source);
            let best = best[&source.fingerprint];
            let adds_to_best = (best.0, rank.0) == (SourceStatus::Ok, SourceStatus::Partial)
                && reply.read_at > best.1.0;
            if rank == best || adds_to_best {
                buckets.push((source, rank, bucket));
            }
        }
    }
    buckets.sort_by_key(|&(_, rank, _)| rank);
    let mut counted = HashSet::new();
    for (source, _, bucket) in buckets {
        // An hourly summary has no slot for a bucket without an hour.
        let at = bucket.hour_start.unwrap_or(OffsetDateTime::UNIX_EPOCH);
        let slot = summary
            .slot(bucket.day, at)
            .ok_or("A T3 usage bucket is outside the requested window.")?;
        let hour = bucket.hour_start;
        if !counted.insert((&source.fingerprint, bucket.day, hour, &bucket.model)) {
            continue;
        }
        let provider = match bucket.provider.as_str() {
            "codex" => Some(Provider::Codex),
            "claude" => Some(Provider::Claude),
            "antigravity" => Some(Provider::Antigravity),
            _ => None,
        };
        summary.add(slot, provider, bucket.totals);
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    const ZONE: &str = "America/Los_Angeles";
    const NOW: OffsetDateTime = datetime!(2026-11-02 05:01:00 UTC);

    fn empty(range: UsageRange) -> UsageSummary {
        let zone = check_t3_time_zone(ZONE).unwrap();
        UsageSummary::new(UsageHistory::T3(zone), range, NOW)
    }

    /// Reply of a server, with one source for each provider in `buckets`: the
    /// provider, the model and the output tokens.
    fn reply(host: &str, status: &str, minute: i64, buckets: &[(&str, &str, u64)]) -> Reply {
        let sources: Vec<_> = buckets
            .iter()
            .map(|(provider, ..)| provider)
            .collect::<HashSet<_>>()
            .into_iter()
            .map(|provider| {
                json!({"status": status, "fingerprint": {
                    "hostId": host, "provider": provider, "resolvedHomePath": "home", "volumeId": null,
                }})
            })
            .collect();
        let buckets: Vec<_> = buckets
            .iter()
            .map(|(provider, model, output)| {
                json!({
                    "day": "2026-11-01", "provider": provider, "model": model, "sourcePath": "home",
                    "totals": {
                        "uncachedInputTokens": 1, "cachedInputTokens": 2, "cacheCreationTokens": 3,
                        "outputTokens": output, "reasoningTokens": output,
                    },
                })
            })
            .collect();
        let read_at = (NOW + Duration::minutes(minute)).format(&Rfc3339).unwrap();
        let value = json!({
            "contractVersion": 6, "readAt": read_at, "timeZone": ZONE,
            "sinceDay": "2026-10-03", "untilDay": "2026-11-01",
            "sources": sources, "buckets": buckets,
        });
        let frame = json!([{"_tag": "Exit", "requestId": "1",
            "exit": {"_tag": "Success", "value": value}}]);
        decode_reply(&frame.to_string()).unwrap().unwrap()
    }

    #[test]
    fn combines_hosts_and_counts_a_shared_source_once() {
        let complete = || reply("first", "ok", 0, &[("codex", "a", 12)]);
        let partial = |minute| {
            let buckets = [("codex", "a", 14), ("codex", "b", 4)];
            reply("first", "partial", minute, &buckets)
        };
        let second = || reply("second", "ok", 0, &[("codex", "a", 6)]);
        for (name, replies, total) in [
            ("two hosts", vec![complete(), second()], 30),
            (
                "newer partial scan",
                vec![partial(1), complete(), second()],
                40,
            ),
            ("older partial scan", vec![partial(-1), complete()], 18),
            ("two partial scans", vec![partial(0), partial(1)], 30),
        ] {
            let summary = add_replies(empty(UsageRange::Month), &replies).unwrap();
            assert_eq!((summary.days[28], summary.days[29]), (0, total), "{name}");
            assert_eq!(summary.codex, summary.days);
        }
    }

    #[test]
    fn a_reply_must_cover_the_requested_window() {
        let reply = reply("first", "ok", 0, &[]);
        for (range, zone, covers) in [
            (UsageRange::Month, ZONE, true),
            (UsageRange::Week, ZONE, false),
            (UsageRange::Month, "UTC", false),
        ] {
            let input = usage_request(&empty(range), range, NOW, zone);
            assert_eq!(reply.covers(&input), covers, "{range:?} {zone}");
        }
    }

    #[test]
    fn groups_usage_by_provider_and_not_by_model() {
        let providers = ["codex", "claude", "antigravity", "opencode"];
        let buckets = providers.map(|provider| (provider, "gemini-example", 4));
        let replies = [reply("first", "ok", 0, &buckets)];
        let summary = add_replies(empty(UsageRange::Week), &replies).unwrap();
        assert_eq!(summary.days[6], 40);
        for days in [&summary.codex, &summary.claude, &summary.antigravity] {
            assert_eq!(days[6], 10);
        }
    }

    #[test]
    fn hourly_window_stays_within_the_limits_of_t3() {
        let hours = empty(UsageRange::Hours);
        let midnight = hours.hourly_start.unwrap();
        for (elapsed, until) in [
            (Duration::ZERO, "2026-11-01T07:00:01Z"),
            (Duration::minutes(61), "2026-11-01T08:01:00Z"),
            (Duration::minutes(24 * 60 + 30), "2026-11-02T07:00:00Z"),
        ] {
            let input = usage_request(&hours, UsageRange::Hours, midnight + elapsed, ZONE);
            assert_eq!(input["sinceDay"], "2026-11-01");
            assert_eq!(input["untilDay"], "2026-11-01");
            assert_eq!(input["sinceTime"], "2026-11-01T07:00:00Z");
            assert_eq!(input["untilTime"], until);
        }
        let mut reply = reply("first", "ok", 0, &[("codex", "model-a", 12)]);
        assert!(add_replies(hours.clone(), std::slice::from_ref(&reply)).is_err());
        reply.buckets[0].hour_start = Some(datetime!(2026-11-02 05:00 UTC));
        assert_eq!(add_replies(hours, &[reply]).unwrap().days[22], 18);
    }

    #[test]
    fn rejects_an_unknown_usage_format() {
        let frame = json!({"_tag": "Exit", "requestId": "1", "exit": {
            "_tag": "Success", "value": {"contractVersion": 7},
        }});
        let error = decode_reply(&frame.to_string()).err();
        assert_eq!(error, Some("The T3 server uses a different usage format."));
    }
}
