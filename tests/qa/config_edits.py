"""Check that a configuration edit renews only the changed cards."""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import time
from collections import Counter
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import Thread

from driver import (
    DashboardCheckFailed, build_qa_input, click_qa_word, read_qa_frame, send_qa_input, wait_for_qa_frame,
)
from overflow import GLANCES, enter_window, wait_for_open_window
from session import NestedSession, start_app, start_nested_session, stop_process

WIDTH = 1920
HEIGHT = 1080
BTOP_TITLE_REGION = (347, 196, 1230, 48)


@contextmanager
def glances_hosts():
    """One Glances server for each path prefix. Hosts that start with `silent` give errors."""
    polls: Counter[str] = Counter()

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            host, _, plugin = self.path.lstrip("/").partition("/api/4/")
            polls[host] += plugin == "cpu"
            payload = {**GLANCES, "cpu": {"total": 95.0}, "processlist": []}.get(plugin)
            if payload is None or host.startswith("silent"):
                self.send_error(404)
                return
            body = json.dumps(payload).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args):
            pass

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        worker = Thread(target=server.serve_forever)
        worker.start()
        try:
            yield server.server_port, polls
        finally:
            server.shutdown()
            worker.join()


def write_hosts(config: Path, port: int, *hosts: tuple[str, str]) -> None:
    config.write_text("".join(
        f'[[host]]\nname = "{name}"\nsource = "glances"\nurl = "http://127.0.0.1:{port}/{host}"\nshow_btop = true\n'
        for name, host in hosts
    ), encoding="utf-8")


def graph_bars(frame: Path) -> int:
    """Red bars of the CPU graph in the host column: the most in one pixel row."""
    pixels = subprocess.check_output(
        ["magick", str(frame), "-crop", f"{WIDTH // 3}x{HEIGHT}+0+0", "+repage", "-depth", "8", "rgb:-"],
    )
    most = 0
    for row in range(0, len(pixels), WIDTH):
        red = [pixels[at] > 180 and pixels[at + 1] < 110 and pixels[at + 2] < 110 for at in range(row, row + WIDTH, 3)]
        most = max(most, sum(now and not before for before, now in zip([False, *red], red)))
    return most


def check_config_edits(
    binary: Path, session: NestedSession, helper: Path, home: Path, frames: Path,
) -> None:
    config = home / "server-status-display" / "config.toml"
    config.parent.mkdir(parents=True)
    with glances_hosts() as (port, polls):
        write_hosts(config, port, ("Alpha", "alpha"), ("Bravo", "bravo"))
        running = start_app(binary, None, session, env_overrides={"XDG_CONFIG_HOME": str(home), "TZ": "UTC"})
        try:
            tops = wait_for_open_window(session, frames / "start.png", "alpha", "bravo", "95%")
            enter_window(helper, session, tops["alpha"])
            send_qa_input(helper, session, "click", "300", str(tops["alpha"]))
            wait_for_qa_frame(session, frames / "expanded.png", "alpha", "done", "btop")
            time.sleep(8)  # Four more bars in the graph.
            read_qa_frame(session, frames / "graph-before.png")
            before = graph_bars(frames / "graph-before.png")
            if before < 4:
                raise DashboardCheckFailed(f"The graph has only {before} bars before the edit")

            # Add a card first, change the source of Bravo, and move and rename Alpha.
            write_hosts(config, port, ("Juliet", "juliet"), ("Bravo", "silent-bravo"), ("Renamed", "alpha"))
            send_qa_input(helper, session, "type", "r")
            words = wait_for_qa_frame(
                session, frames / "edited.png", "juliet", "bravo", "connecting", "renamed", "done", absent="alpha",
            )
            after = graph_bars(frames / "edited.png")
            if after < before:
                raise DashboardCheckFailed(f"The graph went from {before} to {after} bars")
            polls.clear()
            time.sleep(5)
            if polls["bravo"] or not all(polls[host] for host in ("alpha", "juliet", "silent-bravo")):
                raise DashboardCheckFailed(f"The app reads the wrong hosts: {polls}")

            click_qa_word(helper, session, words, "btop")
            wait_for_qa_frame(session, frames / "btop.png", "renamed", "close", region=BTOP_TITLE_REGION)
            write_hosts(config, port, ("Final", "alpha"), ("Bravo", "bravo"))
            send_qa_input(helper, session, "type", "r")
            wait_for_qa_frame(session, frames / "btop-kept.png", "final", "close", region=BTOP_TITLE_REGION)
            write_hosts(config, port, ("Bravo", "bravo"))
            send_qa_input(helper, session, "type", "r")
            wait_for_qa_frame(session, frames / "host-removed.png", "bravo", "95%", absent="close")
        finally:
            stop_process(running)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True, help="New directory for the screenshots.")
    args = parser.parse_args()
    binary = args.app.resolve(strict=True)
    args.out.mkdir(parents=True)
    with TemporaryDirectory(prefix="config-edits-") as directory:
        scratch = Path(directory)
        helper = scratch / "qa-input"
        build_qa_input(helper)
        session = start_nested_session(f"config-edits-{os.getpid()}", WIDTH, HEIGHT)
        try:
            check_config_edits(binary, session, helper, scratch / "home", args.out)
            print("PASS: Keep the open card, its graph and btop when other hosts change.", flush=True)
        finally:
            session.stop()


if __name__ == "__main__":
    main()
