"""Check that edits of the configuration file show without a reload."""

from __future__ import annotations

import argparse
import ctypes
import json
import os
import shutil
import subprocess
import sys
import time
from collections import Counter
from contextlib import contextmanager
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import Thread

from agents import usage_proxy
from driver import (
    PICKER_REGION, DashboardCheckFailed, click_qa_word, read_qa_frame, wait_for_qa_frame,
)
from overflow import GLANCES, enter_window, wait_for_open_window
from services import kuma_server
from session import LocalServer, QaSession, start_app, start_qa_session, stop_process

WIDTH = 1920
HEIGHT = 1080
TOOLBAR_REGION = (WIDTH // 3, 20, WIDTH - WIDTH // 3, 105)
# AM or PM after an hour with one digit, and with two.
CLOCK_REGIONS = ((320, 120, 160, 45), (380, 100, 160, 60))
TABS_REGION = (345, 20, 700, 60)
SLIDESHOWS_REGION = (350, 110, 216, 220)
# Parts of Settings > Wallpapers: a notice, the search field and the name of the first image.
NOTICE_REGION = (345, 106, 1230, 40)
SEARCH_REGION = (345, 110, 1230, 70)
CARD_REGION = (350, 310, 600, 90)
CLOSE_REGION = (1200, 20, 380, 80)
HEADER_REGION = (1050, 20, 530, 80)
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

    with LocalServer(("127.0.0.1", 0), Handler) as server:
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
    binary: Path, session: QaSession, home: Path, frames: Path,
) -> None:
    config = home / "server-status-display" / "config.toml"
    config.parent.mkdir(parents=True)
    with glances_hosts() as (port, polls):
        write_hosts(config, port, ("Alpha", "alpha"), ("Bravo", "bravo"))
        running = start_app(binary, None, session, env_overrides={"XDG_CONFIG_HOME": str(home), "TZ": "UTC"})
        try:
            tops = wait_for_open_window(session, frames / "start.png", "alpha", "bravo", "95%")
            enter_window(session, tops["alpha"])
            session.send_input("click", "300", str(tops["alpha"]))
            wait_for_qa_frame(session, frames / "expanded.png", "alpha", "done", "btop")
            time.sleep(8)  # Four more bars in the graph.
            read_qa_frame(session, frames / "graph-before.png")
            before = graph_bars(frames / "graph-before.png")
            if before < 4:
                raise DashboardCheckFailed(f"The graph has only {before} bars before the edit")

            # Add a card first, change the source of Bravo, and move and rename Alpha.
            write_hosts(config, port, ("Juliet", "juliet"), ("Bravo", "silent-bravo"), ("Renamed", "alpha"))
            seconds = wait_until(lambda: polls["juliet"], "The app did not read the new host")
            if seconds >= 2:
                raise DashboardCheckFailed(f"The edit took {seconds:.1f} s to apply")
            print(f"An edit applies after {seconds:.1f} s.", flush=True)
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

            click_qa_word(session, words, "btop")
            wait_for_qa_frame(session, frames / "btop.png", "renamed", "close", region=BTOP_TITLE_REGION)
            write_hosts(config, port, ("Final", "alpha"), ("Bravo", "bravo"))
            wait_for_qa_frame(session, frames / "btop-kept.png", "final", "close", region=BTOP_TITLE_REGION)
            write_hosts(config, port, ("Bravo", "bravo"))
            wait_for_qa_frame(session, frames / "host-removed.png", "bravo", "95%", absent="close")
        finally:
            stop_process(running)


class Settings:
    """The configuration file of a running app, one table at a time."""

    def __init__(self, home: Path, **tables: str) -> None:
        self.path = home / "server-status-display" / "config.toml"
        self.path.parent.mkdir(parents=True)
        self.tables = {"root": "", "host": '[[host]]\nname = "Office"\nsource = "local"\n', **tables}
        self.save()

    def text(self) -> str:
        return "".join(self.tables.values())

    def save(self, **tables: str) -> None:
        self.tables.update(tables)
        self.path.write_text(self.text(), encoding="utf-8")


def image_file(path: Path, color: str) -> Path:
    subprocess.run(["magick", "-size", "64x36", f"xc:{color}", str(path)], check=True)
    return path


def image_table(name: str, path: Path) -> str:
    return f'[[wallpapers.images]]\nid = "{name}"\npath = "{path.as_posix()}"\nplacement = "bottom"\nappearance = "opaque"\n'


def is_green(red: int, green: int, blue: int) -> bool:
    return green > max(red, blue) + 20


def wait_until(ready, failure: str, timeout: float = 5) -> float:
    began = time.monotonic()
    while not ready():
        if time.monotonic() - began > timeout:
            raise DashboardCheckFailed(failure)
        time.sleep(0.02)
    return time.monotonic() - began


def toolbar_words(session: QaSession, frame: Path) -> dict[str, dict[str, str]]:
    """Words of the toolbar. The pointer must be on it."""
    return {word["text"].lower(): word for word in read_qa_frame(session, frame, TOOLBAR_REGION)}


def check_every_table(
    binary: Path, session: QaSession, home: Path, frames: Path,
) -> None:
    """Change one key in each table and wait for its effect. Nothing restarts the app."""
    def see(name: str, *expected: str, **conditions):
        return wait_for_qa_frame(session, frames / f"table-{name}.png", *expected, **conditions)

    def see_pixel(name: str, y: int, expected) -> None:
        """Wait for a color at the right of the center."""
        frame = frames / f"table-{name}.png"

        def matches() -> bool:
            read_qa_frame(session, frame)
            crop = f"1x1+{WIDTH * 2 // 3 - 20}+{y}"
            return expected(*subprocess.check_output(["magick", str(frame), "-crop", crop, "-depth", "8", "rgb:-"]))

        wait_until(matches, f"The app does not show the change in {frame.name}", 15)

    settings = Settings(home)
    status = home / "tailscale.json"
    status.write_text(json.dumps({
        "Self": {"HostName": "office", "Online": True, "OS": "linux"},
        "Peer": {"1": {"HostName": "beacon", "Online": True, "OS": "linux"}},
    }), encoding="utf-8")
    if sys.platform == "win32":
        tailscale = home / "tailscale.cmd"
        tailscale.write_text(f'@type "{status}"\n', encoding="utf-8")
    else:
        tailscale = home / "tailscale"
        tailscale.write_text(f'#!/bin/sh\ncat "{status}"\n', encoding="utf-8")
        tailscale.chmod(0o755)
    green = image_file(home / "green.png", "#108040")
    now = datetime.now(timezone.utc)
    with kuma_server() as (port, kuma), usage_proxy(now, deny_repeated_week=False) as (usage_port, *_):
        kuma.set_outages({"Bookshelf": None})
        running = start_app(binary, None, session, env_overrides={
            "XDG_CONFIG_HOME": str(home), "TZ": "UTC", "SSD_QA_USAGE_TOKEN": "fixture-token",
            "STATUS_DISPLAY_CAMERA_FIXTURE": "",
        })
        try:
            see("start", "office", "t3 code")
            settings.save(host=settings.tables["host"].replace("Office", "Studio"))
            see("host", "studio", absent="office")
            settings.save(scrutiny=f'[scrutiny]\nurl = "http://127.0.0.1:{port}"\n')
            see("scrutiny", "disks", "sda")
            settings.save(uptime_kuma=f'[uptime_kuma]\nurl = "http://127.0.0.1:{port}"\nstatus_page = "fixture"\n')
            see("uptime-kuma", "services")
            settings.save(tailscale=f'[tailscale]\ncommand = "{tailscale.as_posix()}"\nshow_devices = true\n')
            see("tailscale", "tailnet", "beacon")
            proxy = f'[ai_usage.proxy]\nurl = "http://127.0.0.1:{usage_port}/v1/usage"\ntoken_env = "SSD_QA_USAGE_TOKEN"\n'
            settings.save(ai_usage=proxy)
            see("ai-usage", "usage", "7 days")
            settings.save(ai_usage='[ai_usage]\nrange = "30d"\n' + proxy)
            see("ai-usage-range", "usage", "30 days")
            settings.save(ai_usage="[ai_usage]\nenabled = false\n")
            see("ai-usage-off", "services", absent="usage")
            settings.save(t3_code="[t3_code]\nenabled = false\n")
            see("t3-code", "settings", absent="t3 code")
            settings.save(root='clock_format = "12h"\n')
            frame = frames / "table-clock.png"
            wait_until(
                # A digit beside the crop can add a mark to the word.
                lambda: any(
                    "".join(filter(str.isalpha, word["text"].lower())) in ("am", "pm")
                    for region in CLOCK_REGIONS
                    for word in read_qa_frame(session, frame, region)
                ),
                "The clock does not show 12 hours", 15,
            )

            session.send_input("move", str(WIDTH - 85), "57")
            see("toolbar", "stay awake", "settings", absent="quit", region=TOOLBAR_REGION)
            words = toolbar_words(session, frames / "table-toolbar.png")
            wide = int(words["settings"]["left"]) - int(words["stay"]["left"])
            settings.save(updates="[updates]\ncheck = false\n")
            frame = frames / "table-updates.png"

            def version_hidden() -> bool:
                words = toolbar_words(session, frame)
                return {"settings", "stay"} <= set(words) and (
                    int(words["settings"]["left"]) - int(words["stay"]["left"]) < wide * 0.7
                )

            wait_until(version_hidden, "The version button did not go away", 15)
            settings.save(power="[power]\nkeep_awake = true\n")
            see("power", "settings", absent="stay awake", region=TOOLBAR_REGION)

            words = see("settings", "settings")
            click_qa_word(session, words, "Settings")
            words = see("picker", "advanced", region=TABS_REGION)
            click_qa_word(session, words, "Advanced")
            see("advanced", "use camera detection", absent="sleep after", region=PICKER_REGION)
            camera = "[camera_sleep]\nenabled = true\n"
            settings.save(camera_sleep=camera)
            see("camera-sleep", "sleep after", "minutes", region=PICKER_REGION)
            settings.save(camera_sleep=camera + "absence_timeout_seconds = 420\n")
            see("camera-sleep-time", "sleep after", exact="7", region=PICKER_REGION)
            settings.save(camera_sleep="")
            see("camera-sleep-off", "use camera detection", absent="sleep after", region=PICKER_REGION)
            click_qa_word(session, see("before-close", "close", region=CLOSE_REGION), "Close")
            see("closed", "studio", absent="camera")

            presets = home / "presets"
            presets.mkdir()
            settings.save(wallpapers=f'[wallpapers]\npresets = "{presets.as_posix()}"\nshow = "yolanda-kokomi"\n')
            see_pixel("no-preset", HEIGHT // 2, lambda *color: not is_green(*color))
            # A new image shows without an edit of the file.
            shutil.copy(green, presets / "yolanda-kokomi.png")
            see_pixel("new-preset", HEIGHT // 2, is_green)
            (presets / "yolanda-kokomi.png").unlink()
            see_pixel("removed-preset", HEIGHT // 2, lambda *color: not is_green(*color))
            settings.save(wallpapers='[wallpapers]\nshow = "green"\n' + image_table("green", green))
            see_pixel("wallpapers", HEIGHT // 2, is_green)
            # The desktop shows above a window, and the wallpaper there only in fullscreen.
            settings.save(window="[window]\nfullscreen = false\n")
            see_pixel("window", HEIGHT // 20, lambda *color: not is_green(*color))
            settings.save(window="[window]\nfullscreen = true\n")
            see_pixel("window-fullscreen", HEIGHT // 20, is_green)
            # Scrutiny has a poll every five minutes. No edit may poll it again.
            if kuma.requests["/api/summary"] != 1:
                raise DashboardCheckFailed(f"An edit polled the unchanged cards: {kuma.requests}")
        finally:
            stop_process(running)


class FileReads:
    """Counts each time that a program opens a file, but not a look at its facts. Only Linux can do that."""

    IN_OPEN = 0x20

    def __init__(self, path: Path) -> None:
        self.libc = ctypes.CDLL(None, use_errno=True)
        self.queue = self.libc.inotify_init1(os.O_NONBLOCK)
        if self.queue < 0 or self.libc.inotify_add_watch(self.queue, os.fsencode(path), self.IN_OPEN) < 0:
            raise OSError(ctypes.get_errno(), "cannot watch the file")

    def count(self) -> int:
        """Reads since the last call."""
        try:
            events = os.read(self.queue, 65536)
        except BlockingIOError:
            return 0
        return len(events) // 16


def check_ways_to_save(
    binary: Path, session: QaSession, home: Path, frames: Path,
) -> None:
    def see(name: str, *expected: str, **conditions):
        return wait_for_qa_frame(session, frames / f"save-{name}.png", *expected, **conditions)

    settings = Settings(home)
    path = settings.path
    log = home / "app.log"
    office = settings.text()

    def problems() -> int:
        return log.read_text(encoding="utf-8").count("cannot use the configuration file")

    running = start_app(
        binary, None, session, env_overrides={"XDG_CONFIG_HOME": str(home), "TZ": "UTC"}, log=log,
    )
    try:
        see("start", "office")
        # Truncate the file and write it in two parts, with a pause that a look can see.
        with path.open("w") as file:
            time.sleep(0.6)
            file.write(office[:12])
            file.flush()
            time.sleep(0.6)
            file.write(office[12:].replace("Office", "Truncated"))
        see("truncate", "truncated")
        new = path.with_suffix(".new")
        new.write_text(office.replace("Office", "Renamed"))
        new.replace(path)
        see("rename", "renamed")
        for name in ("One", "Two", "Three", "Four", "Lasting"):
            path.write_text(office.replace("Office", name))
            time.sleep(0.1)
        see("row", "lasting")
        # An editor can move the old file away first.
        path.rename(path.with_suffix(".old"))
        time.sleep(0.5)
        path.write_text(office.replace("Office", "Returned"))
        see("moved", "returned")
        if problems():
            raise DashboardCheckFailed(f"A save caused a problem: {log.read_text()}")

        path.write_text(office.replace("Office", "Broken") + "[window]\nfullscreen = 'hunter2'\n")
        words = see("mistake", "returned", "mistake in the configuration file", "line 5", "window.fullscreen")
        if any("hunter2" in word["text"] for word in words):
            raise DashboardCheckFailed("The notice shows the value")
        time.sleep(4)
        if problems() != 1 or "hunter2" in log.read_text():
            raise DashboardCheckFailed(f"The log must have the mistake once: {log.read_text()}")
        path.write_text(office.replace("Office", "Repaired"))
        see("repaired", "repaired", absent="mistake")

        path.unlink()
        see("deleted", "repaired", "the configuration file is missing")
        path.write_text(office.replace("Office", "Restored"))
        see("restored", "restored", absent="missing")

        target = home / "linked.toml"
        target.write_text(office.replace("Office", "Linked"))
        path.unlink()
        path.symlink_to(target)
        see("link", "linked")
        target.write_text(office.replace("Office", "Target"))
        see("link-target", "target")

        if sys.platform != "linux":
            return
        time.sleep(3)
        reads = FileReads(target)
        time.sleep(8)
        if idle := reads.count():
            raise DashboardCheckFailed(f"An idle app read the file {idle} times")
        with target.open("a") as file:
            file.write("# A comment\n")
        reads.count()  # This write. The app waits until the file is quiet.
        time.sleep(3)
        if not reads.count():
            raise DashboardCheckFailed("The check does not see the reads of the app")
    finally:
        stop_process(running)


def check_open_settings(
    binary: Path, session: QaSession, home: Path, frames: Path,
) -> None:
    def see(name: str, *expected: str, **conditions):
        return wait_for_qa_frame(session, frames / f"open-{name}.png", *expected, **conditions)

    settings = Settings(home)
    red = image_file(home / "red.png", "#803020")
    with kuma_server() as (port, kuma):
        kuma.set_outages({"Bookshelf": None})
        settings.save(scrutiny=f'[scrutiny]\nurl = "http://127.0.0.1:{port}"\n')
        running = start_app(binary, None, session, env_overrides={
            "XDG_CONFIG_HOME": str(home), "TZ": "UTC", "STATUS_DISPLAY_CAMERA_FIXTURE": "",
        })
        try:
            see("start", "office", "sda")
            session.send_input("move", str(WIDTH - 85), "57")
            click_qa_word(session, see("toolbar", "settings"), "Settings")
            click_qa_word(session, see("picker", "slideshows", region=TABS_REGION), "Slideshows")
            see("slideshows", "favorites", absent="evening", region=SLIDESHOWS_REGION)
            images = image_table("crimson", red)
            evening = '[[wallpapers.slideshows]]\nname = "Evening"\nitems = ["crimson"]\n'
            settings.save(wallpapers=images + evening)
            words = see("slideshow-added", "favorites", "evening", region=SLIDESHOWS_REGION)
            click_qa_word(session, words, "Evening")
            see("slideshow-items", "evening", "crimson", region=PICKER_REGION)
            words = see("tabs", "wallpapers", "slideshows", "advanced", region=TABS_REGION)
            click_qa_word(session, words, "Wallpapers")
            see("wallpapers", "crimson")
            session.send_input("find")
            time.sleep(0.35)
            session.send_input("type", "crim")
            see("search", "crimson", region=CARD_REGION)
            settings.save(root='clock_format = "12h"\n')
            time.sleep(2)
            see("search-kept", "crim", "clear", exact="1 wallpaper", region=SEARCH_REGION)
            settings.save(wallpapers=images.replace('id = "crimson"', 'id = "crimson"\nname = "Crimson hall"') + evening)
            see("name", "crimson hall", region=CARD_REGION)
            settings.save(power="[power]\nkeep_awake = 5\n")
            see("mistake", "mistake in the configuration file", "power.keep_awake", region=NOTICE_REGION)
            settings.save(power="")
            see("repaired", "crim", "clear", exact="1 wallpaper", region=SEARCH_REGION)

            click_qa_word(session, see("tabs-again", "advanced", region=TABS_REGION), "Advanced")
            see("advanced", "use camera detection", absent="refresh", region=PICKER_REGION)
            settings.save(host=settings.tables["host"].replace("Office", "Studio"))
            click_qa_word(session, see("header", "reload", "quit", region=HEADER_REGION), "Reload")
            see("reloaded", "studio", "settings", absent="camera")
        finally:
            stop_process(running)


CASES = {
    "cards": (check_config_edits, "Keep the open card, its graph and btop when other hosts change."),
    "tables": (check_every_table, "Show an edit of every table without a restart or a new poll."),
    "saves": (check_ways_to_save, "Follow all ways to save, and show a mistake or a missing file once."),
    "settings": (check_open_settings, "Keep Settings open during edits, and reload from it."),
}


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True, help="New directory for the screenshots.")
    parser.add_argument("--case", choices=CASES, help="Run one case. Cases can run at the same time.")
    args = parser.parse_args()
    binary = args.app.resolve(strict=True)
    args.out.mkdir(parents=True)
    with TemporaryDirectory(prefix="config-edits-") as directory:
        scratch = Path(directory)
        for case in [args.case] if args.case else CASES:
            check, result = CASES[case]
            session = start_qa_session(f"config-edits-{case}-{os.getpid()}", WIDTH, HEIGHT)
            try:
                check(binary, session, scratch / case, args.out)
                print(f"PASS: {result}", flush=True)
            finally:
                session.stop()


if __name__ == "__main__":
    main()
