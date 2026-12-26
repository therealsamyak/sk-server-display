use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher, Hash};

use serde::Deserialize;
use serde_json::Value;
use time::format_description::well_known::Rfc3339;
use time::{Date, OffsetDateTime};

use super::local_date;

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub(super) enum Provider {
    Codex,
    Claude,
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub(super) enum Key {
    CodexSnapshot(u64, OffsetDateTime, usize, u64),
    CodexRequest(Option<u64>, u64),
    Claude(u64),
}

impl Key {
    pub(super) fn provider(self) -> Provider {
        match self {
            Self::CodexSnapshot(..) | Self::CodexRequest(..) => Provider::Codex,
            Self::Claude(_) => Provider::Claude,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Event {
    pub key: Option<Key>,
    pub day: Date,
    pub timestamp: OffsetDateTime,
    pub tokens: Tokens,
}

impl Event {
    fn new(timestamp: OffsetDateTime, tokens: Tokens, key: Option<Key>) -> Self {
        Self {
            key,
            day: local_date(timestamp),
            timestamp,
            tokens,
        }
    }

    pub(super) fn merge(&mut self, copy: Self, key: Key) {
        self.day = self.day.min(copy.day);
        self.timestamp = self.timestamp.min(copy.timestamp);
        self.tokens = self.tokens.merge(copy.tokens, key);
    }
}

/// Token counts by type. `input` excludes cache reads and writes.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq)]
pub(crate) struct Tokens {
    pub input: u64,
    pub output: u64,
    #[serde(rename = "cache_read")]
    pub cached: u64,
    #[serde(default, rename = "cache_write")]
    pub written: u64,
}

impl Tokens {
    pub(crate) fn total(self) -> u64 {
        self.input
            .saturating_add(self.output)
            .saturating_add(self.cached)
            .saturating_add(self.written)
    }

    pub(super) fn add(&mut self, other: Self) {
        self.input = self.input.saturating_add(other.input);
        self.output = self.output.saturating_add(other.output);
        self.cached = self.cached.saturating_add(other.cached);
        self.written = self.written.saturating_add(other.written);
    }

    fn codex(usage: &Value) -> Option<Self> {
        let input = usage.get("input_tokens")?.as_u64()?;
        let output = usage.get("output_tokens")?.as_u64()?;
        Some(Self::split_codex_input(
            input,
            output,
            count(usage, "cached_input_tokens"),
            count(usage, "cache_write_input_tokens"),
        ))
    }

    fn split_codex_input(input: u64, output: u64, cached: u64, written: u64) -> Self {
        let cached = cached.min(input);
        let written = written.min(input - cached);
        Self {
            input: input - cached - written,
            output,
            cached,
            written,
        }
    }

    fn codex_input(self) -> u64 {
        self.input + self.cached + self.written
    }

    fn merge(self, copy: Self, key: Key) -> Self {
        let output = self.output.max(copy.output);
        let cached = self.cached.max(copy.cached);
        let written = self.written.max(copy.written);
        if matches!(key, Key::CodexRequest(..)) {
            // Copies can report different cache breakdowns of the same input budget.
            return Self::split_codex_input(
                self.codex_input().max(copy.codex_input()),
                output,
                cached,
                written,
            );
        }
        Self {
            input: self.input.max(copy.input),
            output,
            cached,
            written,
        }
    }

    fn claude(usage: &Value) -> Self {
        Self {
            input: count(usage, "input_tokens"),
            output: count(usage, "output_tokens"),
            cached: count(usage, "cache_read_input_tokens"),
            written: count(usage, "cache_creation_input_tokens"),
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct Parser {
    pub session: Option<u64>,
    pub parent: Option<u64>,
    pub snapshots: Vec<(OffsetDateTime, u64)>,
    saw_session: bool,
    pub fork_anchor: Option<OffsetDateTime>,
    ledger_active: bool,
    last_snapshot: Option<Tokens>,
    cumulative: Option<Tokens>,
}

impl Parser {
    pub(super) fn parse(&mut self, provider: Provider, line: &[u8]) -> Result<Option<Event>, ()> {
        let line = std::str::from_utf8(line).map_err(|_| ())?;
        let markers: &[&str] = match provider {
            Provider::Codex => &[
                "\"token_count\"",
                "\"session_meta\"",
                "\"token_usage_record\"",
                "\"turn_context\"",
            ],
            Provider::Claude => &["\"usage\""],
        };
        if !markers.iter().any(|marker| line.contains(marker)) {
            return Ok(None);
        }
        let record: Value = serde_json::from_str(line).map_err(|_| ())?;
        match provider {
            Provider::Codex => self.codex(&record),
            Provider::Claude => claude(&record),
        }
    }

    fn codex(&mut self, record: &Value) -> Result<Option<Event>, ()> {
        let payload = &record["payload"];
        match record["type"].as_str() {
            Some("session_meta") => {
                if !self.saw_session {
                    self.saw_session = true;
                    self.session = payload["id"]
                        .as_str()
                        .or_else(|| payload["session_id"].as_str())
                        .map(hash);
                    self.parent = payload["forked_from_id"]
                        .as_str()
                        .or_else(|| {
                            payload["source"]["subagent"]["thread_spawn"]["parent_thread_id"]
                                .as_str()
                        })
                        .map(hash);
                    if self.parent.is_some() {
                        self.fork_anchor = timestamp(record);
                    }
                }
                Ok(None)
            }
            Some("turn_context") => {
                self.ledger_active = false;
                Ok(None)
            }
            Some("token_usage_record") => {
                let Some(response) = payload["response_id"].as_str().filter(|id| !id.is_empty())
                else {
                    return Ok(None);
                };
                let thread = payload["thread_id"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .map(hash);
                if matches!((self.session, thread), (Some(session), Some(id)) if session != id) {
                    return Ok(None);
                }
                let timestamp = timestamp(record).ok_or(())?;
                let tokens = Tokens::codex(&payload["usage"]).ok_or(())?;
                self.ledger_active = true;
                Ok(Some(Event::new(
                    timestamp,
                    tokens,
                    Some(Key::CodexRequest(thread.or(self.session), hash(response))),
                )))
            }
            _ if payload["type"] == "token_count" => self.codex_snapshot(record, payload),
            _ => Ok(None),
        }
    }

    fn codex_snapshot(&mut self, record: &Value, payload: &Value) -> Result<Option<Event>, ()> {
        let info = &payload["info"];
        let last = &info["last_token_usage"];
        if last.is_null() {
            return Ok(None);
        }
        let timestamp = timestamp(record).ok_or(())?;
        let tokens = Tokens::codex(last).ok_or(())?;
        let cumulative = Tokens::codex(&info["total_token_usage"]);
        // Equal requests can have identical deltas while the cumulative counter advances.
        let duplicate = match (self.cumulative, cumulative) {
            (Some(previous), Some(current)) => previous == current,
            _ => self.last_snapshot == Some(tokens),
        };
        self.cumulative = cumulative;
        self.last_snapshot = Some(tokens);
        if duplicate || tokens.total() == 0 {
            return Ok(None);
        }
        // Forks can replay turn contexts and retimestamp every snapshot. Keep
        // the original sequence including snapshots covered by request records.
        let fingerprint = hash((tokens, cumulative));
        let index = self.snapshots.len();
        self.snapshots.push((timestamp, fingerprint));
        if self.ledger_active {
            return Ok(None);
        }
        let key = self
            .session
            .map(|session| Key::CodexSnapshot(session, timestamp, index, fingerprint));
        Ok(Some(Event::new(timestamp, tokens, key)))
    }
}

fn claude(record: &Value) -> Result<Option<Event>, ()> {
    let message = &record["message"];
    let usage = &message["usage"];
    if record["type"] != "assistant" || !usage.is_object() || message["model"] == "<synthetic>" {
        return Ok(None);
    }
    let timestamp = timestamp(record).ok_or(())?;
    let message_id = message["id"].as_str().filter(|id| !id.is_empty());
    let request_id = record["requestId"].as_str().filter(|id| !id.is_empty());
    let key = if message_id.is_some() || request_id.is_some() {
        Some(Key::Claude(hash((message_id, request_id))))
    } else {
        record["uuid"].as_str().map(|uuid| Key::Claude(hash(uuid)))
    };
    Ok(Some(Event::new(timestamp, Tokens::claude(usage), key)))
}

fn timestamp(record: &Value) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(record["timestamp"].as_str()?, &Rfc3339).ok()
}

fn count(record: &Value, name: &str) -> u64 {
    record[name].as_u64().unwrap_or(0)
}

pub(super) fn hash(value: impl Hash) -> u64 {
    BuildHasherDefault::<DefaultHasher>::default().hash_one(value)
}
