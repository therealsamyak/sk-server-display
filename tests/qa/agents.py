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
def usage_proxy(now, *, deny_repeated_week=True, widest_totals=False):
    now = now.astimezone(timezone(timedelta(hours=-8)))
    requests = []
    requested, release = Event(), Event()
    endpoint = "/v1/usage"
    payloads = {
        endpoint: {
            "start_date": (now.date() - timedelta(days=6)).isoformat(),
            "days": [0, 0, 0, 0, 0, 6_000_000, 5_000_000],
            "providers": {
                "codex": [0, 0, 0, 0, 0, 2_000_000, 1_000_000],
                "claude": [0, 0, 0, 0, 0, 2_000_000, 2_000_000],
                "antigravity": [0, 0, 0, 0, 0, 1_000_000, 1_000_000],
            },
            "incomplete": True,
            "tokens": {
                "input": 1_500_000, "cache_read": 7_500_000,
                "cache_write": 500_000, "output": 1_500_000,
            },
        },
        f"{endpoint}?range=24h": {
            "start_time": now.replace(hour=0, minute=0, second=0, microsecond=0).isoformat(timespec="milliseconds"),
            "days": [1_000_000] * 24,
            "providers": {"codex": [200_000] * 24, "claude": [300_000] * 24, "antigravity": [100_000] * 24},
            "incomplete": True,
        },
    }
    if widest_totals:
        payloads[endpoint] |= {
            "days": [0, 0, 0, 0, 0, 50_000_000_000, 49_990_000_000],
            "providers": {
                "codex": [0, 0, 0, 0, 0, 18_330_000_000, 15_000_000_000],
                "claude": [0, 0, 0, 0, 0, 14_770_000_000, 13_000_000_000],
                "antigravity": [0, 0, 0, 0, 0, 11_120_000_000, 10_000_000_000],
            },
            "tokens": {
                "input": 11_110_000_000, "cache_read": 66_660_000_000,
                "cache_write": 11_110_000_000, "output": 11_110_000_000,
            },
        }
    for days in (30, 90):
        payloads[f"{endpoint}?range={days}d"] = {
            "start_date": (now.date() - timedelta(days=days - 1)).isoformat(),
            "days": [1_000_000] * days,
            "providers": {"codex": [0] * days, "claude": [0] * days},
            "incomplete": True,
        }

    service_responses = {
        "/api/status-page/fixture": {"publicGroupList": [{"monitorList": [{"id": 1, "name": "Fixture"}]}]},
        "/api/status-page/heartbeat/fixture": {"heartbeatList": {
            "1": [{"status": 1, "time": "2026-12-19 12:00:00"}],
        }},
    }

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            if self.path in service_responses:
                self.send_json(service_responses[self.path])
                return
            requests.append(self.path)
            if self.headers.get("Authorization") != "Bearer fixture-token":
                self.send_error(401)
                return
            if self.path not in payloads:
                self.send_error(404)
                return
            if deny_repeated_week and self.path == endpoint and requests.count(endpoint) > 1:
                self.send_error(401)
                return
            if self.path == f"{endpoint}?range=30d":
                requested.set()
                release.wait(timeout=4)
            self.send_json(payloads[self.path])

        def send_json(self, payload):
            body = json.dumps(payload).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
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
            timestamp = now if day == now.date() else datetime.combine(day, time(0), timezone.utc)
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
    with usage_proxy(now) as (port, requests, requested, release):
        config.write_text(
            '[[host]]\nname = "Studio"\nsource = "local"\n'
            f'\n[ai_usage.proxy]\nurl = "http://127.0.0.1:{port}/v1/usage"\n'
            'token_env = "SSD_QA_USAGE_TOKEN"\n',
            encoding="utf-8",
        )
        running = start_app(binary, config, session, env_overrides={
            "XDG_CONFIG_HOME": str(home), "CODEX_HOME": str(sessions.parent),
            "CLAUDE_CONFIG_DIR": str(projects.parent), "TZ": "UTC",
            "SSD_QA_USAGE_TOKEN": "fixture-token",
        })
        try:
            # The collapsed card shows the proxy's selected range.
            words = wait_for_qa_frame(session, frames / "usage-card.png", "studio", "usage", "7 days")
            # KWin drops a click that arrives together with the pointer in a new window.
            send_qa_input(helper, session, "move", str(size[0] // 2), str(size[1] // 2))
            click_qa_word(helper, session, words, "Usage")
            card = (size[0] - 600, size[1] - 620, 600, 620)
            words = wait_for_qa_frame(
                session, frames / "usage-proxy.png", "11m", "codex", "claude", "gemini", "other", "cache read", "done",
                absent="today", region=card,
            )
            labels = {word["text"].casefold() for word in words}
            if labels.intersection({"local", "proxy", "partial", "unreadable", "verified.", "code", "total"}):
                raise AssertionError("Unexpected source control, warning or provider label")
            # Text recognition can add letters to the end of a colored name.
            summary_tops = [int(word["top"]) for word in words
                            if word["text"].casefold().startswith(("codex", "claude", "gemini", "other"))]
            if len(summary_tops) != 4 or max(summary_tops) - min(summary_tops) > 3:
                raise AssertionError("Usage providers must be in the same row")

            def control_top(frame):
                return int(next(word["top"] for word in frame if word["text"].lower() == "past"))

            def wait_for_total(name, total, *expected, absent):
                """Read the large total apart from the graph, which hides it from text recognition."""
                words = wait_for_qa_frame(session, frames / f"{name}.png", *expected, "done", absent=absent, region=card)
                summary = (card[0], control_top(words) + 24, card[2], 58)
                wait_for_qa_frame(session, frames / f"{name}-total.png", total, region=summary)
                return words

            initial = control_top(words)
            click_qa_word(helper, session, words, "30")
            if not requested.wait(timeout=3):
                raise AssertionError("Expected a monthly request")
            try:
                pending = read_qa_frame(session, frames / "usage-pending.png", card)
            finally:
                release.set()
            words = wait_for_total("usage-month", "30m", absent="last 30 days")
            positions = [initial, control_top(pending), control_top(words)]
            if max(positions) - min(positions) > 2:
                raise AssertionError(f"Usage controls moved during a range change: {positions}")
            pending_text = " ".join(word["text"].lower() for word in pending)
            if "11m" not in pending_text or "offline" in pending_text or "connecting" in pending_text:
                raise AssertionError("Expected a live weekly reading until the monthly reply")
            click_qa_word(helper, session, words, "90")
            words = wait_for_total("usage-proxy-quarter", "90m", absent="last 90 days")
            click_qa_word(helper, session, words, "Past")
            words = wait_for_total("usage-proxy-hours", "24m", absent="past 24 hours")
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
                session, frames / "usage-local.png", "8.72m", "claude", "done",
                absent="11m", region=card,
            )
            codex = next(word for word in words if word["text"].casefold() == "codex")
            chart_x = size[0] - 68
            send_qa_input(helper, session, "move", str(chart_x), str(int(codex["top"]) + 75))
            words = wait_for_qa_frame(session, frames / "usage-day.png", "total 1.84m", "8.72m", region=card)
            send_qa_input(helper, session, "type", "r")
            words = wait_for_qa_frame(session, frames / "usage-recovered.png", "8.72m", "done", region=card)
            if requests != [
                "/v1/usage", "/v1/usage?range=30d", "/v1/usage?range=90d",
                "/v1/usage?range=24h", "/v1/usage",
            ]:
                raise AssertionError(f"Unexpected usage requests during range changes or refresh: {requests}")
            def first_day(days):
                day = now.date() - timedelta(days=days - 1)
                return f"{day:%b} {day.day}".lower()

            click_qa_word(helper, session, words, "90")
            words = wait_for_qa_frame(session, frames / "usage-quarter.png", first_day(90), "done", region=card)
            click_qa_word(helper, session, words, "Past")
            words = wait_for_qa_frame(
                session, frames / "usage-hours.png", "1.84m", "done", absent=first_day(90), region=card,
            )
            click_qa_word(helper, session, words, "30")
            words = wait_for_qa_frame(session, frames / "usage-month-local.png", first_day(30), "done", region=card)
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
            wait_for_qa_frame(session, frames / "usage-key.png", "8.72m", first_day(30), "done", region=card)
            send_qa_input(helper, session, "type", "u")
            wait_for_qa_frame(
                session, frames / "usage-key-closed.png", "8.72m", "30 days", region=caption,
            )
        finally:
            stop_process(running)
