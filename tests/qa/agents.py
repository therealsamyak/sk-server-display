"""Exercise both agent views using isolated, synthetic provider transcripts."""
from contextlib import contextmanager
from datetime import datetime, time, timedelta, timezone
from http.server import BaseHTTPRequestHandler, HTTPServer
from threading import Thread
import json
from pathlib import Path

from session import NestedSession, stop_process, start_app
from driver import click_qa_word, send_qa_input, wait_for_qa_frame


@contextmanager
def usage_proxy(start):
    requests = []
    payload = json.dumps({
        "start_date": start.isoformat(),
        "days": [0, 0, 0, 0, 0, 6_000_000, 5_000_000],
        "providers_today": {"codex": 1_000_000, "claude": 3_000_000},
        "cached_today": 2_000_000,
    }).encode()

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            requests.append(self.path)
            authenticated = self.headers.get("Authorization") == "Bearer fixture-token"
            if not authenticated or len(requests) > 1:
                self.send_response(403)
                self.send_header("Content-Length", "0")
                self.end_headers()
                return
            self.send_response(200)
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)

        def log_message(self, *args):
            pass

    with HTTPServer(("127.0.0.1", 0), Handler) as server:
        worker = Thread(target=server.serve_forever)
        worker.start()
        try:
            yield server.server_port, requests
        finally:
            server.shutdown()
            worker.join()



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
    panel_region = (620, 265, 680, 550)
    with usage_proxy(now.date() - timedelta(days=6)) as (port, requests):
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
            wait_for_qa_frame(session, frames / "studio.png", "studio")
            send_qa_input(helper, session, "type", "u")
            words = wait_for_qa_frame(session, frames / "usage.png", "1.84m", "8.72m", "pin")
            click_qa_word(helper, session, words, "Pin")
            wait_for_qa_frame(session, frames / "pinned.png", "expand", "1.84m")
            send_qa_input(helper, session, "type", "p")
            words = wait_for_qa_frame(
                session, frames / "expanded.png", "cached today", "8.72m", "proxy usage",
                absent="expand", region=panel_region,
            )
            if requests:
                raise AssertionError("The local view requested proxy usage")
            click_qa_word(helper, session, words, "Proxy")
            words = wait_for_qa_frame(
                session, frames / "proxy-usage.png", "5.00m", "11.00m", "cached today 2.00m",
                absent="8.72m", region=panel_region,
            )
            if requests != ["/summary"]:
                raise AssertionError("Expected one usage summary request")
            click_qa_word(helper, session, words, "Local")
            words = wait_for_qa_frame(
                session, frames / "local-usage.png", "1.84m", "8.72m",
                absent="11.00m", region=panel_region,
            )
            click_qa_word(helper, session, words, "Proxy")
            words = wait_for_qa_frame(
                session, frames / "proxy-denied.png", "proxy denied access", region=panel_region,
            )
            click_qa_word(helper, session, words, "Local")
            wait_for_qa_frame(
                session, frames / "local-recovered.png", "1.84m", "8.72m", region=panel_region,
            )
        finally:
            stop_process(running)
