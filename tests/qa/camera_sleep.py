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


def show_camera_image(frame: Path, name: str) -> None:
    # Replace the file in one step, so the app never reads half an image.
    shutil.copy(FIXTURES / name, frame.with_suffix(".new.jpg"))
    frame.with_suffix(".new.jpg").replace(frame)


def check_camera_sleep(binary: Path, session: NestedSession, home: Path, keep_awake: bool) -> None:
    log, frame, tools = home / "events.log", home / "camera.jpg", home / "bin"
    tools.mkdir(parents=True)
    (tools / "kscreen-doctor").write_text(FAKE_KSCREEN)
    (tools / "kscreen-doctor").chmod(0o755)
    (home / "config.toml").write_text('[[host]]\nname = "Camera QA"\nsource = "local"\n')
    (home / "status-display-state.toml").write_text(
        f"keep_awake = {str(keep_awake).lower()}\n"
        f"[presence]\nenabled = true\nabsence_timeout_seconds = {TIMEOUT_SECONDS}\n"
    )
    show_camera_image(frame, "person-silhouette.jpg")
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
        })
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
        if app.poll() is not None:
            raise CameraSleepFailed("the app stopped")
    finally:
        if app is not None:
            stop_process(app)
        stop_process(portal)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", required=True, type=Path, help="Debug build of the app.")
    parser.add_argument("--stay-awake", choices=("on", "off"), help="Check only one choice.")
    args = parser.parse_args()
    binary = args.app.resolve(strict=True)
    for choice in [args.stay_awake] if args.stay_awake else ["off", "on"]:
        with TemporaryDirectory(prefix="status-display-camera-") as directory:
            session = start_nested_session(f"camera-qa-{choice}-{os.getpid()}", 1280, 720)
            try:
                check_camera_sleep(binary, session, Path(directory) / "home", choice == "on")
            finally:
                session.stop()
        print(f"PASS: Sleep without a person and wake for a person, with Stay awake {choice}.")


if __name__ == "__main__":
    main()
