"""Check that a column with more cards than fit scrolls, and that others stay still."""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import time
from contextlib import contextmanager
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import Thread

from driver import (
    DashboardCheckFailed, qa_readings, read_qa_frame, wait_for_qa_frame,
)
from session import LocalServer, QaSession, start_app, start_qa_session, stop_process

WIDTH = 1920
HEIGHT = 1080
# Title position of the last host card when the whole card is above the bottom padding.
WHOLE_LAST_CARD = range(HEIGHT - 145, HEIGHT - 105)
NAMES = ("Alpha", "Bravo", "Charlie", "Delta", "Foxtrot", "Juliet", "Victor")
GIB = 1024**3
GLANCES = {
    "cpu": {"total": 12.0},
    "mem": {"total": 16 * GIB, "used": 6 * GIB},
    "load": {"min1": 0.5},
    "percpu": [{"cpu_number": core, "total": 10.0 + core} for core in range(8)],
    "fs": [{"device_name": "/dev/fixture", "size": 500 * GIB, "used": 200 * GIB}],
    "sensors": [],
    "network": [],
    "uptime": "3 days, 1:00:00",
}


@contextmanager
def glances_server():
    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            payload = GLANCES.get(self.path.removeprefix("/api/4/"))
            if payload is None:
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

    with LocalServer(("127.0.0.1", 0), Handler) as server:
        worker = Thread(target=server.serve_forever)
        worker.start()
        try:
            yield server.server_port
        finally:
            server.shutdown()
            worker.join()


def write_profile(home: Path, port: int, names: tuple[str, ...], wallpapers: str = "") -> dict[str, str]:
    folder = home / "server-status-display"
    folder.mkdir(parents=True)
    (folder / "config.toml").write_text("".join(
        f'[[host]]\nname = "{name}"\nsource = "glances"\nurl = "http://127.0.0.1:{port}"\n'
        for name in names
    ) + wallpapers, encoding="utf-8")
    return {"XDG_CONFIG_HOME": str(home), "TZ": "UTC"}


def word_tops(words: list[dict[str, str]]) -> dict[str, int]:
    return {word["text"].lower(): int(word["top"]) for word in words}


def wait_for_word_top(
    session: QaSession, screenshot: Path, label: str, expected: range, absent: str = "",
) -> dict[str, int]:
    started = time.monotonic()
    while time.monotonic() < started + 10:
        for words in qa_readings(session, screenshot, None, time.monotonic() - started):
            tops = word_tops(words)
            if absent and absent in tops:
                break
            if tops.get(label, -1) in expected:
                return tops
        time.sleep(0.15)
    raise DashboardCheckFailed(f"{label} not at {expected} in {screenshot.name}: {tops.get(label)}")


def near(top: int) -> range:
    return range(top - 3, top + 4)


def wait_for_open_window(session: QaSession, screenshot: Path, *expected: str) -> dict[str, int]:
    wait_for_qa_frame(session, screenshot, *expected)
    time.sleep(1)  # KWin moves a new window while it opens.
    return word_tops(wait_for_qa_frame(session, screenshot, *expected))


def enter_window(session: QaSession, y: int) -> None:
    # The app loses input that arrives together with the pointer in a new window.
    session.send_input("move", "300", str(y))
    time.sleep(0.3)


def drag(session: QaSession, start: tuple[int, int], end: tuple[int, int]) -> None:
    session.send_input("drag", *map(str, (*start, *end)))


def check_overflowing_column(
    binary: Path, session: QaSession, env: dict[str, str], frames: Path,
) -> None:
    weekday = datetime.now(timezone.utc).strftime("%A").lower()
    running = start_app(binary, None, session, env_overrides=env)
    try:
        rest = wait_for_open_window(
            session, frames / "overflow-before.png", "alpha", "charlie", "juliet", "40%", weekday,
        )
        if rest.get("victor", HEIGHT) in WHOLE_LAST_CARD:
            raise DashboardCheckFailed("Seven cards fit, so nothing can scroll")
        y = rest["charlie"]
        enter_window(session, y)
        session.send_input("scroll", "300", str(y), "20")
        end = wait_for_word_top(session, frames / "overflow-after.png", "victor", WHOLE_LAST_CARD)
        drag(session, (300, y), (300, y + 300))
        # A drag that ends on a card must not open it.
        wait_for_word_top(
            session, frames / "overflow-dragged.png", "alpha", near(rest["alpha"]), absent="done",
        )
        # Scroll to the last card and open it.
        session.send_input("scroll", "300", str(y), "20")
        wait_for_word_top(session, frames / "overflow-end.png", "victor", near(end["victor"]))
        session.send_input("click", "300", str(end["victor"]))
        opened = word_tops(wait_for_qa_frame(
            session, frames / "overflow-expanded.png", "victor", "done", "load", weekday,
        ))
        if opened["victor"] >= end["victor"]:
            raise DashboardCheckFailed("The expanded card did not come into view")
        # The wheel moves the column again after the content of the expanded card ends.
        for _ in range(3):
            session.send_input("scroll", "300", str(opened["victor"]), "-20")
        top = wait_for_word_top(
            session, frames / "overflow-expanded-top.png", "alpha", near(rest["alpha"]),
        )
        for tops in (end, opened, top):
            if tops.get(weekday) not in near(rest[weekday]):
                raise DashboardCheckFailed("The clock moved with the cards")
    finally:
        stop_process(running)


def check_fitting_column(
    binary: Path, session: QaSession, env: dict[str, str], frames: Path,
) -> None:
    running = start_app(binary, None, session, env_overrides=env)
    try:
        before = wait_for_open_window(
            session, frames / "fitting-before.png", "alpha", "bravo", "charlie", "40%",
        )
        y = before["bravo"]
        enter_window(session, y)
        session.send_input("scroll", "300", str(y), "20")
        drag(session, (300, y), (300, y - 200))
        time.sleep(0.5)
        after = word_tops(read_qa_frame(session, frames / "fitting-after.png"))
        for label in ("alpha", "bravo", "charlie"):
            if before[label] != after.get(label):
                raise DashboardCheckFailed(f"{label} moved in a column that fits")
    finally:
        stop_process(running)


def slideshow_config(home: Path) -> str:
    """Two solid images: side columns first, then the band."""
    for name, color in (("split", "#203040"), ("bottom", "#403020")):
        subprocess.run(
            ["magick", "-size", f"{WIDTH}x{HEIGHT}", f"xc:{color}", str(home / f"{name}.png")],
            check=True,
        )
    return '[wallpapers]\nplay = "favorites"\nfavorites = ["split", "bottom"]\n' + "".join(
        f'[[wallpapers.images]]\nid = "{name}"\npath = "{(home / name).as_posix()}.png"\n'
        f'placement = "{name}"\nappearance = "opaque"\n'
        for name in ("split", "bottom")
    )


def check_slideshow_drags(
    binary: Path, session: QaSession, env: dict[str, str], frames: Path,
) -> None:
    running = start_app(binary, None, session, env_overrides=env)
    try:
        side = wait_for_open_window(
            session, frames / "slide-side.png", "alpha", "juliet", "40%",
        )
        time.sleep(1)  # Both slides must be decoded before a swipe can show the next one.
        y = side["foxtrot"]
        enter_window(session, y)
        drag(session, (300, y), (300, y - 300))
        wait_for_word_top(session, frames / "slide-scrolled.png", "victor", WHOLE_LAST_CARD)
        drag(session, (500, y), (100, y))
        # The next slide shows its band, which starts lower, from the first card.
        band = wait_for_word_top(
            session, frames / "slide-band.png", "alpha", range(side["alpha"] + 20, HEIGHT // 2),
        )
        session.send_input("scroll", "300", str(y), "20")
        wait_for_word_top(session, frames / "slide-band-scrolled.png", "victor", WHOLE_LAST_CARD)
        if band.get("victor", HEIGHT) in WHOLE_LAST_CARD:
            raise DashboardCheckFailed("The band shows seven cards, so nothing can scroll")
        drag(session, (100, y), (500, y))
        wait_for_word_top(session, frames / "slide-returned.png", "alpha", near(side["alpha"]))
    finally:
        stop_process(running)


def check_touch_scrolling(
    binary: Path, session: QaSession, env: dict[str, str], frames: Path,
) -> None:
    """One finger scrolls the cards, an open card and Settings, and a tap still selects."""
    def touch(start: tuple[int, int], end: tuple[int, int]) -> None:
        session.send_input("touch", *map(str, (*start, *end)))

    running = start_app(binary, None, session, env_overrides=env)
    try:
        rest = wait_for_open_window(session, frames / "touch-before.png", "alpha", "charlie", "juliet", "40%")
        y = rest["charlie"]
        enter_window(session, y)
        touch((300, y + 300), (300, y - 100))
        end = wait_for_word_top(
            session, frames / "touch-scrolled.png", "victor", WHOLE_LAST_CARD, absent="done",
        )
        touch((300, end["victor"]), (300, end["victor"]))
        opened = word_tops(wait_for_qa_frame(session, frames / "touch-tapped.png", "victor", "done", "load"))
        touch((300, opened["victor"] + 40), (300, opened["victor"] + 440))
        wait_for_qa_frame(session, frames / "touch-card.png", "alpha", "done")

        touch((WIDTH - 85, 57), (WIDTH - 85, 57))
        gallery = word_tops(wait_for_qa_frame(session, frames / "touch-settings.png", "search", "kokomi", "rosaria"))
        touch((900, 900), (900, 600))
        wait_for_word_top(
            session, frames / "touch-gallery.png", "rosaria", near(gallery["rosaria"] - 300), absent="done",
        )
    finally:
        stop_process(running)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    binary = args.app.resolve(strict=True)
    args.out.mkdir(parents=True)
    with TemporaryDirectory(prefix="overflow-") as directory, glances_server() as port:
        scratch = Path(directory)
        session = start_qa_session(f"overflow-{os.getpid()}", WIDTH, HEIGHT)
        try:
            env = write_profile(scratch / "seven", port, NAMES)
            check_overflowing_column(binary, session, env, args.out)
            print("PASS: Scroll seven host cards and expand the last one.", flush=True)
            env = write_profile(scratch / "three", port, NAMES[:3])
            check_fitting_column(binary, session, env, args.out)
            print("PASS: Keep three host cards in place.", flush=True)
            env = write_profile(scratch / "slides", port, NAMES, slideshow_config(scratch))
            check_slideshow_drags(binary, session, env, args.out)
            print("PASS: Scroll with vertical drags and change slides with horizontal drags.", flush=True)
            if sys.platform == "linux":
                env = write_profile(scratch / "touch", port, NAMES, '[wallpapers]\npresets = "."\n')
                check_touch_scrolling(binary, session, env, args.out)
                print("PASS: Scroll the cards, an open card and Settings with one finger.", flush=True)
        finally:
            session.stop()


if __name__ == "__main__":
    main()
