use std::{fs::OpenOptions, io::Write as _};

use serde_json::{Value, json};
use time::{Date, Time, UtcOffset, format_description::well_known::Rfc3339, macros::date};

use super::*;
use crate::metrics::agent_usage::range_total;
use LocalRecords::{Complete, Incomplete, NoSessions};

const TODAY: Date = date!(2026 - 01 - 07);
const LONG_AGO: Date = date!(2025 - 11 - 20);
/// Tokens of one record from `snapshot` and `request`.
const REQUEST: u64 = 115;

/// Home folder of both agents, and the reader of its transcripts.
struct Home {
    folder: tempfile::TempDir,
    reader: UsageReader,
}

impl Home {
    fn new() -> Self {
        Self {
            folder: tempfile::tempdir().unwrap(),
            reader: UsageReader::default(),
        }
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.folder.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    fn append(&self, name: &str, text: &str) {
        let path = self.folder.path().join(name);
        let mut file = OpenOptions::new().append(true).open(path).unwrap();
        file.write_all(text.as_bytes()).unwrap();
    }

    fn read(&mut self, range: UsageRange, now: OffsetDateTime) -> UsageSummary {
        let home = Some(self.folder.path());
        self.reader.read_homes(home, home, range, now)
    }

    /// Tokens of today and of the week, and the state of the records.
    fn read_week(&mut self) -> (u64, u64, LocalRecords) {
        let summary = self.read(UsageRange::Week, noon(TODAY));
        let UsageHistory::Local(records) = summary.history else {
            panic!("expected local usage");
        };
        (summary.days[6], range_total(&summary.days), records)
    }
}

fn noon(day: Date) -> OffsetDateTime {
    let noon = day.with_time(Time::from_hms(12, 0, 0).unwrap());
    let offset = UtcOffset::local_offset_at(noon.assume_utc()).unwrap_or(UtcOffset::UTC);
    noon.assume_offset(offset)
}

fn at(day: Date, second: i64) -> String {
    let time = noon(day) + Duration::seconds(second);
    time.format(&Rfc3339).unwrap()
}

fn lines(records: &[Value]) -> String {
    records.iter().map(|record| format!("{record}\n")).collect()
}

fn session(id: &str) -> Value {
    json!({"type": "session_meta", "payload": {"id": id}})
}

/// Header of the session `child`.
fn fork(second: i64) -> Value {
    json!({"type": "session_meta", "timestamp": at(TODAY, second),
        "payload": {"id": "child", "forked_from_id": "parent"}})
}

fn turn() -> Value {
    json!({"type": "turn_context", "payload": {"model": "test-model"}})
}

/// Snapshot after `count` equal requests.
fn snapshot(day: Date, second: i64, count: u64) -> Value {
    let usage = |count| {
        json!({"input_tokens": 100 * count, "cached_input_tokens": 30 * count,
            "cache_write_input_tokens": 20 * count, "output_tokens": 15 * count})
    };
    json!({"type": "event_msg", "timestamp": at(day, second), "payload": {
        "type": "token_count",
        "info": {"last_token_usage": usage(1), "total_token_usage": usage(count)},
    }})
}

fn request(thread: &str, second: i64, extra: Value) -> Value {
    let mut usage = json!({"input_tokens": 100, "output_tokens": 15});
    let extra: serde_json::Map<_, _> = serde_json::from_value(extra).unwrap();
    usage.as_object_mut().unwrap().extend(extra);
    json!({"type": "token_usage_record", "timestamp": at(TODAY, second),
        "payload": {"thread_id": thread, "response_id": "request", "usage": usage}})
}

fn claude(second: i64, id: &str, output: u64) -> Value {
    json!({"type": "assistant", "timestamp": at(TODAY, second), "requestId": id,
    "message": {"id": id, "model": "test-model", "usage": {
        "input_tokens": 10, "cache_read_input_tokens": 20,
        "cache_creation_input_tokens": 30, "output_tokens": output,
    }}})
}

#[test]
fn sums_calendar_days_and_counts_copies_once() {
    let mut home = Home::new();
    let codex = lines(&[
        session("a"),
        snapshot(date!(2025 - 12 - 31), 0, 1),
        snapshot(date!(2026 - 01 - 01), 0, 2),
        snapshot(TODAY, 2, 3),
        snapshot(TODAY, 2, 3),
        snapshot(TODAY, 3, 4),
        snapshot(date!(2026 - 01 - 08), 0, 5),
    ]);
    home.write("sessions/2026/01/07/session.jsonl", &codex);
    home.write("sessions/2026/01/07/copy.jsonl", &codex);
    // Claude Code writes a message again while its output grows.
    home.write("projects/a/session.jsonl", &lines(&[claude(5, "one", 10)]));
    let agent = lines(&[claude(6, "one", 40), claude(7, "two", 5)]);
    home.write("projects/a/session/subagents/agent.jsonl", &agent);

    let summary = home.read(UsageRange::Week, noon(TODAY));
    assert_eq!(summary.codex, [115, 0, 0, 0, 0, 0, 230]);
    assert_eq!(summary.claude, [0, 0, 0, 0, 0, 0, 165]);
    assert_eq!(summary.days, [115, 0, 0, 0, 0, 0, 395]);
    let tokens = summary.tokens.unwrap();
    assert_eq!((tokens.cached, tokens.total()), (130, 510));
    assert_eq!(summary.history, UsageHistory::Local(Complete));
}

#[test]
fn reads_appended_records_and_notices_replaced_files() {
    let mut home = Home::new();
    let name = "sessions/session.jsonl";
    let path = home.write(name, &lines(&[snapshot(TODAY, 0, 1)]));
    assert_eq!(home.read_week(), (115, 115, Complete));
    let record = lines(&[snapshot(TODAY, 1, 2)]);
    let (start, end) = record.split_at(record.len() / 2);
    home.append(name, start);
    assert_eq!(home.read_week(), (115, 115, Complete));
    home.append(name, end);
    assert_eq!(home.read_week(), (230, 230, Complete));

    let longer = json!({"type": "session_meta", "payload": {"id": "b", "text": "x".repeat(5000)}});
    home.write(name, &lines(&[longer, snapshot(TODAY, 0, 1)]));
    assert_eq!(home.read_week(), (115, 115, Complete));
    let tomorrow = home.read(UsageRange::Week, noon(TODAY) + Duration::DAY);
    assert_eq!(tomorrow.days[5..], [115, 0]);

    // Codex moves a session to its archive.
    fs::create_dir(home.folder.path().join("archived_sessions")).unwrap();
    let archived = home.folder.path().join("archived_sessions/session.jsonl");
    fs::rename(path, &archived).unwrap();
    assert_eq!(home.read_week(), (115, 115, Complete));
    fs::remove_file(archived).unwrap();
    assert_eq!(home.read_week(), (0, 0, NoSessions));
}

/// A session with snapshots of the running total: their second and request count.
fn snapshots(header: Value, totals: &[(i64, u64)]) -> String {
    let totals = totals.iter();
    let totals = totals.map(|&(second, count)| snapshot(TODAY, second, count));
    lines(&std::iter::once(header).chain(totals).collect::<Vec<_>>())
}

/// Checks the number of requests that count today and in this week.
fn check(name: &str, files: &[(&str, String)], requests: u64, records: LocalRecords) {
    let mut home = Home::new();
    for (path, text) in files {
        home.write(path, text);
    }
    let tokens = requests * REQUEST;
    for _ in 0..2 {
        assert_eq!(home.read_week(), (tokens, tokens, records), "{name}");
    }
}

#[test]
fn a_fork_does_not_count_the_snapshots_of_its_parent() {
    let parent = |totals: &[(i64, u64)]| {
        let text = snapshots(session("parent"), totals);
        ("sessions/parent.jsonl", text)
    };
    let child = |second, totals: &[(i64, u64)]| {
        let text = snapshots(fork(second), totals);
        ("sessions/child.jsonl", text)
    };
    let archived = (
        "archived_sessions/parent.jsonl",
        snapshots(session("parent"), &[(0, 1), (1, 2)]),
    );
    check(
        "copies and own snapshots follow quickly",
        &[archived, child(2, &[(3, 1), (3, 2), (3, 3), (4, 4)])],
        4,
        Complete,
    );
    check(
        "both reach the same total on different ways",
        &[
            parent(&[(0, 1), (1, 2), (2, 4)]),
            child(3, &[(4, 1), (5, 3), (6, 4)]),
        ],
        5,
        Complete,
    );
    check(
        "the parent continues after the fork with equal numbers",
        &[parent(&[(0, 1), (4, 2)]), child(1, &[(2, 1), (3, 2)])],
        3,
        Complete,
    );
    let covered = [
        session("parent"),
        request("parent", 0, json!({})),
        snapshot(TODAY, 1, 1),
    ];
    check(
        "a usage record covers the snapshot that the fork repeats",
        &[
            ("sessions/parent.jsonl", lines(&covered)),
            child(2, &[(3, 1), (4, 2)]),
        ],
        2,
        Complete,
    );
    let records = [
        fork(0),
        request("child", 0, json!({})),
        request("parent", 3, json!({})),
    ];
    check(
        "a usage record of the parent",
        &[("sessions/child.jsonl", lines(&records))],
        1,
        Complete,
    );
    let mixed = [
        fork(0),
        snapshot(TODAY, 0, 1),
        turn(),
        request("child", 3, json!({})),
        request("child", 3, json!({})),
        snapshot(TODAY, 3, 2),
        turn(),
        snapshot(TODAY, 5, 3),
    ];
    check(
        "the parent is missing",
        &[("sessions/child.jsonl", lines(&mixed))],
        2,
        Incomplete,
    );
    let old = [fork(0), snapshot(LONG_AGO, 1, 1)];
    check(
        "the parent of an old fork is missing",
        &[("sessions/child.jsonl", lines(&old)), parent(&[(0, 1)])],
        1,
        Complete,
    );
}

#[test]
fn unreadable_records_make_the_usage_incomplete() {
    let one = || snapshots(session("a"), &[(0, 1)]);
    let malformed = |thread| lines(&[request(thread, 3, json!({"input_tokens": null}))]);
    let cut = r#"{"times"#;
    for (name, path, text, records) in [
        (
            "another thread",
            "sessions/a.jsonl",
            malformed("b"),
            Complete,
        ),
        (
            "this thread",
            "sessions/a.jsonl",
            malformed("a"),
            Incomplete,
        ),
        (
            "not JSON",
            "sessions/a.jsonl",
            "{\"token_count\",\n".into(),
            Incomplete,
        ),
        ("Codex is writing", "sessions/a.jsonl", cut.into(), Complete),
        (
            "cut off",
            "archived_sessions/a.jsonl",
            cut.into(),
            Incomplete,
        ),
    ] {
        check(name, &[(path, one() + &text)], 1, records);
    }
}

#[test]
fn complete_final_records_count_before_a_newline_and_only_once_after_it() {
    for name in ["sessions/a.jsonl", "archived_sessions/a.jsonl"] {
        let mut home = Home::new();
        home.write(name, &snapshot(TODAY, 0, 1).to_string());
        assert_eq!(home.read_week(), (115, 115, Complete));
        home.append(name, "\n");
        assert_eq!(home.read_week(), (115, 115, Complete));
        home.append(name, &lines(&[snapshot(TODAY, 1, 2)]));
        assert_eq!(home.read_week(), (230, 230, Complete));
    }
}

#[test]
fn copies_of_a_request_share_its_input() {
    let mut home = Home::new();
    let copy = |extra| request("a", 3, extra);
    home.write("sessions/a.jsonl", &lines(&[copy(json!({}))]));
    let copies = [
        copy(json!({"cached_input_tokens": 90})),
        copy(json!({"cache_write_input_tokens": 40})),
    ];
    home.write("archived_sessions/a.jsonl", &lines(&copies));
    let summary = home.read(UsageRange::Week, noon(TODAY));
    let tokens = summary.tokens.unwrap();
    assert_eq!((summary.days[6], tokens.cached), (REQUEST, 90));
}

#[test]
fn an_older_parent_is_read_only_for_its_recent_fork() {
    let mut home = Home::new();
    let old_file = |name: &str, records: &[Value]| {
        let path = home.write(name, &lines(records));
        // Windows needs write access to change the modification time.
        let file = OpenOptions::new().write(true).open(path).unwrap();
        file.set_modified(noon(LONG_AGO).into()).unwrap();
    };
    old_file("archived_sessions/rollout-idle.jsonl", &[session("idle")]);
    old_file(
        "archived_sessions/rollout-parent.jsonl",
        &[
            session("parent"),
            snapshot(LONG_AGO, 0, 1),
            snapshot(LONG_AGO, 1, 2),
        ],
    );
    // An idle computer still has a usage card.
    assert_eq!(home.read_week(), (0, 0, Complete));
    // A shorter copy of the parent does not hide the longer one.
    let partial = [session("parent"), snapshot(LONG_AGO, 0, 1)];
    home.write("sessions/partial.jsonl", &lines(&partial));
    let child = [1, 2, 3].map(|count| snapshot(TODAY, count as i64, count));
    home.write(
        "sessions/child.jsonl",
        &lines(&[&[fork(0)][..], &child].concat()),
    );
    assert_eq!(home.read_week(), (115, 115, Complete));
    assert_eq!(home.reader.transcripts.len(), 3);
}

#[test]
fn a_line_over_the_size_limit_is_skipped() {
    let mut home = Home::new();
    let name = "sessions/session.jsonl";
    home.write(name, &lines(&[snapshot(TODAY, 0, 1)]));
    home.append(name, &" ".repeat(MAX_LINE_BYTES as usize + 8));
    assert_eq!(home.read_week(), (115, 115, Complete));
    let rest = lines(&[snapshot(TODAY, 1, 2), snapshot(TODAY, 2, 3)]);
    home.append(name, &rest);
    assert_eq!(home.read_week(), (230, 230, Incomplete));
}

#[test]
fn ranges_count_calendar_days_and_hours() {
    let mut home = Home::new();
    let noon = noon(TODAY);
    let hours = home.read(UsageRange::Hours, noon);
    let midnight = hours.hourly_start.unwrap();
    // Two records today, one just before midnight, then older days.
    let records: Vec<_> = [20 * 60, 0, -1, -24 * 60 * 9, -24 * 60 * 60, -24 * 60 * 91]
        .into_iter()
        .zip(1..)
        .map(|(minutes, count)| {
            let mut record = snapshot(TODAY, 0, count);
            let time = midnight + Duration::minutes(minutes);
            record["timestamp"] = json!(time.format(&Rfc3339).unwrap());
            record
        })
        .collect();
    home.write("sessions/session.jsonl", &lines(&records));
    let now = midnight + Duration::minutes(20 * 60 + 30);
    for (range, total, last) in [
        (UsageRange::Week, 345, 230),
        (UsageRange::Hours, 230, 115),
        (UsageRange::Month, 460, 230),
        (UsageRange::Quarter, 575, 230),
        (UsageRange::Week, 345, 230),
    ] {
        let days = home.read(range, now).days;
        assert_eq!((range_total(&days), days[days.len() - 1]), (total, last));
    }
    assert_eq!(home.read(UsageRange::Hours, now).days.len(), 21);
}

#[test]
fn an_unknown_home_folder_makes_the_usage_incomplete() {
    let home = Home::new();
    let folder = Some(home.folder.path());
    let mut reader = UsageReader::default();
    let mut read = |codex| {
        let summary = reader.read_homes(codex, folder, UsageRange::Week, noon(TODAY));
        summary.history
    };
    assert_eq!(read(None), UsageHistory::Local(Incomplete));
    assert_eq!(read(folder), UsageHistory::Local(NoSessions));
}
