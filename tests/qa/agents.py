"""Exercise the usage card with synthetic transcripts and a usage proxy that denies a repeated weekly request."""
from contextlib import contextmanager
from datetime import datetime, time, timedelta, timezone
from http.server import BaseHTTPRequestHandler, HTTPServer
from threading import Event, Thread
import json
from pathlib import Path

from session import NestedSession, stop_process, start_app
from driver import click_qa_word, read_qa_frame, send_qa_input, wait_for_qa_frame


@contextmanager
def usage_proxy(start):
    requests = []
    requested, release = Event(), Event()
    payload = json.dumps({
        "start_date": start.isoformat(),
        "days": [0, 0, 0, 0, 0, 6_000_000, 5_000_000],
        "providers": {
            "codex": [0, 0, 0, 0, 0, 2_000_000, 1_000_000],
            "claude": [0, 0, 0, 0, 0, 3_000_000, 3_000_000],
        },
        "incomplete": True,
        "tokens": {"input": 1_500_000, "cache_read": 8_000_000, "output": 1_500_000},
    }).encode()

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            requests.append(self.path)
            authenticated = self.headers.get("Authorization") == "Bearer fixture-token"
            body = payload
            if self.path == "/summary?range=30d":
                requested.set()
                release.wait(timeout=4)
                body = json.dumps({
                    "start_date": (start - timedelta(days=23)).isoformat(),
                    "days": [1000000] * 30,
                }).encode()
            if not authenticated or requests.count("/summary") > 1:
                self.send_response(403)
                self.send_header("Content-Length", "0")
                self.end_headers()
                return
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args):
            pass

    with HTTPServer(("127.0.0.1", 0), Handler) as server:
        worker = Thread(target=server.serve_forever)
        worker.start()
        try:
            yield server.server_port, requests, requested, release
        finally:
            server.shutdown()
            worker.join()


def check_agent_usage(
    binary: Path, session: NestedSession, helper: Path, home: Path, frames: Path,
    size: tuple[int, int],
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
    with usage_proxy(now.date() - timedelta(days=6)) as (port, requests, requested, release):
        config.write_text(
            '[[host]]\nname = "Studio"\nsource = "local"\n'
            f'\n[usage_proxy]\nurl = "http://127.0.0.1:{port}/summary"\n'
            'token_env = "SSD_QA_USAGE_TOKEN"\n',
            encoding="utf-8",
        )
        running = start_app(binary, config, session, env_overrides={
            "XDG_CONFIG_HOME": str(home), "CODEX_HOME": str(sessions.parent),
            "CLAUDE_CONFIG_DIR": str(projects.parent), "TZ": "UTC",
            "SSD_QA_USAGE_TOKEN": "fixture-token",
        })
        try:
            # The collapsed card shows the proxy's total for today.
            words = wait_for_qa_frame(session, frames / "usage-card.png", "studio", "usage", "7 days")
            # KWin drops a click that arrives together with the pointer in a new window.
            send_qa_input(helper, session, "move", str(size[0] // 2), str(size[1] // 2))
            click_qa_word(helper, session, words, "Usage")
            words = wait_for_qa_frame(
                session, frames / "usage-proxy.png", "11m", "5m today", "claude code", "codex",
                "other", "cache read", "done", region=(size[0] - 600, size[1] - 620, 600, 620),
            )
            labels = {word["text"].casefold() for word in words}
            if labels.intersection({"local", "proxy", "partial", "unreadable", "verified."}):
                raise AssertionError("Proxy totals must stand alone without local controls or warnings")
            def control_top(frame):
                return int(next(word["top"] for word in frame if word["text"].lower() == "past"))

            initial = control_top(words)
            click_qa_word(helper, session, words, "30")
            if not requested.wait(timeout=3):
                raise AssertionError("Expected a monthly request")
            try:
                pending = read_qa_frame(session, frames / "usage-pending.png")
            finally:
                release.set()
            words = wait_for_qa_frame(session, frames / "usage-month.png", "30m", "last 30 days")
            positions = [initial, control_top(pending), control_top(words)]
            if max(positions) - min(positions) > 2:
                raise AssertionError(f"Usage controls moved during a range change: {positions}")
            pending_text = " ".join(word["text"].lower() for word in pending)
            if "11m" not in pending_text or "offline" in pending_text or "connecting" in pending_text:
                raise AssertionError("Expected a live weekly reading until the monthly reply")
            click_qa_word(helper, session, words, "7")
            wait_for_qa_frame(session, frames / "usage-denied.png", "denied access", absent="8.72m")
            send_qa_input(helper, session, "type", "u")
            wait_for_qa_frame(session, frames / "usage-error-compact.png", "unavailable")
            # Removing the proxy from the profile selects local sessions on refresh.
            config.write_text('[[host]]\nname = "Office"\nsource = "local"\n', encoding="utf-8")
            send_qa_input(helper, session, "type", "r")
            wait_for_qa_frame(session, frames / "usage-refresh.png", "office", "usage")
            send_qa_input(helper, session, "type", "u")
            words = wait_for_qa_frame(
                session, frames / "usage-local.png", "8.72m", "1.84m today", "claude code",
                absent="11m",
            )
            codex = next(word for word in words if word["text"].casefold() == "codex")
            chart_x = int(codex["left"]) + 130
            send_qa_input(helper, session, "move", str(chart_x), str(int(codex["top"]) + 110))
            words = wait_for_qa_frame(session, frames / "usage-day.png", "total", "8.72m")
            send_qa_input(helper, session, "type", "r")
            words = wait_for_qa_frame(session, frames / "usage-recovered.png", "8.72m", "done")
            if requests != ["/summary", "/summary?range=30d", "/summary"]:
                raise AssertionError("Local mode must not request the proxy")
            click_qa_word(helper, session, words, "90")
            words = wait_for_qa_frame(session, frames / "usage-quarter.png", "last 90 days")
            click_qa_word(helper, session, words, "Past")
            words = wait_for_qa_frame(session, frames / "usage-hours.png", "past 24 hours")
            click_qa_word(helper, session, words, "30")
            words = wait_for_qa_frame(session, frames / "usage-month-local.png", "last 30 days")
            click_qa_word(helper, session, words, "Done")
            # Text recognition reads the graph beside the caption as letters, so leave it out.
            caption = (size[0] - 205, size[1] - 100, 170, 56)
            wait_for_qa_frame(
                session, frames / "usage-collapsed.png", "8.72m", "30 days", region=caption,
            )
            stop_process(running)
            running = start_app(binary, config, session, env_overrides={
                "XDG_CONFIG_HOME": str(home), "CODEX_HOME": str(sessions.parent),
                "CLAUDE_CONFIG_DIR": str(projects.parent), "TZ": "UTC",
            })
            wait_for_qa_frame(session, frames / "usage-restart.png", "30 days", region=caption)
            send_qa_input(helper, session, "type", "u")
            wait_for_qa_frame(session, frames / "usage-key.png", "8.72m", "last 30 days", "done")
            send_qa_input(helper, session, "type", "u")
            wait_for_qa_frame(
                session, frames / "usage-key-closed.png", "8.72m", "30 days", region=caption,
            )
        finally:
            stop_process(running)
