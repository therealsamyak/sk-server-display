use std::fs::{self, OpenOptions};
use std::io::Write;

use serde_json::{Value, json};
use time::Time;
use time::format_description::well_known::Rfc3339;
use time::macros::date;

use super::*;

fn transcript(root: &Path, name: &str, records: &[Value]) -> PathBuf {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, lines(records)).unwrap();
    path
}

fn read_codex(reader: &mut UsageReader, root: &Path, today: Date) -> UsageSummary {
    reader.read_roots(Some(root), Some(&root.join("missing")), today)
}

fn lines(records: &[Value]) -> String {
    records.iter().map(|record| format!("{record}\n")).collect()
}

/// Windows needs write access to change a file's modification time.
fn set_modified(path: &Path, day: Date) {
    OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(day.midnight().assume_utc().into())
        .unwrap();
}

fn append(path: &Path, text: &str) {
    OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
}

fn at(day: Date, second: u8) -> String {
    let noon = day
        .with_time(Time::from_hms(12, 0, second).unwrap())
        .assume_utc();
    let offset = UtcOffset::local_offset_at(noon).unwrap_or(UtcOffset::UTC);
    noon.replace_offset(offset).format(&Rfc3339).unwrap()
}

fn codex(day: Date, second: u8, multiplier: u64) -> Value {
    json!({
        "timestamp": at(day, second),
        "type": "event_msg",
        "payload": {"type": "token_count", "info": {
            "last_token_usage": {"input_tokens": 100, "cached_input_tokens": 30, "cache_write_input_tokens": 20, "output_tokens": 15, "reasoning_output_tokens": 9},
            "total_token_usage": {"input_tokens": 100 * multiplier, "cached_input_tokens": 30 * multiplier, "cache_write_input_tokens": 20 * multiplier, "output_tokens": 15 * multiplier}
        }}
    })
}

fn claude(day: Date, second: u8, id: &str, output: u64) -> Value {
    json!({
        "type": "assistant", "timestamp": at(day, second), "requestId": id,
        "message": {"id": id, "model": "test-model", "usage": {
            "input_tokens": 10, "cache_read_input_tokens": 20, "cache_creation_input_tokens": 30, "output_tokens": output
        }}
    })
}

#[test]
fn sums_local_calendar_days_and_deduplicates_usage() {
    let today = date!(2026 - 01 - 07);
    let temp = tempfile::tempdir().unwrap();
    let codex_dir = temp.path().join("codex");
    let claude_dir = temp.path().join("claude");
    let codex_copy = codex(today, 2, 3);
    let codex_records = [
        json!({"type":"session_meta","payload":{"id":"session-a"}}),
        codex(date!(2025 - 12 - 31), 0, 1),
        codex(date!(2026 - 01 - 01), 0, 2),
        codex_copy.clone(),
        codex_copy,
        codex(today, 3, 4),
        codex(date!(2026 - 01 - 08), 0, 5),
    ];
    transcript(
        &codex_dir,
        "sessions/2026/01/07/session.jsonl",
        &codex_records,
    );
    transcript(
        &codex_dir,
        "sessions/2026/01/07/copied-session.jsonl",
        &codex_records,
    );
    transcript(
        &claude_dir,
        "project/session.jsonl",
        &[claude(today, 5, "one", 10)],
    );
    transcript(
        &claude_dir,
        "project/session/subagents/agent.jsonl",
        &[claude(today, 6, "one", 40), claude(today, 7, "two", 5)],
    );

    let summary = UsageReader::default().read_roots(Some(&codex_dir), Some(&claude_dir), today);
    assert_eq!(summary.days, [115, 0, 0, 0, 0, 0, 395]);
    assert_eq!((summary.days[6], range_total(&summary.days)), (395, 510));
    assert_eq!(
        (summary.codex, summary.claude),
        (vec![115, 0, 0, 0, 0, 0, 230], vec![0, 0, 0, 0, 0, 0, 165])
    );
    let tokens = summary.tokens.unwrap();
    assert_eq!((tokens.cached, tokens.total()), (130, 510));
    assert!(!summary.incomplete);
}

#[test]
fn resumes_append_and_handles_partial_tail_replacement_and_deletion() {
    let today = date!(2026 - 01 - 07);
    let temp = tempfile::tempdir().unwrap();
    let path = transcript(temp.path(), "sessions/session.jsonl", &[codex(today, 0, 1)]);
    let mut reader = UsageReader::default();
    assert_eq!(read_codex(&mut reader, temp.path(), today).days[6], 115);
    let original_offset = reader.files.values().next().unwrap().offset;
    let second_record = codex(today, 1, 2).to_string();
    let (first_half, second_half) = second_record.split_at(second_record.len() / 2);
    let mut writer = OpenOptions::new().append(true).open(&path).unwrap();
    writer.write_all(first_half.as_bytes()).unwrap();
    assert_eq!(read_codex(&mut reader, temp.path(), today).days[6], 115);
    assert_eq!(
        reader.files.values().next().unwrap().offset,
        original_offset
    );
    writer.write_all(second_half.as_bytes()).unwrap();
    assert_eq!(read_codex(&mut reader, temp.path(), today).days[6], 230);
    assert_eq!(
        reader.files.values().next().unwrap().offset,
        original_offset
    );
    writer.write_all(b"\n").unwrap();
    drop(writer);
    append(&path, &lines(&[codex(today, 2, 3)]));
    assert_eq!(read_codex(&mut reader, temp.path(), today).days[6], 345);
    assert!(reader.files.values().next().unwrap().offset > original_offset);

    let larger_replacement = json!({"type":"session_meta","payload":{"id":"new-session", "padding":"x".repeat(original_offset as usize * 4)}});
    transcript(
        temp.path(),
        "sessions/session.jsonl",
        &[larger_replacement, codex(today, 0, 1)],
    );
    assert_eq!(read_codex(&mut reader, temp.path(), today).days[6], 115);
    let tomorrow = today.next_day().unwrap();
    let summary = read_codex(&mut reader, temp.path(), tomorrow);
    assert_eq!(
        (summary.days[6], range_total(&summary.days), summary.days[5]),
        (0, 115, 115)
    );
    fs::remove_file(path).unwrap();
    assert_eq!(
        range_total(&read_codex(&mut reader, temp.path(), today).days),
        0
    );
}

#[test]
fn suppresses_copied_fork_history_and_codex_request_snapshots() {
    let today = date!(2026 - 01 - 07);
    let temp = tempfile::tempdir().unwrap();
    let meta = json!({"type":"session_meta","timestamp":at(today, 0),"payload":{"id":"child","forked_from_id":"parent"}});
    let turn = json!({"type":"turn_context","payload":{"model":"test-model"}});
    let request = json!({"type":"token_usage_record","timestamp":at(today, 3),"payload":{"response_id":"request-1","usage":{"input_tokens":100,"cached_input_tokens":30,"output_tokens":15}}});
    transcript(
        temp.path(),
        "sessions/session.jsonl",
        &[
            meta,
            codex(today, 0, 1),
            turn.clone(),
            request.clone(),
            request,
            codex(today, 3, 2),
            turn,
            codex(today, 5, 3),
        ],
    );
    let summary = read_codex(&mut UsageReader::default(), temp.path(), today);
    assert_eq!((summary.days[6], summary.tokens.unwrap().cached), (230, 60));
    assert!(summary.incomplete); // Missing parent history makes the legacy total uncertain.
}

#[test]
fn reports_known_unreadable_usage_and_retains_valid_rows() {
    let today = date!(2026 - 01 - 07);
    let temp = tempfile::tempdir().unwrap();
    let path = transcript(temp.path(), "sessions/session.jsonl", &[codex(today, 0, 1)]);
    append(&path, "{\"type\":\"token_count\",\n");
    let mut reader = UsageReader::default();
    let summary = read_codex(&mut reader, temp.path(), today);
    assert_eq!(summary.days[6], 115);
    assert!(summary.incomplete);
}

#[test]
fn archiving_preserves_usage_and_fast_forks_keep_child_requests() {
    let today = date!(2026 - 01 - 07);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let meta = json!({"type":"session_meta","timestamp":at(today, 0),"payload":{"id":"child","forked_from_id":"parent"}});
    let request = |thread, second, input| {
        json!({"type":"token_usage_record","timestamp":at(today, second),
        "payload":{"thread_id":thread,"response_id":thread,"usage":{"input_tokens":input,"output_tokens":15}}})
    };
    let path = transcript(
        root,
        "sessions/child.jsonl",
        &[meta, request("child", 0, 100), request("parent", 3, 500)],
    );
    let mut reader = UsageReader::default();
    let mut read = || read_codex(&mut reader, root, today);
    assert_eq!(read().days[6], 115);
    fs::create_dir(root.join("archived_sessions")).unwrap();
    fs::rename(path, root.join("archived_sessions/child.jsonl")).unwrap();
    let summary = read();
    assert_eq!((summary.days[6], range_total(&summary.days)), (115, 115));
    assert_eq!(summary.start, date!(2026 - 01 - 01));
}

#[test]
fn legacy_fork_counts_rapid_child_snapshots_after_copied_history() {
    let today = date!(2026 - 01 - 07);
    let temp = tempfile::tempdir().unwrap();
    let anchor = OffsetDateTime::parse(&at(today, 1), &Rfc3339).unwrap();
    let snapshot = |milliseconds, multiplier| {
        let mut record = codex(today, 1, multiplier);
        record["timestamp"] = json!(
            (anchor + Duration::milliseconds(milliseconds))
                .format(&Rfc3339)
                .unwrap()
        );
        record
    };
    let meta = json!({"type":"session_meta","timestamp":at(today, 1),"payload":{"id":"child","forked_from_id":"parent"}});
    let turn = json!({"type":"turn_context","payload":{"model":"test"}});
    transcript(
        temp.path(),
        "archived_sessions/parent.jsonl",
        &[
            json!({"type":"session_meta","payload":{"id":"parent"}}),
            turn.clone(),
            snapshot(-100, 1),
            turn.clone(),
            snapshot(-50, 2),
        ],
    );
    transcript(
        temp.path(),
        "sessions/legacy.jsonl",
        &[
            meta,
            turn.clone(),
            snapshot(1, 1),
            turn.clone(),
            snapshot(5, 2),
            turn,
            snapshot(10, 3),
            snapshot(50, 4),
        ],
    );
    let summary = read_codex(&mut UsageReader::default(), temp.path(), today);
    assert_eq!(
        (summary.days[6], summary.tokens.unwrap().cached),
        (460, 120)
    );
    assert!(!summary.incomplete);
}

#[test]
fn fork_keeps_matching_totals_after_paths_diverge() {
    let today = date!(2026 - 01 - 07);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let parent = transcript(
        root,
        "sessions/parent.jsonl",
        &[
            json!({"type":"session_meta","payload":{"id":"parent"}}),
            codex(today, 0, 1),
            codex(today, 1, 2),
            codex(today, 2, 4),
        ],
    );
    let child = transcript(
        root,
        "sessions/child.jsonl",
        &[
            json!({"type":"session_meta","timestamp":at(today, 3),"payload":{"id":"child","forked_from_id":"parent"}}),
            codex(today, 4, 1),
            codex(today, 5, 3),
        ],
    );
    let mut reader = UsageReader::default();
    let mut read = || read_codex(&mut reader, root, today);
    assert_eq!(read().days[6], 4 * 115);
    append(&child, &lines(&[codex(today, 6, 4)]));
    assert_eq!(read().days[6], 5 * 115);
    fs::create_dir(root.join("archived_sessions")).unwrap();
    fs::rename(parent, root.join("archived_sessions/parent.jsonl")).unwrap();
    assert_eq!(read().days[6], 5 * 115);
}

#[test]
fn old_archived_history_is_used_only_for_fork_matching() {
    let today = date!(2026 - 01 - 07);
    let old = date!(2025 - 11 - 20);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let parent = transcript(
        root,
        "archived_sessions/old.jsonl",
        &[
            json!({"type":"session_meta","payload":{"id":"parent"}}),
            codex(old, 0, 1),
        ],
    );
    set_modified(&parent, old);
    transcript(
        root,
        "sessions/child.jsonl",
        &[
            json!({"type":"session_meta","timestamp":at(today, 0),"payload":{"id":"child","forked_from_id":"parent"}}),
            codex(today, 1, 1),
            codex(today, 2, 2),
        ],
    );
    let mut reader = UsageReader::default();
    for _ in 0..2 {
        let summary = read_codex(&mut reader, root, today);
        assert_eq!((summary.days[6], range_total(&summary.days)), (115, 115));
        assert!(!summary.incomplete);
    }
}

#[test]
fn identical_parent_activity_after_fork_is_independent() {
    let today = date!(2026 - 01 - 07);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    transcript(
        root,
        "sessions/parent.jsonl",
        &[
            json!({"type":"session_meta","payload":{"id":"parent"}}),
            codex(today, 0, 1),
            codex(today, 4, 2),
        ],
    );
    transcript(
        root,
        "sessions/child.jsonl",
        &[
            json!({"type":"session_meta","timestamp":at(today, 1),"payload":{"id":"child","forked_from_id":"parent"}}),
            codex(today, 2, 1),
            codex(today, 3, 2),
        ],
    );
    let summary = read_codex(&mut UsageReader::default(), root, today);
    assert_eq!(summary.days[6], 3 * 115);
    assert!(!summary.incomplete);
}

#[test]
fn complete_archive_extends_recent_parent_and_same_time_child_counts() {
    let today = date!(2026 - 01 - 07);
    let old = date!(2025 - 11 - 20);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let meta = json!({"type":"session_meta","payload":{"id":"parent"}});
    transcript(
        root,
        "sessions/partial.jsonl",
        &[meta.clone(), codex(old, 0, 1)],
    );
    let archived = transcript(
        root,
        "archived_sessions/complete.jsonl",
        &[meta, codex(old, 0, 1), codex(old, 1, 2)],
    );
    set_modified(&archived, old);
    let mut distinct = codex(today, 0, 3);
    distinct["payload"]["info"]["last_token_usage"]["output_tokens"] = json!(70);
    transcript(
        root,
        "sessions/child.jsonl",
        &[
            json!({"type":"session_meta","timestamp":at(today, 0),"payload":{"id":"child","forked_from_id":"parent"}}),
            codex(today, 0, 1),
            codex(today, 0, 2),
            distinct,
        ],
    );
    let mut reader = UsageReader::default();
    let mut summary = read_codex(&mut reader, root, today);
    assert_eq!((summary.days[6], range_total(&summary.days)), (170, 170));
    assert!(!summary.incomplete);

    // Simulate removal after the scan cached the header and stat result.
    let archive = root.join("archived_sessions/complete.jsonl");
    let metadata = fs::metadata(&archive).unwrap();
    let modified = metadata.modified().unwrap();
    assert!(reader.headers[&archive].session.is_some());
    fs::remove_file(&archive).unwrap();
    reader.files.remove(&(Provider::Codex, archive.clone()));
    reader.load_parents(
        vec![OlderTranscript {
            path: archive,
            size: metadata.len(),
            modified,
            finalized: true,
        }],
        HashMap::new(),
        &mut summary,
    );
    assert!(summary.incomplete);
}

#[test]
fn archive_truncated_after_scan_reports_unexpected_eof() {
    let temp = tempfile::tempdir().unwrap();
    let path = transcript(
        temp.path(),
        "archive.jsonl",
        &[json!({"type":"session_meta","payload":{"id":"parent"}})],
    );
    let size = fs::metadata(&path).unwrap().len();
    File::create(&path).unwrap();
    assert_eq!(
        codex_header(&path, size).unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
    assert_eq!(codex_header(&path, 0).unwrap(), None);
}

#[test]
fn truncated_archive_tail_is_partial_but_active_tail_is_provisional() {
    let today = date!(2026 - 01 - 07);
    let usage = codex(today, 1, 2).to_string();
    let after_marker = usage[..usage.len() / 2].to_string();
    // A cut before the usage marker leaves a line the marker filter skips.
    let before_marker = at(today, 1)[..5].to_string();
    let before_marker = format!(r#"{{"timestamp":"{before_marker}"#);
    for (name, cut, finalized) in [
        ("archived_sessions/cut.jsonl", &after_marker, true),
        ("archived_sessions/cut.jsonl", &before_marker, true),
        ("sessions/writing.jsonl", &after_marker, false),
        ("sessions/writing.jsonl", &before_marker, false),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let path = transcript(
            root,
            name,
            &[
                json!({"type":"session_meta","payload":{"id":"cut"}}),
                codex(today, 0, 1),
            ],
        );
        append(&path, cut);
        let summary = read_codex(&mut UsageReader::default(), root, today);
        assert_eq!(summary.days[6], 115, "{name}: {cut}");
        assert_eq!(summary.incomplete, finalized, "{name}: {cut}");
    }
}

#[test]
fn completed_archive_tail_clears_partial_data() {
    let today = date!(2026 - 01 - 07);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let path = transcript(
        root,
        "archived_sessions/copying.jsonl",
        &[json!({"type":"session_meta","payload":{"id":"copying"}})],
    );
    let record = format!("{}\n", codex(today, 0, 1));
    let (first, rest) = record.split_at(record.len() / 2);
    let mut writer = OpenOptions::new().append(true).open(&path).unwrap();
    writer.write_all(first.as_bytes()).unwrap();
    let mut reader = UsageReader::default();
    assert!(read_codex(&mut reader, root, today).incomplete);
    writer.write_all(rest.as_bytes()).unwrap();
    let summary = read_codex(&mut reader, root, today);
    assert_eq!((summary.days[6], summary.incomplete), (115, false));
}

#[test]
fn codex_request_copies_share_one_input_budget() {
    let today = date!(2026 - 01 - 07);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let request = |cached, written| {
        let mut event = json!({
            "type": "token_usage_record",
            "timestamp": at(today, 0),
            "payload": {
                "thread_id": "session",
                "response_id": "request",
                "usage": {"input_tokens": 100, "output_tokens": 15}
            }
        });
        let usage = &mut event["payload"]["usage"];
        if let Some(cached) = cached {
            usage["cached_input_tokens"] = json!(cached);
        }
        if let Some(written) = written {
            usage["cache_write_input_tokens"] = json!(written);
        }
        event
    };
    transcript(root, "sessions/live.jsonl", &[request(None, None)]);
    transcript(
        root,
        "archived_sessions/shared.jsonl",
        &[request(Some(90), None), request(None, Some(40))],
    );
    let summary = read_codex(&mut UsageReader::default(), root, today);
    assert_eq!((summary.days[6], summary.tokens.unwrap().cached), (115, 90));
}

#[test]
fn oversized_record_suffix_is_skipped_across_polls() {
    let today = date!(2026 - 01 - 07);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let path = transcript(root, "sessions/session.jsonl", &[codex(today, 0, 1)]);
    let mut writer = OpenOptions::new().append(true).open(&path).unwrap();
    writer
        .write_all(&vec![b' '; MAX_LINE_BYTES as usize])
        .unwrap();
    writer.write_all(b"invalid ").unwrap();

    let mut reader = UsageReader::default();
    let first = read_codex(&mut reader, root, today);
    assert_eq!((first.days[6], first.incomplete), (115, true));
    assert_eq!(read_codex(&mut reader, root, today).days[6], 115);
    writer
        .write_all(lines(&[codex(today, 1, 2), codex(today, 2, 3)]).as_bytes())
        .unwrap();
    let resumed = read_codex(&mut reader, root, today);
    assert_eq!((resumed.days[6], resumed.incomplete), (230, true));
}

#[test]
fn replaced_archive_header_is_read_at_same_modified_time() {
    let today = date!(2026 - 01 - 07);
    let old = date!(2025 - 11 - 20);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let name = "archived_sessions/old.jsonl";
    let archive = |id| {
        let path = transcript(
            root,
            name,
            &[
                json!({"type":"session_meta","payload":{"id":id}}),
                codex(old, 0, 1),
            ],
        );
        set_modified(&path, old);
    };
    archive("unrelated-session");
    transcript(
        root,
        "sessions/child.jsonl",
        &[
            json!({"type":"session_meta","timestamp":at(today, 0),"payload":{"id":"child","forked_from_id":"parent"}}),
            codex(today, 1, 1),
            codex(today, 2, 2),
        ],
    );
    let mut reader = UsageReader::default();
    let first = read_codex(&mut reader, root, today);
    assert_eq!((first.days[6], first.incomplete), (230, true));

    archive("parent");
    let replaced = read_codex(&mut reader, root, today);
    assert_eq!((replaced.days[6], replaced.incomplete), (115, false));
}

#[test]
fn malformed_ledger_row_only_marks_its_own_thread_partial() {
    let today = date!(2026 - 01 - 07);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let request = |thread| {
        json!({
            "type": "token_usage_record",
            "payload": {"thread_id": thread, "response_id": "request", "usage": null}
        })
    };
    let path = transcript(
        root,
        "sessions/own.jsonl",
        &[
            json!({"type":"session_meta","payload":{"id":"own"}}),
            codex(today, 1, 1),
            request("foreign"),
        ],
    );
    let mut reader = UsageReader::default();
    let foreign = read_codex(&mut reader, root, today);
    assert_eq!((foreign.days[6], foreign.incomplete), (115, false));
    append(&path, &lines(&[request("own")]));
    let own = read_codex(&mut reader, root, today);
    assert_eq!((own.days[6], own.incomplete), (115, true));
}

#[test]
fn unchanged_transcript_prunes_events_as_the_window_advances() {
    let today = date!(2026 - 01 - 07);
    let start = today - Duration::days(6);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let path = transcript(root, "sessions/session.jsonl", &[codex(start, 0, 1)]);
    let key = (Provider::Codex, path);
    let mut reader = UsageReader::default();
    assert_eq!(range_total(&read_codex(&mut reader, root, today).days), 115);
    assert_eq!(reader.files[&key].events.len(), 1);

    let tomorrow = today.next_day().unwrap();
    assert_eq!(
        range_total(&read_codex(&mut reader, root, tomorrow).days),
        0
    );
    assert!(reader.files[&key].events.is_empty());
    assert_eq!(reader.files[&key].parser.snapshots.len(), 1);
}

#[test]
fn fork_skips_parent_snapshot_covered_by_request_before_final_newline() {
    let today = date!(2026 - 01 - 07);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let parent = transcript(
        root,
        "sessions/parent.jsonl",
        &[
            json!({"type":"session_meta","payload":{"id":"parent"}}),
            json!({"type":"token_usage_record","timestamp":at(today, 0),
                "payload":{"thread_id":"parent","response_id":"request",
                    "usage":{"input_tokens":100,"output_tokens":15}}}),
        ],
    );
    append(&parent, &codex(today, 1, 1).to_string());
    transcript(
        root,
        "sessions/child.jsonl",
        &[
            json!({"type":"session_meta","timestamp":at(today, 2),"payload":{"id":"child","forked_from_id":"parent"}}),
            codex(today, 3, 1),
            codex(today, 4, 2),
        ],
    );
    let mut reader = UsageReader::default();
    assert_eq!(read_codex(&mut reader, root, today).days[6], 230);
    append(&parent, "\n");
    assert_eq!(read_codex(&mut reader, root, today).days[6], 230);
}

#[test]
fn changing_ranges_restores_pruned_records_and_counts_calendar_days() {
    let today = date!(2026 - 01 - 07);
    let midnight = local_midnight(
        today,
        OffsetDateTime::parse(&at(today, 0), &Rfc3339).unwrap(),
    );
    let now = midnight + Duration::minutes(20 * 60 + 30);
    let temp = tempfile::tempdir().unwrap();
    // Two records today, one just before midnight, then older days.
    let records: Vec<_> = [20 * 60, 0, -1, -24 * 60 * 9, -24 * 60 * 60, -24 * 60 * 91]
        .into_iter()
        .enumerate()
        .map(|(i, minutes)| {
            let mut row = codex(today, 0, i as u64 + 1);
            let time = midnight + Duration::minutes(minutes);
            row["timestamp"] = json!(time.format(&Rfc3339).unwrap());
            row
        })
        .collect();
    transcript(temp.path(), "sessions/history.jsonl", &records);
    let mut reader = UsageReader::default();
    let mut read = |range| {
        reader.read_range(
            Some(temp.path()),
            Some(&temp.path().join("missing")),
            today,
            range,
            now,
        )
    };
    let week = read(UsageRange::Week);
    assert_eq!((week.days[5], week.days[6]), (115, 230));
    assert_eq!(range_total(&week.days), 345);
    let hours = read(UsageRange::Hours);
    assert_eq!(hours.hourly_start, Some(midnight));
    assert_eq!(hours.days.len(), 21);
    assert_eq!(
        (hours.days[0], hours.days[20], range_total(&hours.days)),
        (115, 115, 230)
    );
    assert_eq!(range_total(&read(UsageRange::Month).days), 460);
    assert_eq!(range_total(&read(UsageRange::Quarter).days), 575);
    assert_eq!(range_total(&read(UsageRange::Week).days), 345);
}

#[test]
fn expired_fork_tail_does_not_mark_recent_usage_incomplete() {
    let today = date!(2026 - 01 - 07);
    let old = today - Duration::days(10);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let fork = transcript(
        root,
        "archived_sessions/fork.jsonl",
        &[
            json!({"type":"session_meta","timestamp":at(old,0),"payload":{"id":"child","forked_from_id":"absent"}}),
        ],
    );
    append(&fork, &codex(old, 1, 1).to_string());
    transcript(root, "sessions/current.jsonl", &[codex(today, 0, 1)]);
    let mut reader = UsageReader::default();
    assert!(read_codex(&mut reader, root, old).incomplete);
    let recent = read_codex(&mut reader, root, today);
    assert_eq!(recent.days[6], 115);
    assert!(!recent.incomplete);
}

#[test]
fn idle_range_keeps_the_compact_card_when_local_history_exists() {
    let today = date!(2026 - 01 - 07);
    let now = OffsetDateTime::parse(&at(today, 0), &Rfc3339).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut reader = UsageReader::default();
    let mut read = || {
        UsageReading::Local(reader.read_range(
            Some(root),
            Some(&root.join("missing")),
            today,
            UsageRange::Hours,
            now,
        ))
    };
    assert!(read().is_empty());
    let old = today - Duration::days(3);
    let path = transcript(root, "sessions/idle.jsonl", &[codex(old, 0, 1)]);
    set_modified(&path, old);
    let idle = read();
    assert_eq!(range_total(&idle.summary().unwrap().days), 0);
    assert!(!idle.is_empty());
}

#[test]
fn unchanged_poll_then_same_count_replacement_and_removal() {
    let day = date!(2026 - 01 - 07);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut reader = UsageReader::default();
    let mut poll = || reader.read_roots(None, Some(root), day);
    let first = transcript(root, "a.jsonl", &[claude(day, 0, "a", 1)]);
    let original = poll();
    assert_eq!(original.days[6], 61);
    assert_eq!(poll(), original);
    fs::rename(first, root.join("a.old")).unwrap();
    let next = transcript(root, "b.jsonl", &[claude(day, 1, "b", 9)]);
    assert_eq!(poll().days[6], 69);
    fs::rename(next, root.join("b.old")).unwrap();
    assert_eq!(poll().days[6], 0);
}

#[test]
fn cached_usage_tracks_new_hours_and_scan_recovery() {
    let day = date!(2026 - 01 - 07);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    transcript(root, "a.jsonl", &[claude(day, 0, "a", 1)]);
    let noon = OffsetDateTime::parse(&at(day, 0), &Rfc3339).unwrap();
    let mut reader = UsageReader::default();
    let mut poll = |codex, now| reader.read_range(codex, Some(root), day, UsageRange::Hours, now);
    let before = poll(None, noon - Duration::HOUR);
    assert!(before.incomplete);
    assert_eq!(range_total(&before.days), 0);
    let recovered = poll(Some(root), noon - Duration::HOUR);
    assert!(!recovered.incomplete);
    let next = poll(Some(root), noon);
    assert_eq!(next.days.len(), before.days.len() + 1);
    assert_eq!(next.days.last(), Some(&61));
}

#[test]
#[ignore = "timing probe for repeated local usage polls"]
fn benchmark_unchanged_usage() {
    let day = date!(2026 - 01 - 07);
    let temp = tempfile::tempdir().unwrap();
    let record = claude(day, 0, "request", 1).to_string();
    for file in 0..50 {
        let mut contents = String::new();
        for row in 0..200 {
            contents.push_str(&record.replace("\"request\"", &format!("\"{file}-{row}\"")));
            contents.push('\n');
        }
        fs::write(temp.path().join(format!("{file}.jsonl")), contents).unwrap();
    }
    let mut reader = UsageReader::default();
    let mut poll = || reader.read_roots(None, Some(temp.path()), day);
    assert_eq!(poll().days[6], 610_000);
    let start = std::time::Instant::now();
    for _ in 0..100 {
        std::hint::black_box(poll());
    }
    eprintln!("mean unchanged poll {:?}", start.elapsed() / 100);
}
