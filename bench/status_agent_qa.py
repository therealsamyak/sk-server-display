"""Exercise both agent views using isolated, synthetic provider transcripts."""
from datetime import datetime, time, timedelta, timezone
import json
from pathlib import Path

from status_display_bench import NestedSession, start_app
from status_display_qa_driver import click_qa_word, send_qa_input, wait_for_qa_frame


def check_agent_usage(
    binary: Path, session: NestedSession, helper: Path, home: Path, frames: Path,
) -> None:
    sessions = home / "codex" / "sessions"
    projects = home / "claude" / "projects"
    sessions.mkdir(parents=True)
    projects.mkdir(parents=True)
    # The app runs in UTC too, so a daylight saving change cannot move a record to another day.
    now = datetime.now(timezone.utc)
    with (sessions / "example.jsonl").open("w") as log:
        for index, total in enumerate([850, 1360, 470, 1820, 960, 1420, 1220]):
            usage = {"input_tokens": total * 900, "output_tokens": total * 100,
                     "cached_input_tokens": total * 700}
            day = now.date() - timedelta(days=6 - index)
            timestamp = now if day == now.date() else datetime.combine(day, time(12), timezone.utc)
            print(json.dumps({
                "timestamp": timestamp.isoformat(),
                "type": "token_usage_record",
                "payload": {"response_id": str(index), "usage": usage},
            }), file=log)
    (projects / "example.jsonl").write_text(json.dumps({
        "timestamp": now.isoformat(), "type": "assistant", "requestId": "example",
        "message": {"id": "example", "model": "claude-sonnet-4-6", "usage": {
            "input_tokens": 150000, "cache_read_input_tokens": 396000, "output_tokens": 74000,
        }},
    }) + "\n")
    config = home / "config.toml"
    config.write_text('[[host]]\nname = "Studio"\nsource = "local"\n')
    running = start_app(binary, config, session, env_overrides={
        "XDG_CONFIG_HOME": str(home), "CODEX_HOME": str(sessions.parent),
        "CLAUDE_CONFIG_DIR": str(projects.parent), "TZ": "UTC",
    })
    try:
        wait_for_qa_frame(session, frames / "studio.png", "studio")
        send_qa_input(helper, session, "type", "u")
        words = wait_for_qa_frame(session, frames / "usage.png", "1.84m", "8.72m", "pin")
        click_qa_word(helper, session, words, "Pin")
        wait_for_qa_frame(session, frames / "pinned.png", "expand", "1.84m")
        send_qa_input(helper, session, "type", "p")
        wait_for_qa_frame(session, frames / "expanded.png", "cached today", "8.72m", absent="expand")
    finally:
        running.stop()
