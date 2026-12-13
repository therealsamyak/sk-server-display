use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs::{self, File, Metadata};
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use time::{Date, Duration, OffsetDateTime, UtcOffset};

mod records;
#[cfg(test)]
mod tests;

use records::{Event, Key, Parser, Provider};

const MAX_LINE_BYTES: u64 = 8 * 1024 * 1024;
const GUARD_BYTES: usize = 256;

#[derive(Clone, Debug)]
pub(crate) struct UsageSummary {
    pub today: u64,
    pub week: u64,
    pub start: Date,
    pub days: [u64; 7],
    pub codex: u64,
    pub claude: u64,
    pub cached: u64,
    pub incomplete: bool,
}

#[derive(Default)]
pub(crate) struct UsageReader {
    headers: HashMap<PathBuf, (SystemTime, Option<u64>)>,
    files: HashMap<(Provider, PathBuf), Transcript>,
}

impl UsageReader {
    pub(crate) fn read(&mut self) -> UsageSummary {
        let home = dirs::home_dir();
        let codex = transcript_root("CODEX_HOME", home.as_deref(), ".codex");
        let claude = transcript_root("CLAUDE_CONFIG_DIR", home.as_deref(), ".claude")
            .map(|home| home.join("projects"));
        self.read_roots(
            codex.as_deref(),
            claude.as_deref(),
            local_date(OffsetDateTime::now_utc()),
        )
    }

    fn read_roots(
        &mut self,
        codex: Option<&Path>,
        claude: Option<&Path>,
        today: Date,
    ) -> UsageSummary {
        let start = today - Duration::days(6);
        // Allow for the full range of timezone offsets when using filesystem timestamps.
        let modified_since = SystemTime::from((start - Duration::DAY).midnight().assume_utc());
        let mut summary = UsageSummary {
            start,
            today: 0,
            week: 0,
            days: [0; 7],
            codex: 0,
            claude: 0,
            cached: 0,
            incomplete: false,
        };
        let mut older = Vec::new();
        let mut old_files = std::mem::take(&mut self.files);
        let active = codex.map(|home| home.join("sessions"));
        let archived = codex.map(|home| home.join("archived_sessions"));
        for (provider, root) in [
            (Provider::Codex, active.as_deref()),
            (Provider::Codex, archived.as_deref()),
            (Provider::Claude, claude),
        ] {
            let Some(root) = root else {
                summary.incomplete = true;
                continue;
            };
            summary.incomplete |= !visit_transcripts(root, &mut |path, metadata| {
                let modified = metadata.modified().ok();
                if let Some(time) = modified.filter(|time| *time < modified_since) {
                    if provider == Provider::Codex {
                        older.push((path, metadata, time));
                    }
                    return;
                }
                let key = (provider, path);
                let mut transcript = old_files.remove(&key).unwrap_or_default();
                if transcript
                    .refresh(&key.1, provider, &metadata, modified, start)
                    .is_err()
                {
                    summary.incomplete = true;
                    return;
                }
                summary.incomplete |= transcript.incomplete;
                transcript.events.retain(|event| event.day >= start);
                self.files.insert(key, transcript);
            });
        }

        self.load_parents(older, old_files, &mut summary);
        self.aggregate(&mut summary);
        summary.today = summary.days[6];
        summary.week = summary.days.iter().copied().fold(0, u64::saturating_add);
        summary
    }

    fn load_parents(
        &mut self,
        older: Vec<(PathBuf, Metadata, SystemTime)>,
        mut old_files: HashMap<(Provider, PathBuf), Transcript>,
        summary: &mut UsageSummary,
    ) {
        let start = summary.start;
        // Old rollouts can be replayed into a new fork. Read only the header
        // of older files until we have located the requested parent histories.
        let mut needed: HashSet<_> = self
            .files
            .values()
            .filter(|file| !file.parser.snapshots.is_empty() || file.tail.is_some())
            .filter_map(|file| file.parser.parent)
            .collect();
        for file in self.files.values() {
            if let Some(id) = file.parser.session {
                needed.remove(&id);
            }
        }
        let old_headers = std::mem::take(&mut self.headers);
        for (path, metadata, time) in older {
            if needed.is_empty() {
                break;
            }
            let id = old_headers
                .get(&path)
                .filter(|(stamp, _)| *stamp == time)
                .map(|(_, id)| *id)
                .unwrap_or_else(|| codex_header(&path));
            self.headers.insert(path.clone(), (time, id));
            if !id.is_some_and(|id| needed.contains(&id)) {
                continue;
            }
            let key = (Provider::Codex, path);
            let mut file = old_files.remove(&key).unwrap_or_default();
            if file
                .refresh(&key.1, key.0, &metadata, Some(time), start)
                .is_ok()
            {
                if let Some(id) = file.parser.session {
                    needed.remove(&id);
                }
                summary.incomplete |= file.incomplete;
                file.events.retain(|event| event.day >= start);
                self.files.insert(key, file);
            }
        }
    }

    fn aggregate(&self, summary: &mut UsageSummary) {
        let mut histories: HashMap<u64, Cow<'_, [(OffsetDateTime, u64)]>> = HashMap::new();
        for transcript in self.files.values() {
            if let Some(id) = transcript.parser.session {
                let history = transcript.history();
                let longest = histories.entry(id).or_default();
                if history.len() > longest.len() {
                    *longest = history;
                }
            }
        }
        let mut unique = HashMap::<Key, Event>::new();
        for ((provider, _), transcript) in &self.files {
            let parser = &transcript.parser;
            let parent = parser.parent.and_then(|id| histories.get(&id));
            let eligible = parent.map(|history| {
                let end = parser.fork_anchor.map_or(history.len(), |fork| {
                    history
                        .iter()
                        .position(|(time, _)| *time > fork)
                        .unwrap_or(history.len())
                });
                &history[..end]
            });
            let shared = eligible.map_or(0, |history| {
                parser
                    .snapshots
                    .iter()
                    .zip(history.iter())
                    .take_while(|(child, parent)| child.1 == parent.1)
                    .count()
            });
            for event in transcript.events.iter().chain(transcript.tail.iter()) {
                if let Some(key) = event.key {
                    if let Key::CodexSnapshot(_, _, index, fingerprint) = key
                        && parser.parent.is_some()
                    {
                        // An unterminated final line is parsed provisionally, so
                        // its fingerprint may not yet be in the saved sequence.
                        if index <= shared
                            && eligible
                                .and_then(|history| history.get(index))
                                .map(|entry| entry.1)
                                == Some(fingerprint)
                        {
                            continue;
                        }
                        summary.incomplete |= parent.is_none();
                    }
                    unique
                        .entry(key)
                        .and_modify(|held| held.merge(*event))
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

impl UsageSummary {
    fn add(&mut self, provider: Provider, event: Event) {
        let index = (event.day - self.start).whole_days();
        if !(0..7).contains(&index) {
            return;
        }
        let total = event.tokens.total();
        self.days[index as usize] = self.days[index as usize].saturating_add(total);
        if index == 6 {
            let provider_total = match provider {
                Provider::Codex => &mut self.codex,
                Provider::Claude => &mut self.claude,
            };
            *provider_total = provider_total.saturating_add(total);
            self.cached = self.cached.saturating_add(event.tokens.cached);
        }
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

fn codex_header(path: &Path) -> Option<u64> {
    let mut line = Vec::new();
    BufReader::new(File::open(path).ok()?)
        .take(MAX_LINE_BYTES)
        .read_until(b'\n', &mut line)
        .ok()?;
    let mut parser = Parser::default();
    parser.parse(Provider::Codex, &line).ok()?;
    parser.session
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
            let Ok(kind) = entry.file_type() else {
                complete = false;
                continue;
            };
            let path = entry.path();
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "jsonl") {
                match entry.metadata() {
                    Ok(metadata) => visit(path, metadata),
                    Err(_) => complete = false,
                }
            }
        }
    }
    complete
}

#[derive(Default)]
struct Transcript {
    modified: Option<SystemTime>,
    size: u64,
    offset: u64,
    guard: u64,
    parser: Parser,
    events: Vec<Event>,
    tail: Option<Event>,
    incomplete: bool,
}

impl Transcript {
    fn history(&self) -> Cow<'_, [(OffsetDateTime, u64)]> {
        let mut history = Cow::Borrowed(&self.parser.snapshots[..]);
        if let Some(Key::CodexSnapshot(_, time, _, fingerprint)) =
            self.tail.and_then(|event| event.key)
        {
            history.to_mut().push((time, fingerprint));
        }
        history
    }

    fn refresh(
        &mut self,
        path: &Path,
        provider: Provider,
        metadata: &Metadata,
        modified: Option<SystemTime>,
        start: Date,
    ) -> io::Result<()> {
        if self.modified.is_some() && self.modified == modified && self.size == metadata.len() {
            return Ok(());
        }
        let mut file = File::open(path)?;
        if self.offset != 0
            && (metadata.len() <= self.size || guard(&mut file, self.offset)? != self.guard)
        {
            *self = Self::default();
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut reader = BufReader::new(&mut file);
        let mut line = Vec::new();
        self.tail = None;
        loop {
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
                let skipped = reader.skip_until(b'\n')? as u64;
                self.incomplete = true;
                self.offset += count + skipped;
            } else {
                // Count a valid final JSON record; keep its state provisional until the newline arrives.
                self.tail = self.parser.clone().parse(provider, &line).ok().flatten();
                break;
            }
        }
        self.guard = guard(&mut file, self.offset)?;
        self.size = metadata.len();
        self.modified = modified;
        Ok(())
    }
}

fn guard(file: &mut File, offset: u64) -> io::Result<u64> {
    let mut buffer = [0; GUARD_BYTES];
    let len = offset.min(GUARD_BYTES as u64) as usize;
    file.seek(SeekFrom::Start(offset - len as u64))?;
    file.read_exact(&mut buffer[..len])?;
    Ok(BuildHasherDefault::<DefaultHasher>::default().hash_one(&buffer[..len]))
}
