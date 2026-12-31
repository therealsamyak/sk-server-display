"""Check the System update button and its dialog with a stand-in that never restarts the computer."""

from __future__ import annotations

import argparse
import os
import sys
import time
from contextlib import contextmanager
from pathlib import Path
from tempfile import TemporaryDirectory

from driver import (
    DashboardCheckFailed, qa_word_left, read_qa_frame, wait_for_qa_frame,
)
from session import QaSession, ScreenUnavailable, start_app, start_qa_session, stop_process

WIDTH = 1920
HEIGHT = 1080
# T3 Code and Settings at the top right, with System update below Settings.
CONTROLS = (WIDTH - 450, 20, 450, 160)
TITLES = tuple(f"sample-kernel-{number} 7.0.1 → 7.0.2" for number in range(1, 6))
# The app checks 5 seconds after its start.
FIRST_CHECK = 7


class SystemUpdateRun:
    """A dashboard with a stand-in for the updates of the system."""

    def __init__(self, session: QaSession, frames: Path, name: str, updates: Path) -> None:
        self.session, self.frames, self.name, self.updates = session, frames, name, updates

    def wait(self, step: str, *expected: str, **options) -> list[dict[str, str]]:
        return wait_for_qa_frame(self.session, self.frames / f"{self.name}-{step}.png", *expected, **options)

    def wait_dialog(self, step: str, *expected: str, size: tuple[int, int] = (WIDTH, HEIGHT)) -> list[dict[str, str]]:
        """Read only the dialog in the center, enlarged for the text recognition."""
        width, height = size
        return self.wait(step, *expected, region=(width // 2 - 260, height // 2 - 200, 520, 400))

    def key(self, name: str) -> None:
        self.session.send_input("key", name)
        time.sleep(0.3)

    def click(self, words: list[dict[str, str]], text: str) -> None:
        """Click the last such word, because the buttons are below the text."""
        word = next(word for word in reversed(words) if word["text"].strip(".").casefold() == text.casefold())
        self.click_at(int(word["left"]) + int(word["width"]) // 2, int(word["top"]) + int(word["height"]) // 2)

    def click_at(self, x: int, y: int) -> None:
        # KWin drops a click that arrives together with the pointer in a new window.
        self.session.send_input("move", str(x), str(y))
        time.sleep(0.3)
        self.session.send_input("click", str(x), str(y))
        time.sleep(0.3)

    def open_dialog(self, *expected: str) -> list[dict[str, str]]:
        self.click(self.wait("button", "system update", "settings", region=CONTROLS), "update")
        return self.wait_dialog("dialog", *expected)

    def expect_requests(self, *expected: str) -> None:
        file = self.updates / "requests"
        requests = tuple(file.read_text(encoding="utf-8").splitlines()) if file.exists() else ()
        if requests != expected:
            raise DashboardCheckFailed(f"Requests in {self.name}: {requests}, not {expected}")



def expect_normal_window(words: list[dict[str, str]]) -> None:
    """The dashboard left fullscreen, so it no longer covers other windows."""
    if qa_word_left(words, "office") < WIDTH // 10:
        raise DashboardCheckFailed("The dashboard still covers the display")


def check_nothing(run: SystemUpdateRun) -> None:
    time.sleep(FIRST_CHECK)
    run.wait("controls", "t3 code", "settings", absent="update", region=CONTROLS)


def check_restart(run: SystemUpdateRun) -> None:
    words = run.open_dialog("system update ready", "is installed and needs a restart", "later")
    run.click(words, "Later")
    run.wait("later", "office", absent="ready")
    # Later has the focus first, so Enter does not restart.
    run.open_dialog("system update ready")
    run.key("enter")
    run.wait("enter", "office", absent="ready")
    run.open_dialog("system update ready")
    run.key("escape")
    run.wait("escape", "office", absent="ready")
    run.expect_requests()
    run.open_dialog("system update ready")
    run.key("tab")
    run.wait_dialog("tab", "system update ready")
    run.key("enter")
    run.wait_dialog("requested", "restart requested", "ask about unsaved work")
    run.expect_requests("restart")
    run.key("enter")
    expect_normal_window(run.wait("usable", "office", absent="requested"))


def check_install(run: SystemUpdateRun) -> None:
    words = run.open_dialog("system update ready", "during the restart", "update and restart")
    (run.updates / "restart-error").write_text("1191\n", encoding="utf-8")
    run.click(words, "restart")
    words = run.wait_dialog("error", "could not restart", "another user is signed in")
    run.expect_requests("install and restart")
    run.click(words, "OK")
    run.wait("closed", "office", absent="could not")
    run.wait("button", "system update", region=CONTROLS)


def check_changed(run: SystemUpdateRun) -> None:
    run.open_dialog("system update ready")
    (run.updates / "state").unlink()
    run.key("tab")
    run.key("enter")
    run.wait_dialog("result", "no restart needed")
    run.expect_requests()
    run.key("enter")
    run.wait("controls", "t3 code", "settings", absent="update", region=CONTROLS)


def check_available(run: SystemUpdateRun) -> None:
    words = run.open_dialog("system update available", "sample-kernel-3", "and 2 more", "close")
    if any("kernel-4" in word["text"] for word in words):
        raise DashboardCheckFailed("The dialog shows more than 3 updates")
    run.click(words, "Open")
    expect_normal_window(run.wait("opened", "office", absent="available"))
    run.expect_requests("open system updates")


def check_no_screen(run: SystemUpdateRun) -> None:
    # Windows installs its updates without an action of the user.
    advice = "by itself" if sys.platform == "win32" else "package manager"
    words = run.open_dialog("system update available", "sample-kernel-1", advice, "close")
    if any(word["text"] == "Open" for word in words):
        raise DashboardCheckFailed("The dialog offers an update screen that the system does not have")
    run.key("tab")
    run.key("enter")
    run.wait("closed", "office", absent="available")
    run.expect_requests()


def check_failed(run: SystemUpdateRun) -> None:
    check_nothing(run)


def check_switch(run: SystemUpdateRun) -> None:
    run.wait("on", "system update", region=CONTROLS)
    config = run.updates / "config.toml"
    settings = config.read_text(encoding="utf-8")
    config.write_text(settings + "[updates]\nsystem = false\n", encoding="utf-8")
    run.wait("off", "t3 code", "settings", absent="update", region=CONTROLS)
    config.write_text(settings, encoding="utf-8")
    run.wait("on-again", "system update", region=CONTROLS)


CASES = {
    "nothing": (check_nothing, None, "Show no button when nothing waits."),
    "restart": (check_restart, "restart", "Restart only after a confirmation, and stay usable."),
    "install": (check_install, "install", "Show why the system refused the restart."),
    "changed": (check_changed, "restart", "Check again right before the restart."),
    "available": (check_available, "\n".join(("available", *TITLES)), "Name the updates and open the update screen."),
    "no-screen": (check_no_screen, f"available-no-screen\n{TITLES[0]}", "Offer no missing update screen."),
    "failed": (check_failed, "fail", "Show no button after a failed check."),
    "switch": (check_switch, "restart", "Turn the checks off and on in the open app."),
}
# Physical pixels and scale factor. The frames are for a look by a person.
SCREENS = {"small": (800, 480), "large": (3840, 2160)}


@contextmanager
def dashboard_run(binary: Path, session: QaSession, scratch: Path, frames: Path,
                  name: str, state: str | None):
    updates = scratch / name
    updates.mkdir()
    if state is not None:
        (updates / "state").write_text(state, encoding="utf-8")
    config = updates / "config.toml"
    config.write_text('[[host]]\nname = "Office"\nsource = "local"\n', encoding="utf-8")
    running = start_app(binary, config, session, env_overrides={
        "STATUS_DISPLAY_SYSTEM_UPDATE_FIXTURE": str(updates),
    })
    try:
        yield SystemUpdateRun(session, frames, name, updates)
    finally:
        stop_process(running)


def check_screen(binary: Path, scratch: Path, frames: Path, name: str) -> None:
    """The button is in the window, and the whole dialog fits."""
    session = start_qa_session(f"system-update-{name}-{os.getpid()}", *SCREENS[name])
    width, height = session.width, session.height
    try:
        with dashboard_run(binary, session, scratch, frames, name, CASES["available"][1]) as run:
            time.sleep(FIRST_CHECK)
            scale = min(max(width / 1600, 0.6), 2)
            x = round(width - (32 + 50) * scale)
            row = max(44, 26.25 * scale)
            y = round(32 * scale + 1.5 * row + 8 * scale)
            read_qa_frame(session, frames / f"{name}-button.png")
            run.click_at(x, y)
            words = run.wait_dialog(
                "dialog", "system update available", "and 2 more", "close", size=(width, height),
            )
            bottom = max(int(word["top"]) + int(word["height"]) for word in words if word["text"] == "Close")
            if bottom > height - 10:
                raise DashboardCheckFailed(f"The dialog does not fit at {width}x{height}")
    finally:
        session.stop()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", type=Path, required=True, help="Debug build of the app.")
    parser.add_argument("--out", type=Path, required=True, help="New directory for the screenshots.")
    names = (*CASES, *SCREENS)
    parser.add_argument("--case", choices=names, action="append", help="Run only these cases.")
    args = parser.parse_args()
    binary = args.app.resolve(strict=True)
    args.out.mkdir(parents=True)
    with TemporaryDirectory(prefix="system-update-") as directory:
        scratch = Path(directory)
        names = args.case or names
        for name in names:
            if name in SCREENS:
                try:
                    check_screen(binary, scratch, args.out, name)
                except ScreenUnavailable as error:
                    print(f"SKIP: {error}.", flush=True)
                    continue
                print(f"PASS: Fit the button and the dialog on a {name} screen.", flush=True)
        cases = [name for name in names if name in CASES]
        if not cases:
            return
        session = start_qa_session(f"system-update-{os.getpid()}", WIDTH, HEIGHT)
        try:
            for name in cases:
                check, state, text = CASES[name]
                with dashboard_run(binary, session, scratch, args.out, name, state) as run:
                    check(run)
                print(f"PASS: {text}", flush=True)
        finally:
            session.stop()


if __name__ == "__main__":
    main()
