"""Check camera sleep from camera frames to the display commands.

The app reads image files as camera frames and runs its real person detector.
Fake desktop services record the idle requests and display commands. The fake
portal needs PyGObject in the system Python.
"""

from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import time
from collections.abc import Iterator
from contextlib import contextmanager
from pathlib import Path
from tempfile import TemporaryDirectory

from session import NestedSession, start_app, start_nested_session, stop_process

FIXTURES = Path(__file__).parents[2] / "src/platform/presence/fixtures"
TIMEOUT_SECONDS = 10
# Inhibit flags of the desktop portal: suspend is 4 and idle is 8.
DISPLAY_AND_SYSTEM, SYSTEM_ONLY = 12, 4

FAKE_PORTAL = '''
import sys
from gi.repository import Gio, GLib

NODE = Gio.DBusNodeInfo.new_for_xml("""<node><interface name="org.freedesktop.portal.Inhibit">
<method name="Inhibit"><arg type="s" direction="in"/><arg type="u" direction="in"/>
<arg type="a{sv}" direction="in"/><arg type="o" direction="out"/></method>
<property name="version" type="u" access="read"/></interface></node>""")

def call(bus, sender, path, interface, method, values, invocation):
    _, flags, options = values.unpack()
    handle = f"/org/freedesktop/portal/desktop/request/{sender[1:].replace('.', '_')}/{options['handle_token']}"
    print("hold", flags, file=log, flush=True)
    invocation.return_value(GLib.Variant("(o)", (handle,)))
    bus.emit_signal(sender, handle, "org.freedesktop.portal.Request", "Response",
                    GLib.Variant("(ua{sv})", (0, {})))

log = open(sys.argv[1], "a")
Gio.bus_own_name(
    Gio.BusType.SESSION, "org.freedesktop.portal.Desktop", Gio.BusNameOwnerFlags.REPLACE,
    lambda bus, _: bus.register_object(
        "/org/freedesktop/portal/desktop", NODE.interfaces[0], call,
        lambda *_: GLib.Variant("u", 3), None),
    lambda *_: print("ready", file=log, flush=True), lambda *_: sys.exit("no portal name"),
)
GLib.MainLoop().run()
'''

FAKE_KSCREEN = '''#!/bin/sh
case "$1" in
--json) echo '{"outputs":[{"connected":true,"enabled":true}]}' ;;
--dpms) echo "display $2" >>"$QA_CAMERA_LOG" ;;
esac
'''


class CameraSleepFailed(Exception):
    pass


def events(log: Path) -> list[str]:
    return log.read_text().splitlines() if log.exists() else []


def wait_for_events(log: Path, start: int, expected: set[str], timeout: float, step: str) -> float:
    began = time.monotonic()
    while not expected <= set(events(log)[start:]):
        if time.monotonic() - began > timeout:
            raise CameraSleepFailed(f"{step}: expected {expected}, got {events(log)[start:]}")
        time.sleep(0.1)
    return time.monotonic() - began


def clock_zone(hour: int, minute: int, second: int) -> str:
    """Time zone that makes the local time the given time now. Names need three letters."""
    now = int(time.time()) % 86400
    west = (now - (hour * 3600 + minute * 60 + second)) % 86400
    return f"QAT+{west // 3600}:{west // 60 % 60:02}:{west % 60:02}"


def show_camera_image(frame: Path, name: str) -> None:
    # Replace the file in one step, so the app never reads half an image.
    shutil.copy(FIXTURES / name, frame.with_suffix(".new.jpg"))
    frame.with_suffix(".new.jpg").replace(frame)


@contextmanager
def running_camera_app(
    binary: Path, session: NestedSession, home: Path, image: str, settings: str, env: dict[str, str],
) -> Iterator[tuple[Path, Path, subprocess.Popen]]:
    log, frame, tools = home / "events.log", home / "camera.jpg", home / "bin"
    tools.mkdir(parents=True)
    (tools / "kscreen-doctor").write_text(FAKE_KSCREEN)
    (tools / "kscreen-doctor").chmod(0o755)
    (home / "config.toml").write_text('[[host]]\nname = "Camera QA"\nsource = "local"\n' + settings)
    show_camera_image(frame, image)
    portal = subprocess.Popen(["/usr/bin/python3", "-c", FAKE_PORTAL, str(log)], env=session.session_env())
    app = None
    try:
        wait_for_events(log, 0, {"ready"}, 10, "fake portal")
        app = start_app(binary, home / "config.toml", session, env_overrides={
            "PATH": f"{tools}:{os.environ['PATH']}",
            "XDG_CURRENT_DESKTOP": "KDE",
            "QA_CAMERA_LOG": str(log),
            "STATUS_DISPLAY_CAMERA_FIXTURE": "QA camera",
            "STATUS_DISPLAY_CAMERA_FRAME": str(frame),
            **env,
        })
        yield log, frame, app
        if app.poll() is not None:
            raise CameraSleepFailed("the app stopped")
    finally:
        if app is not None:
            stop_process(app)
        stop_process(portal)


def check_camera_sleep(binary: Path, session: NestedSession, home: Path, keep_awake: bool) -> None:
    settings = (
        f"[power]\nkeep_awake = {str(keep_awake).lower()}\n"
        f"[camera_sleep]\nenabled = true\nabsence_timeout_seconds = {TIMEOUT_SECONDS}\n"
    )
    with running_camera_app(binary, session, home, "person-silhouette.jpg", settings, {}) as (log, frame, _):
        wait_for_events(log, 0, {f"hold {DISPLAY_AND_SYSTEM}"}, 15, "person at start")
        # A person in view keeps the display on for longer than the sleep time.
        time.sleep(TIMEOUT_SECONDS + 4)
        if "display off" in events(log):
            raise CameraSleepFailed("the display slept with a person in view")
        for visit in (1, 2):
            start = len(events(log))
            show_camera_image(frame, "empty-room.jpg")
            slept = wait_for_events(
                log, start, {f"hold {SYSTEM_ONLY}", "display off"}, TIMEOUT_SECONDS + 6, f"absence {visit}",
            )
            if slept < TIMEOUT_SECONDS - 2:
                raise CameraSleepFailed(f"the display slept after only {slept:.1f} s")
            start = len(events(log))
            show_camera_image(frame, "person-silhouette.jpg")
            wait_for_events(
                log, start, {"display on", f"hold {DISPLAY_AND_SYSTEM}"}, 6, f"return {visit}",
            )


def check_stay_signed_in(binary: Path, session: NestedSession, home: Path) -> None:
    """The desktop never becomes idle, so it does not lock while the display is off."""
    settings = f"[camera_sleep]\nenabled = true\nabsence_timeout_seconds = {TIMEOUT_SECONDS}\nstay_signed_in = true\n"
    with running_camera_app(binary, session, home, "empty-room.jpg", settings, {}) as (log, frame, _):
        wait_for_events(log, 0, {f"hold {DISPLAY_AND_SYSTEM}", "display off"}, 15 + TIMEOUT_SECONDS, "absence")
        time.sleep(3)
        if f"hold {SYSTEM_ONLY}" in events(log) or "display on" in events(log):
            raise CameraSleepFailed(f"the desktop can lock, or the display woke: {events(log)}")
        start = len(events(log))
        show_camera_image(frame, "person-silhouette.jpg")
        wait_for_events(log, start, {"display on"}, 6, "return")


def check_active_hours(binary: Path, session: NestedSession, home: Path) -> None:
    """No one is in view. The camera decides only from 12:01 to 12:02."""
    settings = (
        f"[camera_sleep]\nenabled = true\nabsence_timeout_seconds = {TIMEOUT_SECONDS}\n"
        'active_hours = { start = "12:02", end = "12:01" }\n'
    )
    zone = {"TZ": clock_zone(12, 0, 45)}
    began = time.monotonic()
    with running_camera_app(binary, session, home, "empty-room.jpg", settings, zone) as (log, _, _):
        # The display can be off when active hours start, so they always wake it.
        wait_for_events(log, 0, {f"hold {DISPLAY_AND_SYSTEM}", "display on"}, 10, "active hours at start")
        # The camera must open only at 12:01, so the full sleep time follows it.
        wait_for_events(log, 0, {f"hold {SYSTEM_ONLY}", "display off"}, 15 + TIMEOUT_SECONDS + 15, "after active hours")
        slept = time.monotonic() - began
        if slept < 15 + TIMEOUT_SECONDS - 1:
            raise CameraSleepFailed(f"the display slept {slept:.1f} s after the start, in active hours")
        start = len(events(log))
        wait_for_events(
            log, start, {"display on", f"hold {DISPLAY_AND_SYSTEM}"}, 60, "active hours start again",
        )
        woke = time.monotonic() - began
        if woke < 74:
            raise CameraSleepFailed(f"the display woke {woke:.1f} s after the start, before active hours")
        start = len(events(log))
        time.sleep(TIMEOUT_SECONDS + 4)
        if events(log)[start:]:
            raise CameraSleepFailed(f"the display changed in active hours: {events(log)[start:]}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", required=True, type=Path, help="Debug build of the app.")
    checks = ("off", "on", "stay-signed-in", "active-hours")
    parser.add_argument("--only", choices=checks, help="Run one check. Off and on are the Stay awake choices.")
    args = parser.parse_args()
    binary = args.app.resolve(strict=True)
    for choice in [args.only] if args.only else checks:
        with TemporaryDirectory(prefix="status-display-camera-") as directory:
            session = start_nested_session(f"camera-qa-{choice}-{os.getpid()}", 1280, 720)
            try:
                if choice == "active-hours":
                    check_active_hours(binary, session, Path(directory) / "home")
                elif choice == "stay-signed-in":
                    check_stay_signed_in(binary, session, Path(directory) / "home")
                else:
                    check_camera_sleep(binary, session, Path(directory) / "home", choice == "on")
            finally:
                session.stop()
        if choice == "active-hours":
            print("PASS: Keep the display on in active hours, and let the camera decide after them.")
        elif choice == "stay-signed-in":
            print("PASS: Keep the desktop from its idle lock while the display is off.")
        else:
            print(f"PASS: Sleep without a person and wake for a person, with Stay awake {choice}.")


if __name__ == "__main__":
    main()
