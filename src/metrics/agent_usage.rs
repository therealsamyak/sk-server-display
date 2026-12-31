use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::env;
use std::fmt;
use std::fs::{self, File, Metadata};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use time::{Date, Duration, OffsetDateTime, UtcOffset};

use crate::config::{AiUsageConfig, T3UsageConfig};

mod proxy;
use proxy::UsageProxy;

mod t3;
use t3::T3Usage;
pub(crate) use t3::{check_t3_servers, check_t3_time_zone};

mod records;
#[cfg(test)]
mod tests;

pub(crate) use records::Tokens;
use records::{Event, Key, Parser, Provider};

type History<'a> = Cow<'a, [(OffsetDateTime, u64)]>;

const MAX_LINE_BYTES: u64 = 8 * 1024 * 1024;
const GUARD_BYTES: usize = 256;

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

/// Hours of a day so far, including the current one.
fn hours_since(midnight: OffsetDateTime, now: OffsetDateTime) -> usize {
    (now - midnight).whole_hours().max(0) as usize + 1
}

/// Hourly or daily totals, oldest first.
pub(crate) type TokenBuckets = Vec<u64>;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum UsageHistory {
    NoSessions,
    Local,
    Proxy,
    T3(jiff::tz::TimeZone),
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
    pub incomplete: bool,
}

/// Only the configured source is polled. A failed proxy stays visible.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum UsageReading {
    Local(UsageSummary),
    Proxy(Result<UsageSummary, &'static str>),
    T3(Result<UsageSummary, &'static str>),
}

impl UsageReading {
    pub fn summary(&self) -> Result<&UsageSummary, &'static str> {
        match self {
            Self::Local(summary) => Ok(summary),
            Self::Proxy(result) | Self::T3(result) => result.as_ref().map_err(|error| *error),
        }
    }

    pub fn is_empty(&self) -> bool {
        matches!(self, Self::Local(data) if data.history == UsageHistory::NoSessions && !data.incomplete)
    }
}

#[derive(Clone)]
pub(crate) struct UsageCollector {
    source: Source,
    pub range: UsageRange,
}

#[derive(Clone)]
enum Source {
    Local(Arc<Mutex<UsageReader>>),
    Proxy(Arc<UsageProxy>),
    T3(Arc<T3Usage>),
}

impl fmt::Debug for UsageCollector {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UsageCollector")
            .finish_non_exhaustive()
    }
}

impl UsageCollector {
    pub fn new(config: &AiUsageConfig) -> anyhow::Result<Self> {
        Ok(Self {
            range: config.range,
            source: match (config.proxy.clone(), config.t3.clone()) {
                (Some(config), None) => Source::Proxy(Arc::new(UsageProxy::new(config)?)),
                (None, Some(config)) => Source::T3(Arc::new(T3Usage::new(config)?)),
                (None, None) => Source::Local(Arc::default()),
                (Some(_), Some(_)) => {
                    anyhow::bail!("use only one of [ai_usage.t3] and [ai_usage.proxy]")
                }
            },
        })
    }

    /// Whether both read the same source, in any range.
    pub fn reads_same_usage(&self, other: &Self) -> bool {
        match (&self.source, &other.source) {
            (Source::Local(_), Source::Local(_)) => true,
            (Source::Proxy(a), Source::Proxy(b)) => a.reads_same_endpoint(b),
            (Source::T3(a), Source::T3(b)) => a.reads_same_servers(b),
            _ => false,
        }
    }

    pub fn read_usage(&self) -> UsageReading {
        match &self.source {
            Source::Local(reader) => UsageReading::Local(
                reader
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .read(self.range),
            ),
            Source::Proxy(proxy) => UsageReading::Proxy(proxy.read(self.range)),
            Source::T3(t3) => UsageReading::T3(t3.read(self.range)),
        }
    }
}

pub(crate) fn pair_t3_usage(
    config: T3UsageConfig,
    server: usize,
    code: &str,
) -> anyhow::Result<()> {
    T3Usage::new(config)?.pair(server, code)
}

pub(crate) fn check_t3_usage(config: T3UsageConfig) -> anyhow::Result<()> {
    let t3 = T3Usage::new(config)?;
    for range in UsageRange::ALL {
        t3.read(range).map_err(|error| anyhow::anyhow!(error))?;
        println!("T3 Usage OK · {}", range.label());
    }
    Ok(())
}

#[derive(Default)]
struct UsageReader {
    cached_totals: Option<UsageSummary>,
    headers: HashMap<PathBuf, CachedHeader>,
    files: HashMap<(Provider, PathBuf), Transcript>,
}

impl UsageReader {
    fn read(&mut self, range: UsageRange) -> UsageSummary {
        let home = dirs::home_dir();
        let codex = transcript_root("CODEX_HOME", home.as_deref(), ".codex");
        let claude = transcript_root("CLAUDE_CONFIG_DIR", home.as_deref(), ".claude")
            .map(|home| home.join("projects"));
        let now = OffsetDateTime::now_utc();
        self.read_range(
            codex.as_deref(),
            claude.as_deref(),
            local_date(now),
            range,
            now,
        )
    }

    #[cfg(test)]
    fn read_roots(
        &mut self,
        codex: Option<&Path>,
        claude: Option<&Path>,
        today: Date,
    ) -> UsageSummary {
        self.read_range(
            codex,
            claude,
            today,
            UsageRange::Week,
            OffsetDateTime::now_utc(),
        )
    }

    fn read_range(
        &mut self,
        codex: Option<&Path>,
        claude: Option<&Path>,
        today: Date,
        range: UsageRange,
        now: OffsetDateTime,
    ) -> UsageSummary {
        let hourly_start = (range == UsageRange::Hours).then(|| local_midnight(today, now));
        let start = today - Duration::days(range.days() as i64 - 1);
        let count = hourly_start.map_or(range.days(), |midnight| hours_since(midnight, now));
        // Previously pruned records must be read again when widening the range.
        if self
            .cached_totals
            .as_ref()
            .is_some_and(|old| start < old.start)
        {
            self.files.clear();
        }
        let previous_count = self.files.len();
        // Allow for the full range of timezone offsets when using filesystem timestamps.
        let modified_since = SystemTime::from((start - Duration::DAY).midnight().assume_utc());
        let mut summary = UsageSummary {
            history: UsageHistory::NoSessions,
            start,
            hourly_start,
            days: vec![0; count],
            codex: vec![0; count],
            claude: vec![0; count],
            // The app has no reader for local Antigravity sessions.
            antigravity: vec![0; count],
            tokens: Some(Tokens::default()),
            incomplete: false,
        };
        let mut older = Vec::new();
        let mut old_files = std::mem::take(&mut self.files);
        let active = codex.map(|home| home.join("sessions"));
        let archived = codex.map(|home| home.join("archived_sessions"));
        // Archived Codex sessions are finalized; active logs may end mid-write.
        for (provider, root, finalized) in [
            (Provider::Codex, active.as_deref(), false),
            (Provider::Codex, archived.as_deref(), true),
            (Provider::Claude, claude, false),
        ] {
            let Some(root) = root else {
                summary.incomplete = true;
                continue;
            };
            summary.incomplete |= !visit_transcripts(root, &mut |path, metadata| {
                if metadata.len() > 0 {
                    summary.history = UsageHistory::Local;
                }
                let modified = metadata.modified().ok();
                let size = metadata.len();
                if let Some(time) = modified.filter(|time| *time < modified_since) {
                    if provider == Provider::Codex {
                        older.push(OlderTranscript {
                            path,
                            size,
                            modified: time,
                            finalized,
                        });
                    }
                    return;
                }
                let key = (provider, path);
                let mut transcript = old_files.remove(&key).unwrap_or_default();
                if let Err(error) =
                    transcript.refresh(&key.1, provider, size, modified, start, finalized)
                {
                    summary.incomplete |= error.kind() != io::ErrorKind::NotFound;
                    return;
                }
                summary.incomplete |= transcript.incomplete || transcript.truncated_tail;
                self.files.insert(key, transcript);
            });
        }

        self.load_parents(older, old_files, &mut summary);
        // Every retained file came from old_files. Equal counts and no reads
        // therefore rule out removals, additions and replacements, including parents.
        let scan_incomplete = summary.incomplete;
        if let Some(cached) = &self.cached_totals
            && cached.start == start
            && cached.hourly_start == hourly_start
            && cached.days.len() == count
            && self.files.len() == previous_count
            && self.files.values().all(|file| file.reused)
        {
            let history = summary.history;
            summary = cached.clone();
            summary.history = history;
        } else {
            // Only fork-related incompleteness belongs to the cached totals.
            summary.incomplete = false;
            self.aggregate(&mut summary);
            self.cached_totals = Some(summary.clone());
        }
        summary.incomplete |= scan_incomplete;
        summary
    }

    fn load_parents(
        &mut self,
        older: Vec<OlderTranscript>,
        mut old_files: HashMap<(Provider, PathBuf), Transcript>,
        summary: &mut UsageSummary,
    ) {
        let start = summary.start;
        // Old rollouts can be replayed into a new fork. Read only the header
        // of older files and compare all copies of the requested parents.
        let needed: HashSet<_> = self
            .files
            .values()
            .filter(|file| !file.parser.snapshots.is_empty() || file.tail.is_some())
            .filter_map(|file| file.parser.parent)
            .collect();
        let old_headers = std::mem::take(&mut self.headers);
        for OlderTranscript {
            path,
            size,
            modified: time,
            finalized,
        } in older
        {
            if needed.is_empty() {
                break;
            }
            let Ok(session) = old_headers
                .get(&path)
                .filter(|header| header.modified == time && header.size == size)
                .map_or_else(|| codex_header(&path, size), |header| Ok(header.session))
            else {
                summary.incomplete = true;
                continue;
            };
            self.headers.insert(
                path.clone(),
                CachedHeader {
                    modified: time,
                    size,
                    session,
                },
            );
            if !session.is_some_and(|id| needed.contains(&id)) {
                continue;
            }
            let key = (Provider::Codex, path);
            let mut file = old_files.remove(&key).unwrap_or_default();
            if file
                .refresh(&key.1, key.0, size, Some(time), start, finalized)
                .is_ok()
            {
                summary.incomplete |= file.incomplete || file.truncated_tail;
                self.files.insert(key, file);
            } else {
                summary.incomplete = true;
            }
        }
    }

    fn aggregate(&self, summary: &mut UsageSummary) {
        let mut histories: HashMap<u64, Vec<History<'_>>> = HashMap::new();
        for transcript in self.files.values() {
            if let Some(id) = transcript.parser.session {
                histories.entry(id).or_default().push(transcript.history());
            }
        }
        let mut unique = HashMap::<Key, Event>::new();
        for ((provider, _), transcript) in &self.files {
            let parser = &transcript.parser;
            let parent = parser.parent.and_then(|id| histories.get(&id));
            // Compare each copy independently. A longer history may have
            // diverged sooner or contain events recorded after this fork.
            let shared = parent.map_or(0, |copies| {
                let child = transcript.history();
                copies
                    .iter()
                    .map(|history| {
                        child
                            .iter()
                            .zip(history.iter())
                            .take_while(|(child, parent)| {
                                parser.fork_anchor.is_none_or(|fork| parent.0 <= fork)
                                    && child.1 == parent.1
                            })
                            .count()
                    })
                    .max()
                    .unwrap_or(0)
            });
            for event in transcript.events.iter().chain(transcript.tail.iter()) {
                if let Some(key) = event.key {
                    if let Key::CodexSnapshot(_, timestamp, index, _) = key
                        && parser.parent.is_some()
                    {
                        if index < shared || summary.bucket(event).is_none() {
                            continue;
                        }
                        if parent.is_none() {
                            summary.incomplete = true;
                            if parser.fork_anchor.is_some_and(|anchor| timestamp <= anchor) {
                                continue;
                            }
                        }
                    }
                    unique
                        .entry(key)
                        .and_modify(|held| held.merge(*event, key))
                        .or_insert(*event);
                } else {
                    summary.add(*provider, *event);
                }
            }
        }
        for (key, event) in unique {
            summary.add(key.provider(), event);
        }
    }
}

pub(crate) fn range_total(days: &[u64]) -> u64 {
    days.iter().copied().fold(0, u64::saturating_add)
}

impl UsageSummary {
    fn bucket(&self, event: &Event) -> Option<usize> {
        let index = if let Some(start) = self.hourly_start {
            let elapsed = event.timestamp - start;
            if elapsed.is_negative() {
                return None;
            }
            elapsed.whole_hours()
        } else {
            (event.day - self.start).whole_days()
        };
        (0..self.days.len() as i64)
            .contains(&index)
            .then_some(index as usize)
    }

    fn add(&mut self, provider: Provider, event: Event) {
        let Some(index) = self.bucket(&event) else {
            return;
        };
        let provider_days = match provider {
            Provider::Codex => &mut self.codex,
            Provider::Claude => &mut self.claude,
        };
        let total = event.tokens.total();
        for days in [&mut self.days, provider_days] {
            let day = &mut days[index];
            *day = day.saturating_add(total);
        }
        self.tokens.get_or_insert_default().add(event.tokens);
    }
}

fn transcript_root(variable: &str, home: Option<&Path>, default: &str) -> Option<PathBuf> {
    env::var_os(variable)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.map(|home| home.join(default)))
}

fn local_date(timestamp: OffsetDateTime) -> Date {
    let offset = UtcOffset::local_offset_at(timestamp).unwrap_or(UtcOffset::UTC);
    timestamp.to_offset(offset).date()
}

fn local_midnight(today: Date, now: OffsetDateTime) -> OffsetDateTime {
    let offset = |at| UtcOffset::local_offset_at(at).unwrap_or(UtcOffset::UTC);
    let midnight = today.midnight();
    // The offset can change between midnight and now.
    midnight.assume_offset(offset(midnight.assume_offset(offset(now))))
}

fn codex_header(path: &Path, scanned_size: u64) -> io::Result<Option<u64>> {
    let mut line = Vec::new();
    BufReader::new(File::open(path)?)
        .take(MAX_LINE_BYTES)
        .read_until(b'\n', &mut line)?;
    if line.is_empty() && scanned_size > 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let mut parser = Parser::default();
    parser
        .parse(Provider::Codex, &line)
        .map_err(|_| io::ErrorKind::InvalidData)?;
    Ok(parser.session)
}

fn visit_transcripts(root: &Path, visit: &mut impl FnMut(PathBuf, Metadata)) -> bool {
    let mut pending = vec![root.to_path_buf()];
    let mut complete = true;
    while let Some(directory) = pending.pop() {
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => {
                complete = false;
                continue;
            }
        };
        for entry in entries {
            let Ok(entry) = entry else {
                complete = false;
                continue;
            };
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                Err(error) => {
                    complete &= error.kind() == io::ErrorKind::NotFound;
                    continue;
                }
            };
            let path = entry.path();
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "jsonl") {
                // Windows fills DirEntry metadata from the directory listing, which
                // can keep an old size while Codex appends to its open log.
                match fs::symlink_metadata(&path) {
                    Ok(metadata) => visit(path, metadata),
                    Err(error) => complete &= error.kind() == io::ErrorKind::NotFound,
                }
            }
        }
    }
    complete
}

/// A Codex transcript last modified before the chart window, read only if a fork needs it.
struct OlderTranscript {
    path: PathBuf,
    size: u64,
    modified: SystemTime,
    finalized: bool,
}

struct CachedHeader {
    modified: SystemTime,
    size: u64,
    session: Option<u64>,
}

#[derive(Default)]
struct Transcript {
    reused: bool,
    retained_since: Option<Date>,
    modified: Option<SystemTime>,
    size: u64,
    offset: u64,
    guard: u64,
    discarding_oversized_line: bool,
    parser: Parser,
    events: Vec<Event>,
    tail: Option<Event>,
    // A request can cover the tokens while its snapshot still identifies fork history.
    tail_snapshot: Option<(OffsetDateTime, u64)>,
    /// A committed line could not be read.
    incomplete: bool,
    /// The finalized file ends in a cut-off record. A later complete copy clears it.
    truncated_tail: bool,
}

impl Transcript {
    fn history(&self) -> History<'_> {
        let mut history = Cow::Borrowed(&self.parser.snapshots[..]);
        if let Some(snapshot) = self.tail_snapshot {
            history.to_mut().push(snapshot);
        }
        history
    }

    fn refresh(
        &mut self,
        path: &Path,
        provider: Provider,
        size: u64,
        modified: Option<SystemTime>,
        start: Date,
        finalized: bool,
    ) -> io::Result<()> {
        if self.retained_since != Some(start) {
            self.events.retain(|event| event.day >= start);
            self.retained_since = Some(start);
        }
        if self.modified.is_some() && self.modified == modified && self.size == size {
            self.reused = true;
            return Ok(());
        }
        self.reused = false;
        let mut file = File::open(path)?;
        if self.offset != 0 && (size <= self.size || guard(&mut file, self.offset)? != self.guard) {
            *self = Self::default();
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut reader = BufReader::new(&mut file);
        let mut line = Vec::new();
        self.tail = None;
        self.tail_snapshot = None;
        self.truncated_tail = false;
        loop {
            if self.discarding_oversized_line {
                let buffer = match reader.fill_buf() {
                    Ok(buffer) => buffer,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) => return Err(error),
                };
                if buffer.is_empty() {
                    break;
                }
                let newline = buffer.iter().position(|&byte| byte == b'\n');
                let consumed = newline.map_or(buffer.len(), |index| index + 1);
                reader.consume(consumed);
                self.offset += consumed as u64;
                self.discarding_oversized_line = newline.is_none();
                continue;
            }
            line.clear();
            let count = reader
                .by_ref()
                .take(MAX_LINE_BYTES)
                .read_until(b'\n', &mut line)? as u64;
            if count == 0 {
                break;
            }
            if line.ends_with(b"\n") {
                self.offset += count;
                match self.parser.parse(provider, &line) {
                    Ok(Some(event)) if event.day >= start => self.events.push(event),
                    Err(()) => self.incomplete = true,
                    _ => {}
                }
            } else if count == MAX_LINE_BYTES {
                self.incomplete = true;
                self.offset += count;
                self.discarding_oversized_line = true;
            } else {
                // Count a valid final JSON record; keep its state provisional until the newline arrives.
                let mut provisional = self.parser.clone();
                let tail = provisional.parse(provider, &line);
                self.tail_snapshot = provisional
                    .snapshots
                    .get(self.parser.snapshots.len())
                    .copied();
                // A finalized archive gets no more writes, so a tail that is not
                // complete JSON means truncation, even before any usage marker.
                self.truncated_tail = finalized
                    && (tail.is_err()
                        || serde_json::from_slice::<serde::de::IgnoredAny>(&line).is_err());
                self.tail = tail.ok().flatten();
                break;
            }
        }
        self.guard = guard(&mut file, self.offset)?;
        self.size = size;
        self.modified = modified;
        Ok(())
    }
}

fn guard(file: &mut File, offset: u64) -> io::Result<u64> {
    let mut buffer = [0; GUARD_BYTES];
    let len = offset.min(GUARD_BYTES as u64) as usize;
    file.seek(SeekFrom::Start(offset - len as u64))?;
    file.read_exact(&mut buffer[..len])?;
    Ok(records::hash(&buffer[..len]))
}
