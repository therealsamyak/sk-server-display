//! Usage records in the transcripts of Codex and Claude Code.

use std::hash::{BuildHasher as _, BuildHasherDefault, DefaultHasher, Hash};

use serde::Deserialize;
use serde_json::Value;
use time::{Date, OffsetDateTime, format_description::well_known::Rfc3339};

use super::{LocalRecords, Provider, UsageHistory};

/// Token counts by type. `input` excludes cache reads and writes. A proxy uses the
/// short names, and T3 the long ones.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq)]
pub(crate) struct Tokens {
    #[serde(alias = "uncachedInputTokens")]
    pub input: u64,
    #[serde(alias = "outputTokens")]
    pub output: u64,
    #[serde(rename = "cache_read", alias = "cachedInputTokens")]
    pub cached: u64,
    #[serde(default, rename = "cache_write", alias = "cacheCreationTokens")]
    pub written: u64,
}

impl Tokens {
    pub(crate) fn total(self) -> u64 {
        [self.output, self.cached, self.written]
            .into_iter()
            .fold(self.input, u64::saturating_add)
    }

    pub(super) fn add(&mut self, other: Self) {
        for (sum, count) in [
            (&mut self.input, other.input),
            (&mut self.output, other.output),
            (&mut self.cached, other.cached),
            (&mut self.written, other.written),
        ] {
            *sum = sum.saturating_add(count);
        }
    }

    /// The input count of Codex includes the cached tokens.
    fn codex(usage: &Value) -> Option<Self> {
        let input = usage["input_tokens"].as_u64()?;
        let cached = count(usage, "cached_input_tokens").min(input);
        let written = count(usage, "cache_write_input_tokens").min(input - cached);
        Some(Self {
            input: input - cached - written,
            output: usage["output_tokens"].as_u64()?,
            cached,
            written,
        })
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

/// Tokens of one request.
#[derive(Clone, Copy)]
pub(super) struct Event {
    pub provider: Provider,
    /// Equal in all copies of a record.
    pub id: Option<u64>,
    /// Position of a Codex snapshot in its session.
    pub snapshot: Option<usize>,
    pub day: Date,
    pub at: OffsetDateTime,
    pub tokens: Tokens,
}

impl Event {
    fn new(provider: Provider, id: Option<u64>, at: OffsetDateTime, tokens: Tokens) -> Self {
        let offset = UsageHistory::Local(LocalRecords::Complete).offset_at(at);
        Self {
            provider,
            id,
            snapshot: None,
            day: at.to_offset(offset).date(),
            at,
            tokens,
        }
    }

    /// Joins a copy: the earliest time, and the most complete count. Claude Code
    /// writes a message again while its output grows.
    pub fn merge(&mut self, copy: &Self) {
        self.day = self.day.min(copy.day);
        self.at = self.at.min(copy.at);
        let detail = |tokens: &Tokens| (tokens.total(), tokens.cached, tokens.written);
        self.tokens = std::cmp::max_by_key(self.tokens, copy.tokens, detail);
    }
}

/// A line that must have usage, but cannot be read.
#[derive(Debug)]
pub(super) struct Unreadable;

pub(super) enum Parser {
    Claude,
    Codex(CodexSession),
}

impl Parser {
    pub fn parse(&mut self, line: &[u8]) -> Result<Option<Event>, Unreadable> {
        let line = std::str::from_utf8(line).map_err(|_| Unreadable)?;
        let markers: &[&str] = match self {
            Self::Claude => &["\"usage\""],
            Self::Codex(_) => &[
                "\"token_count\"",
                "\"session_meta\"",
                "\"token_usage_record\"",
                "\"turn_context\"",
            ],
        };
        // Most lines have no usage, so do not parse them.
        if !markers.iter().any(|marker| line.contains(marker)) {
            return Ok(None);
        }
        let record = serde_json::from_str(line).map_err(|_| Unreadable)?;
        match self {
            Self::Claude => claude_event(&record),
            Self::Codex(session) => session.read_record(&record),
        }
    }

    pub fn codex(&self) -> Option<&CodexSession> {
        match self {
            Self::Claude => None,
            Self::Codex(session) => Some(session),
        }
    }
}

fn claude_event(record: &Value) -> Result<Option<Event>, Unreadable> {
    let message = &record["message"];
    let usage = &message["usage"];
    if record["type"] != "assistant" || !usage.is_object() || message["model"] == "<synthetic>" {
        return Ok(None);
    }
    let ids = [text(&message["id"]), text(&record["requestId"])];
    let id = if ids == [None, None] {
        text(&record["uuid"]).map(hash)
    } else {
        Some(hash(ids))
    };
    let tokens = Tokens::claude(usage);
    Ok(Some(Event::new(
        Provider::Claude,
        id,
        timestamp(record)?,
        tokens,
    )))
}

/// Codex writes the tokens of each request in a usage record. Older versions
/// write only snapshots of a running total. A fork starts with a copy of the
/// snapshots of its parent, with new times.
#[derive(Default)]
pub(super) struct CodexSession {
    pub id: Option<String>,
    pub parent: Option<String>,
    pub forked_at: Option<OffsetDateTime>,
    /// Time and content of each snapshot, also of those with a usage record.
    pub snapshots: Vec<(OffsetDateTime, u64)>,
    saw_header: bool,
    /// Usage records cover the snapshots of this turn.
    has_usage_records: bool,
    /// Tokens of the last snapshot: of its request, and in total.
    last_snapshot: Option<(Tokens, Option<Tokens>)>,
}

impl CodexSession {
    /// Number of snapshots at the start of this fork that are copies from `parent`.
    /// The parent can continue after the fork with equal numbers.
    pub fn copied_snapshots(&self, parent: &Self) -> usize {
        let pairs = self.snapshots.iter().zip(&parent.snapshots);
        pairs
            .take_while(|((_, own), (at, content))| {
                own == content && self.forked_at.is_none_or(|fork| *at <= fork)
            })
            .count()
    }

    fn read_record(&mut self, record: &Value) -> Result<Option<Event>, Unreadable> {
        let payload = &record["payload"];
        match record["type"].as_str() {
            // A fork also has a copy of the header of its parent.
            Some("session_meta") if !self.saw_header => {
                self.saw_header = true;
                let id = text(&payload["id"]).or(text(&payload["session_id"]));
                self.id = id.map(str::to_owned);
                let spawn = &payload["source"]["subagent"]["thread_spawn"];
                let parent = text(&payload["forked_from_id"]).or(text(&spawn["parent_thread_id"]));
                self.parent = parent.map(str::to_owned);
                self.forked_at = timestamp(record).ok();
            }
            Some("turn_context") => self.has_usage_records = false,
            Some("token_usage_record") => return self.read_usage_record(record),
            _ if payload["type"] == "token_count" => return self.read_snapshot(record),
            _ => {}
        }
        Ok(None)
    }

    fn read_usage_record(&mut self, record: &Value) -> Result<Option<Event>, Unreadable> {
        let payload = &record["payload"];
        let Some(response) = text(&payload["response_id"]) else {
            return Ok(None);
        };
        let session = self.id.as_deref();
        let thread = text(&payload["thread_id"]).or(session);
        if session.is_some() && thread != session {
            return Ok(None);
        }
        let tokens = Tokens::codex(&payload["usage"]).ok_or(Unreadable)?;
        let id = Some(hash(("record", thread, response)));
        let event = Event::new(Provider::Codex, id, timestamp(record)?, tokens);
        self.has_usage_records = true;
        Ok(Some(event))
    }

    fn read_snapshot(&mut self, record: &Value) -> Result<Option<Event>, Unreadable> {
        let info = &record["payload"]["info"];
        let usage = &info["last_token_usage"];
        if usage.is_null() {
            return Ok(None);
        }
        let at = timestamp(record)?;
        let tokens = Tokens::codex(usage).ok_or(Unreadable)?;
        let total = Tokens::codex(&info["total_token_usage"]);
        // Two requests can have equal tokens while the running total grows.
        let is_repeated = match (self.last_snapshot, total) {
            (Some((_, Some(last))), Some(total)) => last == total,
            (last, _) => last.is_some_and(|(last, _)| last == tokens),
        };
        self.last_snapshot = Some((tokens, total));
        if is_repeated || tokens.total() == 0 {
            return Ok(None);
        }
        let content = hash((tokens, total));
        let index = self.snapshots.len();
        self.snapshots.push((at, content));
        if self.has_usage_records {
            return Ok(None);
        }
        let session = self.id.as_deref();
        let id = session.map(|session| hash(("snapshot", session, at, index, content)));
        let mut event = Event::new(Provider::Codex, id, at, tokens);
        event.snapshot = Some(index);
        Ok(Some(event))
    }
}

fn text(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.is_empty())
}

fn timestamp(record: &Value) -> Result<OffsetDateTime, Unreadable> {
    let text = text(&record["timestamp"]).ok_or(Unreadable)?;
    OffsetDateTime::parse(text, &Rfc3339).map_err(|_| Unreadable)
}

fn count(usage: &Value, name: &str) -> u64 {
    usage[name].as_u64().unwrap_or(0)
}

pub(super) fn hash(value: impl Hash) -> u64 {
    BuildHasherDefault::<DefaultHasher>::default().hash_one(value)
}
