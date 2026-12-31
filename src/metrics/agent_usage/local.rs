//! Usage from the transcripts of Codex and Claude Code on this computer.

use std::{
    collections::{HashMap, HashSet},
    env,
    fs::{self, File},
    io::{self, BufRead, BufReader, Read as _, Seek as _, SeekFrom},
    path::{Path, PathBuf},
    time::SystemTime,
};

use time::{Duration, OffsetDateTime};

use super::{
    LocalRecords, UsageHistory, UsageRange, UsageSummary,
    records::{CodexSession, Event, Parser, Unreadable},
};

const MAX_LINE_BYTES: u64 = 8 * 1024 * 1024;

/// Reads only what the transcripts gained since the last poll.
#[derive(Default)]
pub struct UsageReader {
    transcripts: HashMap<PathBuf, Transcript>,
}

/// Folders of the agents. Archived Codex sessions get no more records.
#[derive(Clone, Copy, PartialEq)]
enum Folder {
    CodexSessions,
    CodexArchive,
    Claude,
}

struct TranscriptFile {
    path: PathBuf,
    folder: Folder,
    size: u64,
    modified: SystemTime,
}

impl UsageReader {
    pub(super) fn read(&mut self, range: UsageRange) -> UsageSummary {
        let home = |variable, default| {
            env::var_os(variable)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
                .or_else(|| dirs::home_dir().map(|home| home.join(default)))
        };
        self.read_homes(
            home("CODEX_HOME", ".codex").as_deref(),
            home("CLAUDE_CONFIG_DIR", ".claude").as_deref(),
            range,
            OffsetDateTime::now_utc(),
        )
    }

    fn read_homes(
        &mut self,
        codex: Option<&Path>,
        claude: Option<&Path>,
        range: UsageRange,
        now: OffsetDateTime,
    ) -> UsageSummary {
        let mut files = Vec::new();
        let mut complete = true;
        for (home, name, folder) in [
            (codex, "sessions", Folder::CodexSessions),
            (codex, "archived_sessions", Folder::CodexArchive),
            (claude, "projects", Folder::Claude),
        ] {
            let find = |home: &Path| find_transcripts(&home.join(name), folder, &mut files);
            complete &= home.is_some_and(find);
        }
        let has_sessions = files.iter().any(|file| file.size > 0);

        let history = UsageHistory::Local(LocalRecords::Complete);
        let mut summary = UsageSummary::new(history, range, now);
        // One day more allows for all time zones.
        let since = (summary.start - Duration::DAY).midnight().assume_utc();
        let (recent, older): (Vec<_>, Vec<_>) = files
            .into_iter()
            .partition(|file| file.modified >= SystemTime::from(since));
        let mut known = std::mem::take(&mut self.transcripts);
        for file in recent {
            complete &= self.load(file, &mut known);
        }
        // A recent fork repeats the snapshots of its parent, which can be older.
        // Codex ends the file name of a session with its ID.
        let sessions = self.sessions().filter(|fork| !fork.snapshots.is_empty());
        let parents: HashSet<_> = sessions.filter_map(|fork| fork.parent.clone()).collect();
        let is_parent = |file: &TranscriptFile| {
            let name = file.path.file_stem().unwrap_or_default().to_string_lossy();
            file.folder != Folder::Claude && parents.iter().any(|id| name.ends_with(id.as_str()))
        };
        for file in older.into_iter().filter(is_parent) {
            complete &= self.load(file, &mut known);
        }

        complete &= self.add_events(&mut summary);
        summary.history = UsageHistory::Local(match (complete, has_sessions) {
            (false, _) => LocalRecords::Incomplete,
            (true, true) => LocalRecords::Complete,
            (true, false) => LocalRecords::NoSessions,
        });
        summary
    }

    /// Reads the new records of a file. Returns `false` if some are unreadable.
    fn load(&mut self, file: TranscriptFile, known: &mut HashMap<PathBuf, Transcript>) -> bool {
        let known = known.remove(&file.path);
        let mut transcript = known.unwrap_or_else(|| Transcript::new(file.folder));
        let result = transcript.read_new_records(&file);
        let complete = is_read_or_gone(&result)
            && !transcript.has_unreadable_record
            && !(transcript.has_cut_line && file.folder == Folder::CodexArchive);
        if result.is_ok() {
            self.transcripts.insert(file.path, transcript);
        }
        complete
    }

    fn sessions(&self) -> impl Iterator<Item = &CodexSession> {
        let transcripts = self.transcripts.values();
        transcripts.filter_map(|transcript| transcript.parser.codex())
    }

    /// Adds each request once. Returns `false` if the parent of a fork is missing,
    /// so that the count of the fork is uncertain.
    fn add_events(&self, summary: &mut UsageSummary) -> bool {
        // A session can have several copies, and one can be longer than another.
        let mut copies = HashMap::<&str, Vec<&CodexSession>>::new();
        for session in self.sessions() {
            if let Some(id) = &session.id {
                copies.entry(id).or_default().push(session);
            }
        }
        let mut complete = true;
        let mut unique = HashMap::<u64, Event>::new();
        let mut unnamed = Vec::new();
        for transcript in self.transcripts.values() {
            let fork = transcript.parser.codex().filter(|it| it.parent.is_some());
            let parents = fork.and_then(|fork| copies.get(fork.parent.as_deref()?));
            let copied = fork.zip(parents).and_then(|(fork, parents)| {
                let counts = parents.iter().map(|parent| fork.copied_snapshots(parent));
                counts.max()
            });
            for event in &transcript.events {
                if let (Some(fork), Some(index)) = (fork, event.snapshot) {
                    if summary.slot(event.day, event.at).is_none() {
                        continue;
                    }
                    complete &= copied.is_some();
                    let is_copy = match copied {
                        Some(copied) => index < copied,
                        None => fork.forked_at.is_some_and(|fork| event.at <= fork),
                    };
                    if is_copy {
                        continue;
                    }
                }
                match event.id {
                    Some(id) => {
                        let held = unique.entry(id).or_insert(*event);
                        held.merge(event);
                    }
                    None => unnamed.push(*event),
                }
            }
        }
        for event in unique.into_values().chain(unnamed) {
            if let Some(slot) = summary.slot(event.day, event.at) {
                summary.add(slot, Some(event.provider), event.tokens);
            }
        }
        complete
    }
}

struct Transcript {
    /// Size and time of the file at the last read.
    seen: Option<(u64, SystemTime)>,
    /// End of the last complete line.
    offset: u64,
    parser: Parser,
    events: Vec<Event>,
    has_unreadable_record: bool,
    /// The file ends without a newline. The next poll reads that line again.
    has_cut_line: bool,
}

impl Transcript {
    fn new(folder: Folder) -> Self {
        Self {
            seen: None,
            offset: 0,
            parser: match folder {
                Folder::CodexSessions | Folder::CodexArchive => {
                    Parser::Codex(CodexSession::default())
                }
                Folder::Claude => Parser::Claude,
            },
            events: Vec::new(),
            has_unreadable_record: false,
            has_cut_line: false,
        }
    }

    fn read_new_records(&mut self, file: &TranscriptFile) -> io::Result<()> {
        let now = (file.size, file.modified);
        if self.seen == Some(now) {
            return Ok(());
        }
        let mut reader = BufReader::new(File::open(&file.path)?);
        if let Some((size, _)) = self.seen
            && (file.size <= size || !starts_new_line(&mut reader, self.offset)?)
        {
            // Another file has this name now.
            *self = Self::new(file.folder);
        }
        reader.seek(SeekFrom::Start(self.offset))?;
        let mut line = Vec::new();
        self.has_cut_line = false;
        loop {
            let (length, fits) = read_line(&mut reader, &mut line)?;
            if !line.ends_with(b"\n") {
                self.has_cut_line = length > 0;
                break;
            }
            self.offset += length;
            let record = if fits {
                self.parser.parse(&line)
            } else {
                Err(Unreadable)
            };
            match record {
                Ok(event) => self.events.extend(event),
                Err(Unreadable) => self.has_unreadable_record = true,
            }
        }
        self.seen = Some(now);
        Ok(())
    }
}

fn starts_new_line(file: &mut BufReader<File>, offset: u64) -> io::Result<bool> {
    let Some(last) = offset.checked_sub(1) else {
        return Ok(true);
    };
    let mut byte = [0];
    file.seek(SeekFrom::Start(last))?;
    file.read_exact(&mut byte)?;
    Ok(byte == *b"\n")
}

/// Reads one line, and returns its length and whether it fits the size limit.
/// Of a longer line, `line` gets only the end.
fn read_line(reader: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<(u64, bool)> {
    let mut length = 0;
    loop {
        line.clear();
        let count = reader
            .by_ref()
            .take(MAX_LINE_BYTES)
            .read_until(b'\n', line)? as u64;
        length += count;
        if count < MAX_LINE_BYTES || line.ends_with(b"\n") {
            return Ok((length, length == count));
        }
    }
}

/// Adds the transcripts in `path`. Returns `false` if a part cannot be read.
fn find_transcripts(path: &Path, folder: Folder, files: &mut Vec<TranscriptFile>) -> bool {
    let entries = fs::read_dir(path);
    let mut complete = is_read_or_gone(&entries);
    for entry in entries.into_iter().flatten() {
        let added = entry.and_then(|entry| {
            let path = entry.path();
            // Windows can list an old size while Codex appends to its open log.
            let metadata = fs::symlink_metadata(&path)?;
            if metadata.is_dir() {
                complete &= find_transcripts(&path, folder, files);
            } else if metadata.is_file() && path.extension().is_some_and(|ext| ext == "jsonl") {
                files.push(TranscriptFile {
                    path,
                    folder,
                    size: metadata.len(),
                    modified: metadata.modified()?,
                });
            }
            Ok(())
        });
        complete &= is_read_or_gone(&added);
    }
    complete
}

fn is_read_or_gone<T>(result: &io::Result<T>) -> bool {
    let error = result.as_ref().err();
    error.is_none_or(|error| error.kind() == io::ErrorKind::NotFound)
}

#[cfg(test)]
mod tests;
