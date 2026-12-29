"""Check that the collapsed Services card lists failing services until they recover."""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import time
from contextlib import contextmanager
from datetime import datetime, timedelta, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import Thread

from agents import usage_proxy
from driver import DashboardCheckFailed, build_qa_input, read_qa_frame, send_qa_input
from session import NestedSession, start_app, start_nested_session, stop_process

WIDTH = 1920
HEIGHT = 1080
UP, DOWN, PENDING = 1, 0, 2
CHECKS = 100
# The app reads Uptime Kuma every 30 seconds.
POLL_TIMEOUT = 45


class KumaFixture:
    """Services on a local status page. An outage is a length in seconds."""

    def __init__(self) -> None:
        self.services: dict[str, list[dict[str, object]]] = {}
        self.fails = False

    def set_outages(self, outages: dict[str, float | None]) -> None:
        self.services = {name: self.checks(outage) for name, outage in outages.items()}

    @staticmethod
    def checks(outage: float | None) -> list[dict[str, object]]:
        """One check each minute. The outage starts with two pending retries."""
        now = datetime.now(timezone.utc)
        times = [now - timedelta(minutes=age) for age in range(CHECKS)]
        if outage is not None:
            start = now - timedelta(seconds=outage)
            times = [start + timedelta(minutes=minute) for minute in range(-CHECKS, int(outage // 60) + 1)]
            times = times[-CHECKS:]
        else:
            start = now + timedelta(days=1)
            times.reverse()
        beats = []
        for at in times:
            failing = round((at - start).total_seconds() / 60)
            status = UP if failing < 0 else PENDING if failing < 2 and outage >= 180 else DOWN
            beats.append({"status": status, "time": at.strftime("%Y-%m-%d %H:%M:%S.%f")[:-3]})
        return beats

    def response(self, path: str) -> dict[str, object] | None:
        if self.fails and path.startswith("/api/status-page"):
            return None
        if path == "/api/status-page/fixture":
            monitors = [{"id": index, "name": name} for index, name in enumerate(self.services)]
            return {"publicGroupList": [{"monitorList": monitors}]}
        if path == "/api/status-page/heartbeat/fixture":
            return {"heartbeatList": dict(zip(map(str, range(len(self.services))), self.services.values()))}
        if path == "/api/summary":
            return {"data": {"summary": {
                name: {"device": {"device_name": name, "capacity": 4 * 10**12, "device_status": 0}, "smart": {"temp": 38}}
                for name in ("sda", "sdb", "sdc", "nvme0")
            }}}
        return None


@contextmanager
def kuma_server():
    fixture = KumaFixture()

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            payload = fixture.response(self.path)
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

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        worker = Thread(target=server.serve_forever)
        worker.start()
        try:
            yield server.server_port, fixture
        finally:
            server.shutdown()
            worker.join()


def write_profile(home: Path, port: int, placement: str, usage_port: int | None = None) -> dict[str, str]:
    """Profile with a plain image, so the cards use the given placement."""
    folder = home / "server-status-display"
    folder.mkdir(parents=True)
    image = home / "plain.png"
    subprocess.run(["magick", "-size", "64x36", "xc:#203040", str(image)], check=True)
    (folder / "config.toml").write_text(
        '[[host]]\nname = "Office"\nsource = "local"\n'
        f'[uptime_kuma]\nurl = "http://127.0.0.1:{port}"\nstatus_page = "fixture"\n'
        f'[scrutiny]\nurl = "http://127.0.0.1:{port}"\n'
        + (f'[usage_proxy]\nurl = "http://127.0.0.1:{usage_port}/v1/usage"\ntoken_env = "SSD_QA_USAGE_TOKEN"\n'
           if usage_port else ""),
        encoding="utf-8",
    )
    (folder / "status-display-state.toml").write_text(
        '[settings]\nslideshows = []\n[settings.favorites]\nname = "Favorites"\nstyles = [1]\n'
        f'interval_minutes = 60\n[[imports]]\nid = 1\nname = "Plain"\npath = "{image}"\n'
        f'placement = "{placement}"\nappearance = "opaque"\n[playback]\nmode = "fixed"\nselection = 1\n',
        encoding="utf-8",
    )
    return {"XDG_CONFIG_HOME": str(home), "TZ": "UTC", "SSD_QA_USAGE_TOKEN": "fixture-token"}


def wait_for_card(
    session: NestedSession, frame: Path, *expected: str, absent: tuple[str, ...] = (),
) -> dict[str, tuple[int, int]]:
    """Wait for all the expected words and return the position of each word."""
    deadline = time.monotonic() + POLL_TIMEOUT
    while time.monotonic() < deadline:
        words = read_qa_frame(session, frame)
        found = {word["text"].lower(): (int(word["left"]), int(word["top"])) for word in words}
        if all(word in found for word in expected) and not any(word in found for word in absent):
            return found
        time.sleep(0.15)
    raise DashboardCheckFailed(f"Expected {expected}, without {absent}, in {frame.name}: {sorted(found)}")


def check_outage_and_recovery(
    binary: Path, session: NestedSession, helper: Path, scratch: Path, frames: Path, placement: str,
) -> None:
    with (kuma_server() as (port, kuma),
          usage_proxy(datetime.now(timezone.utc), deny_repeated_week=False) as (usage_port, *_)):
        env = write_profile(scratch / placement, port, placement, usage_port)
        kuma.set_outages({"Bookshelf": None, "Recipes": None, "Gallery": None})
        running = start_app(binary, None, session, env_overrides=env)
        try:
            names = ("bookshelf", "recipes", "gallery")
            before = wait_for_card(session, frames / f"{placement}-up.png", "services", "sda", "usage", absent=names)
            send_qa_input(helper, session, "type", "u")
            usage = wait_for_card(session, frames / f"{placement}-usage.png", "services", "usage", "sda", "done")
            send_qa_input(helper, session, "type", "u")
            wait_for_card(session, frames / f"{placement}-usage-closed.png", "services", "sda", absent=("done",))
            kuma.set_outages({"Bookshelf": None, "Recipes": 725, "Gallery": None})
            failing = wait_for_card(
                session, frames / f"{placement}-failing.png", "services", "recipes", "usage",
                absent=("bookshelf", "gallery"),
            )
            if failing["usage"][1] - failing["services"][1] < before["usage"][1] - before["services"][1] + 20:
                raise DashboardCheckFailed("The Services card did not grow")
            wait_for_timer(session, frames / f"{placement}-timer.png", "recipes", "012", "013")
            x, y = failing["recipes"]
            send_qa_input(helper, session, "move", str(x + 5), str(y + 5))
            time.sleep(0.3)
            send_qa_input(helper, session, "click", str(x + 5), str(y + 5))
            full = wait_for_card(session, frames / f"{placement}-full.png", *names, "done")
            x, y = full["done"]
            send_qa_input(helper, session, "click", str(x + 5), str(y + 5))
            closed = wait_for_card(
                session, frames / f"{placement}-closed.png", "recipes", absent=("bookshelf", "gallery", "done"),
            )
            if abs(closed["services"][1] - failing["services"][1]) > 3:
                raise DashboardCheckFailed("The card did not return to the failing services")
            # Another open card of the section takes the room of the failing services.
            send_qa_input(helper, session, "type", "u")
            small = wait_for_card(
                session, frames / f"{placement}-failing-usage.png", "services", "usage", "sda", "done", absent=names,
            )
            for label in ("services", "usage", "done", "sda"):
                if abs(small[label][1] - usage[label][1]) > 3:
                    raise DashboardCheckFailed(f"{label} moved: AI Usage does not have its full height")
            send_qa_input(helper, session, "type", "u")
            wait_for_timer(session, frames / f"{placement}-failing-again.png", "recipes", "012", "013")
            kuma.set_outages({"Bookshelf": None, "Recipes": None, "Gallery": None})
            after = wait_for_card(session, frames / f"{placement}-recovered.png", "services", absent=names)
            if abs(after["services"][1] - before["services"][1]) > 3:
                raise DashboardCheckFailed("The card did not return to its header")
        finally:
            stop_process(running)


def check_many_long_names(
    binary: Path, session: NestedSession, scratch: Path, frames: Path, placement: str,
) -> None:
    with kuma_server() as (port, kuma):
        env = write_profile(scratch / f"many-{placement}", port, placement)
        long_name = "{} archive with a very long descriptive service name for the whole team"
        letters = ("Alpha", "Bravo", "Charlie", "Delta", "Foxtrot", "Juliet", "Victor")
        # The first service is the newest failure, so it is not in the first rows.
        kuma.set_outages({
            long_name.format(name): 200 + 600 * index for index, name in enumerate(letters)
        } | {"Bookshelf": None})
        running = start_app(binary, None, session, env_overrides=env)
        try:
            found = wait_for_card(
                session, frames / f"many-{placement}.png", "services", "1/8", "victor", "delta", "more", "sda",
                absent=("alpha", "bravo", "charlie", "bookshelf"),
            )
            tops = [found[name][1] for name in ("victor", "juliet", "foxtrot", "delta", "more")]
            if tops != sorted(tops):
                raise DashboardCheckFailed(f"The longest outage is not first: {tops}")
        finally:
            stop_process(running)


def row_crop(frame: Path, name: tuple[int, int], *options: str) -> bytes:
    """The part of the 28% wide Services card from a service name to the right edge."""
    x, y = name
    right = WIDTH - 32
    return subprocess.check_output(
        ["magick", str(frame), "-crop", f"{right - x - 12}x24+{x}+{y - 5}", "+repage", *options],
    )


def read_timer(frame: Path, name: tuple[int, int]) -> str:
    """Digits of the timer in a row. The colon can be hidden, so it does not count."""
    image = row_crop(frame, name, "-colorspace", "Gray", "-negate", "-resize", "300%", "png:-")
    text = subprocess.check_output(
        ["tesseract", "stdin", "stdout", "--psm", "7"], input=image, stderr=subprocess.DEVNULL,
    ).decode()
    digits = re.search(r"[a-z]\s+([0-9oO]{1,2}\s?[:.]?\s?[0-9]{2})", text)
    return re.sub(r"\D", "", digits[1].replace("o", "0").replace("O", "0")) if digits else ""


def wait_for_timer(session: NestedSession, frame: Path, name: str, *digits: str) -> tuple[int, int]:
    deadline = time.monotonic() + POLL_TIMEOUT
    while time.monotonic() < deadline:
        found = wait_for_card(session, frame, name)
        if read_timer(frame, found[name]) in digits:
            return found[name]
        time.sleep(0.15)
    raise DashboardCheckFailed(f"The timer does not show {digits} in {frame.name}: {read_timer(frame, found[name])!r}")


def row_frames(session: NestedSession, frame: Path, name: tuple[int, int], count: int) -> set[bytes]:
    """Different looks of a row in `count` screenshots."""
    looks = set()
    for _ in range(count):
        read_qa_frame(session, frame)
        looks.add(row_crop(frame, name, "-colorspace", "Gray", "-depth", "8", "gray:-"))
    return looks


def check_timer(binary: Path, session: NestedSession, scratch: Path, frames: Path) -> None:
    with kuma_server() as (port, kuma):
        env = write_profile(scratch / "timer", port, "bottom")
        kuma.set_outages({"Recipes": 12 * 60 + 25})
        running = start_app(binary, None, session, env_overrides=env)
        try:
            name = wait_for_timer(session, frames / "timer-before.png", "recipes", "012")
            looks = row_frames(session, frames / "timer-blink.png", name, 12)
            if len(looks) != 2:
                raise DashboardCheckFailed(f"The colon has {len(looks)} looks, not 2")
            shown, hidden = looks
            width = len(shown) // 24
            changed = {index % width for index, pair in enumerate(zip(shown, hidden)) if pair[0] != pair[1]}
            # One character is 10 pixels wide.
            if max(changed) - min(changed) > 10:
                raise DashboardCheckFailed(f"The blink moved the text: columns {sorted(changed)}")
            # The fixture sends no newer check, so only the clock of the app moves the timer.
            wait_for_timer(session, frames / "timer-after.png", "recipes", "013")
        finally:
            stop_process(running)


def check_stale_timer(binary: Path, session: NestedSession, scratch: Path, frames: Path) -> None:
    with kuma_server() as (port, kuma):
        env = write_profile(scratch / "stale", port, "bottom")
        kuma.set_outages({"Recipes": 5_405})
        running = start_app(binary, None, session, env_overrides=env)
        try:
            wait_for_timer(session, frames / "stale-live.png", "recipes", "130")
            kuma.fails = True
            time.sleep(60)  # Three missed polls make the feed stale.
            found = wait_for_card(session, frames / "stale.png", "recipes", "stale")
            if len(row_frames(session, frames / "stale-row.png", found["recipes"], 8)) != 1:
                raise DashboardCheckFailed("The timer of a stale feed changes")
        finally:
            stop_process(running)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True, help="New directory for the screenshots.")
    cases = ("bottom", "split", "many", "timer", "stale")
    parser.add_argument("--case", choices=cases, help="Run one case. Cases can run at the same time.")
    args = parser.parse_args()
    binary = args.app.resolve(strict=True)
    args.out.mkdir(parents=True)
    with TemporaryDirectory(prefix="services-") as directory:
        scratch = Path(directory)
        helper = scratch / "qa-input"
        build_qa_input(helper)
        session = start_nested_session(f"services-{os.getpid()}", WIDTH, HEIGHT)
        try:
            for case in [args.case] if args.case else cases:
                if case == "many":
                    for placement in ("bottom", "split"):
                        check_many_long_names(binary, session, scratch, args.out, placement)
                    print("PASS: Show the longest outages with long names and count the others.", flush=True)
                elif case == "timer":
                    check_timer(binary, session, scratch, args.out)
                    print("PASS: Blink only the colon and advance the offline time.", flush=True)
                elif case == "stale":
                    check_stale_timer(binary, session, scratch, args.out)
                    print("PASS: Stop the timer of a stale feed.", flush=True)
                else:
                    check_outage_and_recovery(binary, session, helper, scratch, args.out, case)
                    print(f"PASS: List a failing service, open all services and recover in {case}.", flush=True)
        finally:
            session.stop()


if __name__ == "__main__":
    main()
