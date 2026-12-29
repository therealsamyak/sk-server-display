# /// script
# requires-python = ">=3.12"
# ///
"""Drive the dashboard with fixture profiles in an isolated KWin session."""

from __future__ import annotations

import argparse
import json
import os
import platform
import subprocess
import time
import tomllib
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import Thread

from agents import check_agent_usage
from session import NestedSession, stop_process, start_app, start_nested_session
from driver import (
    GALLERY_REGION,
    PICKER_REGION,
    DashboardCheckFailed,
    build_qa_input,
    click_qa_word,
    click_settings_switch,
    send_qa_input,
    wait_for_qa_frame,
)

WIDTH = 1920
HEIGHT = 1080
RELOAD_ERROR = "could not reload configuration"


def write_qa_profile(config: Path, name: str) -> None:
    config.write_text(f'[[host]]\nname = "{name}"\nsource = "local"\n', encoding="utf-8")


def check_profile_refresh(
    binary: Path, session: NestedSession, helper: Path, home: Path, frames: Path,
) -> None:
    config = home / "server-status-display" / "config.toml"
    config.parent.mkdir(parents=True)
    running = start_app(binary, None, session, env_overrides={"XDG_CONFIG_HOME": str(home)})
    try:
        wait_for_qa_frame(session, frames / "startup.png", "this machine")
        write_qa_profile(config, "Configured display")
        send_qa_input(helper, session, "type", "r")
        wait_for_qa_frame(session, frames / "first-refresh.png", "configured display")
        config.write_text('[ai_usage.proxy]\nurl = "invalid"\n', encoding="utf-8")
        send_qa_input(helper, session, "type", "r")
        wait_for_qa_frame(
            session, frames / "invalid-proxy.png", "configured display", RELOAD_ERROR,
        )
        write_qa_profile(config, "Configured display")
        send_qa_input(helper, session, "type", "r")
        wait_for_qa_frame(
            session, frames / "valid-again.png", "configured display", absent=RELOAD_ERROR,
        )
        config.unlink()
        send_qa_input(helper, session, "type", "r")
        wait_for_qa_frame(
            session, frames / "missing-config.png", "configured display", RELOAD_ERROR,
        )
        write_qa_profile(config, "Updated display")
        send_qa_input(helper, session, "type", "r")
        wait_for_qa_frame(
            session, frames / "recovered-config.png", "updated display", absent=RELOAD_ERROR,
        )
    finally:
        stop_process(running)


def check_controls_with_expanded_card(
    binary: Path, session: NestedSession, helper: Path, home: Path, frames: Path,
) -> None:
    running = start_app(binary, None, session, env_overrides={"XDG_CONFIG_HOME": str(home)})
    try:
        # The card changes height when its first reading arrives.
        words = wait_for_qa_frame(session, frames / "card-startup.png", "updated display", "cpu")
        # KWin drops a click that arrives together with the pointer in a new window.
        send_qa_input(helper, session, "move", str(WIDTH // 2), str(HEIGHT // 2))
        click_qa_word(helper, session, words, "Updated")
        card = wait_for_qa_frame(session, frames / "card-expanded.png", "updated display", "done", "btop")
        send_qa_input(helper, session, "move", str(WIDTH - 1), "0")
        wait_for_qa_frame(
            session, frames / "card-expanded-controls.png", "stay awake", "refresh", "quit",
            absent="usage", region=(WIDTH // 3, 20, WIDTH - WIDTH // 3, 105),
        )
        click_qa_word(helper, session, card, "btop")
        wait_for_qa_frame(session, frames / "local-btop.png", "program", "close", "cpu", absent="no process data")
    finally:
        stop_process(running)


def toolbar_label_centers(words: list[dict[str, str]], stay_awake: str) -> list[int]:
    """Centers of Stay awake, Refresh, Quit and Settings. All buttons have the same
    width, so the centers are one step apart, with the version before Quit."""
    by_text = {"".join(filter(str.isalpha, word["text"].lower())): word for word in words}
    centers = []
    for label in (stay_awake, "refresh", "quit", "settings"):
        first, last = by_text[label.split()[0]], by_text[label.split()[-1]]
        centers.append((int(first["left"]) + int(last["left"]) + int(last["width"])) // 2)
    awake, refresh, quit_button, settings = centers
    steps = (refresh - awake, (quit_button - refresh) // 2, settings - quit_button)
    if max(steps) - min(steps) > 5:
        raise DashboardCheckFailed(f"The toolbar buttons are not evenly spaced: {steps}")
    return centers


def check_unavailable_idle_inhibition(
    binary: Path, session: NestedSession, helper: Path, home: Path, frames: Path,
) -> None:
    config = home / "server-status-display" / "config.toml"
    env = {
        "XDG_CONFIG_HOME": str(home),
        "DBUS_SESSION_BUS_ADDRESS": f"unix:path={home / 'missing-session-bus'}",
    }
    running = start_app(binary, None, session, env_overrides=env)
    try:
        wait_for_qa_frame(session, frames / "idle-startup.png", "updated display")
        send_qa_input(helper, session, "move", str(WIDTH - 85), "57")
        toolbar_labels = ("display", "stay awake", "refresh", "quit", "settings")
        words = wait_for_qa_frame(
            session, frames / "idle-control.png", *toolbar_labels,
            region=(WIDTH // 3, 20, WIDTH - WIDTH // 3, 105),
        )
        control_words = {"stay" if label == "stay awake" else label for label in toolbar_labels}
        tops = [int(word["top"]) for word in words if word["text"].lower() in control_words]
        if max(tops) - min(tops) > 4:
            raise DashboardCheckFailed("The display selector and toolbar controls span multiple rows")
        click_qa_word(helper, session, words, "stay")
        failed = wait_for_qa_frame(
            session, frames / "idle-request-failed.png", "retry awake", "refresh", "quit", "settings",
            absent="allow sleep", region=(WIDTH // 3, 20, WIDTH - WIDTH // 3, 105),
        )
        before = toolbar_label_centers(words, "stay awake")
        after = toolbar_label_centers(failed, "retry awake")
        if max(abs(old - new) for old, new in zip(before, after)) > 5:
            raise DashboardCheckFailed("The stay awake label change moved the toolbar")
        if read_qa_table(config, "power").get("keep_awake") is not True:
            raise DashboardCheckFailed("The stay awake choice was not saved")
    finally:
        stop_process(running)
    # The saved choice applies at the next start, and a retry keeps it on.
    running = start_app(binary, None, session, env_overrides=env)
    try:
        wait_for_qa_frame(session, frames / "idle-restart.png", "updated display")
        send_qa_input(helper, session, "move", str(WIDTH - 85), "57")
        words = wait_for_qa_frame(session, frames / "idle-restored.png", "retry awake")
        click_qa_word(helper, session, words, "Retry")
        time.sleep(1)
        wait_for_qa_frame(session, frames / "idle-retried.png", "retry awake")
        if read_qa_table(config, "power").get("keep_awake") is not True:
            raise DashboardCheckFailed("A retry turned off the saved stay awake choice")
    finally:
        stop_process(running)
        write_qa_profile(config, "Updated display")


def check_gallery_search(
    binary: Path, session: NestedSession, helper: Path, home: Path, frames: Path,
) -> None:
    # Even without artwork the preset catalog is searchable. Use a separate profile.
    folder = home / "server-status-display"
    folder.mkdir(parents=True)
    (folder / "config.toml").write_text(
        '[[host]]\nname = "Gallery display"\nsource = "local"\n[wallpapers]\npresets = "."\n',
        encoding="utf-8",
    )
    running = start_app(binary, None, session, env_overrides={"XDG_CONFIG_HOME": str(home)})
    try:
        wait_for_qa_frame(session, frames / "gallery-startup.png", "gallery display")
        send_qa_input(helper, session, "move", str(WIDTH - 85), "57")
        words = wait_for_qa_frame(session, frames / "gallery-toolbar.png", "settings")
        click_qa_word(helper, session, words, "Settings")
        wait_for_qa_frame(
            session, frames / "gallery.png", "search", "kokomi", "nilou", region=GALLERY_REGION,
        )
        send_qa_input(helper, session, "find")
        time.sleep(0.35)  # GPUI installs the text input handler on the next frame.
        send_qa_input(helper, session, "type", "kokomi")
        wait_for_qa_frame(
            session, frames / "gallery-match.png", "yolanda kokomi", "clear",
            exact="1 wallpaper", absent="nilou", region=GALLERY_REGION,
        )
        send_qa_input(helper, session, "type", "z")
        words = wait_for_qa_frame(
            session, frames / "gallery-empty.png", "no matches", "clear",
            absent="yolanda", region=GALLERY_REGION,
        )
        click_qa_word(helper, session, words, "Clear")
        wait_for_qa_frame(
            session, frames / "gallery-reset.png", "kokomi", "nilou", region=GALLERY_REGION,
        )
    finally:
        stop_process(running)


def check_window_mode(
    binary: Path, session: NestedSession, helper: Path, home: Path, frames: Path,
) -> None:
    config = home / "server-status-display" / "config.toml"
    running = start_app(binary, None, session, env_overrides={"XDG_CONFIG_HOME": str(home)})
    try:
        wait_for_qa_frame(session, frames / "mode-startup.png", "updated display")
        send_qa_input(helper, session, "move", str(WIDTH - 85), "57")
        words = wait_for_qa_frame(session, frames / "mode-toolbar.png", "settings", absent="windowed")
        click_qa_word(helper, session, words, "Settings")
        # Settings stays open while the app replaces its window.
        buttons = (WIDTH // 2, 40, WIDTH // 2, HEIGHT // 2)
        # Below the light title bar of the centered window.
        windowed_buttons = (WIDTH // 2, HEIGHT // 8, WIDTH // 2, HEIGHT // 2)
        words = wait_for_qa_frame(session, frames / "mode-fullscreen.png", "windowed", "close", region=buttons)
        click_qa_word(helper, session, words, "Windowed")
        words = wait_for_qa_frame(session, frames / "mode-windowed.png", "fullscreen", "close", region=windowed_buttons)
        wait_for_qa_setting(config, "window", "fullscreen", False, "The window choice was not saved")
        click_qa_word(helper, session, words, "Fullscreen")
        words = wait_for_qa_frame(session, frames / "mode-restored.png", "windowed", "close", region=buttons)
        wait_for_qa_setting(config, "window", "fullscreen", True, "The fullscreen choice was not saved")
        click_qa_word(helper, session, words, "Close")
        wait_for_qa_frame(session, frames / "mode-closed.png", "updated display", absent="solid background")
    finally:
        stop_process(running)


def check_fullscreen_stays_in_front(
    binary: Path, session: NestedSession, home: Path, frames: Path,
) -> None:
    other_config = home / "other-window.toml"
    other_config.write_text('[[host]]\nname = "Covering window"\nsource = "local"\n')
    other_env = {"XDG_CONFIG_HOME": str(home / "other")}
    windows = [start_app(binary, other_config, session, env_overrides=other_env, arguments=("--windowed",))]
    try:
        wait_for_qa_frame(session, frames / "front-other.png", "covering window")
        windows.append(start_app(binary, None, session, env_overrides={"XDG_CONFIG_HOME": str(home)}))
        wait_for_qa_frame(session, frames / "front-startup.png", "updated display", absent="covering window")
        # A window that opens later takes the focus, but stays behind.
        stop_process(windows.pop(0))
        windows.append(start_app(binary, other_config, session, env_overrides=other_env, arguments=("--windowed",)))
        time.sleep(4)
        wait_for_qa_frame(session, frames / "front-kept.png", "updated display", absent="covering window")
        if any(window.poll() is not None for window in windows):
            raise DashboardCheckFailed("a dashboard stopped")
        # The other window is there once the fullscreen dashboard closes.
        stop_process(windows.pop(0))
        wait_for_qa_frame(session, frames / "front-closed.png", "covering window")
    finally:
        for window in windows:
            stop_process(window)


def open_advanced_tab(
    binary: Path, session: NestedSession, helper: Path, home: Path, frames: Path,
    name: str, env: dict[str, str],
) -> tuple[subprocess.Popen, list[dict[str, str]]]:
    running = start_app(binary, None, session, env_overrides={"XDG_CONFIG_HOME": str(home), **env})
    # The caller owns the app only after setup succeeds.
    try:
        wait_for_qa_frame(session, frames / f"{name}-startup.png", "updated display")
        send_qa_input(helper, session, "move", str(WIDTH - 85), "57")
        words = wait_for_qa_frame(session, frames / f"{name}-toolbar.png", "settings")
        click_qa_word(helper, session, words, "Settings")
        words = wait_for_qa_frame(session, frames / f"{name}-picker.png", "advanced")
        click_qa_word(helper, session, words, "Advanced")
        words = wait_for_qa_frame(
            session, frames / f"{name}-off.png",
            "use camera detection", "detected nearby", absent="sleep after", region=PICKER_REGION,
        )
        # Linux cannot hide its taskbar entry, so the page offers no switch for it.
        text = " ".join(word["text"].lower() for word in words)
        if "dock" in text or "taskbar" in text:
            raise DashboardCheckFailed("The Advanced page offers to hide the app icon on Linux")
    except BaseException:
        stop_process(running)
        raise
    return running, words


def read_qa_table(config: Path, table: str) -> dict[str, object]:
    with config.open("rb") as file:
        return tomllib.load(file).get(table, {})


def wait_for_qa_setting(config: Path, table: str, key: str, expected: object, failure: str) -> None:
    deadline = time.monotonic() + 5
    while read_qa_table(config, table).get(key) != expected:
        if time.monotonic() > deadline:
            raise DashboardCheckFailed(failure)
        time.sleep(0.1)


def check_sleep_without_camera(
    binary: Path, session: NestedSession, helper: Path, home: Path, frames: Path,
) -> None:
    config = home / "server-status-display" / "config.toml"
    # An empty fixture list hides the host's cameras, so this case never opens one.
    running, words = open_advanced_tab(
        binary, session, helper, home, frames, "sleep", {"STATUS_DISPLAY_CAMERA_FIXTURE": ""},
    )
    try:
        if read_qa_table(config, "camera_sleep").get("enabled"):
            raise DashboardCheckFailed("Sleep was on before the user turned it on")
        click_settings_switch(helper, session, words, "Use camera detection")
        wait_for_qa_frame(
            session, frames / "sleep-no-camera.png", "sleep after", "minutes", "no camera found",
        )
        wait_for_qa_setting(config, "camera_sleep", "enabled", True, "The camera detection choice was not saved")
        if running.poll() is not None:
            raise DashboardCheckFailed("The app stopped without a camera")
        click_settings_switch(helper, session, words, "Use camera detection")
        wait_for_qa_frame(
            session, frames / "sleep-turned-off.png", "use camera detection",
            absent="sleep after",
        )
        wait_for_qa_setting(config, "camera_sleep", "enabled", False, "Turning off camera detection was not saved")
    finally:
        stop_process(running)


@contextmanager
def github_releases():
    """Serve one stable release and a newer release candidate. Record the requests."""
    requests = []

    def release(version: str) -> dict[str, object]:
        name = f"server-status-display-linux-{platform.machine()}"
        return {
            "tag_name": f"v{version}", "draft": False, "prerelease": "-" in version,
            "assets": [{"name": name, "size": 1, "digest": "sha256:" + "0" * 64}],
        }

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            requests.append(self.path)
            stable, candidate = release("0.0.1"), release("99.0.0-rc1")
            body = json.dumps(stable if self.path == "/releases/latest" else [candidate, stable]).encode()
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
            yield server.server_port, requests
        finally:
            server.shutdown()
            worker.join()


def check_release_candidate_updates(
    binary: Path, session: NestedSession, helper: Path, home: Path, frames: Path,
) -> None:
    config = home / "server-status-display" / "config.toml"
    with github_releases() as (port, requests):
        env = {"STATUS_DISPLAY_CAMERA_FIXTURE": "", "STATUS_DISPLAY_UPDATE_FIXTURE_PORT": str(port)}
        running, words = open_advanced_tab(binary, session, helper, home, frames, "updates", env)
        try:
            if set(requests) != {"/releases/latest"}:
                raise DashboardCheckFailed(f"The app asked for release candidates by default: {requests}")
            click_settings_switch(helper, session, words, "Get release candidates")
            deadline = time.monotonic() + 5
            while not (read_qa_table(config, "updates").get("release_candidates") and "/releases?per_page=20" in requests):
                if time.monotonic() > deadline:
                    raise DashboardCheckFailed(f"The release candidate choice had no effect: {requests}")
                time.sleep(0.1)
            wait_for_qa_frame(session, frames / "updates-on.png", "get release candidates")
        finally:
            stop_process(running)
        # The saved choice applies to the first check after a start.
        requests.clear()
        running = start_app(binary, None, session, env_overrides={"XDG_CONFIG_HOME": str(home), **env})
        try:
            wait_for_qa_frame(session, frames / "updates-restart.png", "updated display")
            send_qa_input(helper, session, "move", str(WIDTH - 85), "57")
            words = wait_for_qa_frame(
                session, frames / "updates-toolbar.png", "refresh", "quit",
                region=(WIDTH // 3, 20, WIDTH - WIDTH // 3, 105),
            )
            # Text recognition misses the colored version button between Refresh and Quit.
            refresh, quit_button = (
                next(word for word in words if text in word["text"].lower()) for text in ("refresh", "quit")
            )
            version = (int(refresh["left"]) + int(refresh["width"]) + int(quit_button["left"])) // 2
            send_qa_input(helper, session, "click", str(version), refresh["top"])
            wait_for_qa_frame(session, frames / "updates-offer.png", "99.0.0-rc1")
            if set(requests) != {"/releases?per_page=20"}:
                raise DashboardCheckFailed(f"The app did not restore the choice: {requests}")
        finally:
            stop_process(running)
            write_qa_profile(config, "Updated display")


def click_sleep_time(helper: Path, session: NestedSession, minutes: dict[str, str]) -> None:
    left = int(minutes["left"])
    row = int(minutes["top"]) + int(minutes["height"]) // 2 + 84
    send_qa_input(helper, session, "click", str(left + 96 - 23), str(row))
    send_qa_input(helper, session, "click", str(left + 2 * (96 + 8) + 26), str(row))


def check_sleep_camera_choice(
    binary: Path, session: NestedSession, helper: Path, home: Path, frames: Path,
) -> None:
    config = home / "server-status-display" / "config.toml"
    running, words = open_advanced_tab(
        binary, session, helper, home, frames, "camera",
        {"STATUS_DISPLAY_CAMERA_FIXTURE": "Integrated Camera,USB Webcam"},
    )
    try:
        click_settings_switch(helper, session, words, "Use camera detection")
        words = wait_for_qa_frame(
            session, frames / "camera-on.png", "integrated camera", "usb webcam", "camera check",
            "no camera image", "sleep after", "view license", region=PICKER_REGION,
        )
        click_qa_word(helper, session, words, "USB")
        wait_for_qa_setting(config, "camera_sleep", "camera", "fixture-camera-2", "The camera choice was not saved")
        # The camera choice redraws the page. Find the fields again before the clicks.
        words = wait_for_qa_frame(
            session, frames / "camera-selected.png", "usb webcam", "sleep after", "minutes", region=PICKER_REGION,
        )
        # The stepper and Save share the row below the two 44px text inputs.
        # Tesseract skips the filled Save button on some desktop themes.
        minutes = next(word for word in words if word["text"] == "Minutes")
        click_sleep_time(helper, session, minutes)
        wait_for_qa_setting(
            config, "camera_sleep", "absence_timeout_seconds", 360, "The incremented sleep time was not saved",
        )
        words = wait_for_qa_frame(
            session, frames / "camera-chosen.png", "usb webcam", region=PICKER_REGION,
        )
        minutes_value = next(
            word for word in words
            if int(word["top"]) > int(minutes["top"]) and abs(int(word["left"]) - int(minutes["left"])) < 30
        )
        if minutes_value["text"] != "6":
            raise DashboardCheckFailed(f"The Minutes field shows {minutes_value['text']!r}, not 6")
        click_settings_switch(helper, session, words, "Active hours")
        wait_for_qa_setting(
            config, "camera_sleep", "active_hours", {"start": "08:00", "end": "22:00"},
            "The active hours choice was not saved",
        )
        wait_for_qa_frame(
            session, frames / "active-hours.png", "active hours", "start hour", "end hour", region=PICKER_REGION,
        )
    finally:
        stop_process(running)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", required=True, type=Path, help="App binary to test.")
    parser.add_argument("--out", type=Path, help="New directory for screenshot evidence.")
    args = parser.parse_args()
    binary = args.app.resolve(strict=True)
    probe = subprocess.run([binary, "--check-camera-fixture"], capture_output=True, timeout=5)
    if probe.returncode or probe.stdout.strip() != b"camera-fixture-supported":
        parser.error("Camera QA requires a debug build with camera fixtures")
    with TemporaryDirectory(prefix="status-display-qa-") as directory:
        scratch = Path(directory)
        frames = args.out.resolve() if args.out else scratch / "frames"
        frames.mkdir(parents=True)
        helper = scratch / "qa-input"
        build_qa_input(helper)
        session = start_nested_session(f"status-qa-{os.getpid()}", WIDTH, HEIGHT)
        try:
            check_agent_usage(binary, session, helper, scratch / "agents", frames, (WIDTH, HEIGHT))
            print("PASS: Verify proxy-only usage, denial and a profile refresh to local usage.")
            check_gallery_search(binary, session, helper, scratch / "gallery", frames)
            print("PASS: Filter the gallery, show no matches and clear the search.")
            home = scratch / "config"
            check_profile_refresh(binary, session, helper, home, frames)
            print("PASS: Reload a new, missing, and restored default profile.")
            check_controls_with_expanded_card(binary, session, helper, home, frames)
            print("PASS: Show the controls while a card is expanded.")
            check_window_mode(binary, session, helper, home, frames)
            print("PASS: Switch between fullscreen and a window in Settings.")
            check_fullscreen_stays_in_front(binary, session, home, frames)
            print("PASS: Keep the fullscreen dashboard in front of other windows.")
            check_unavailable_idle_inhibition(binary, session, helper, home, frames)
            print("PASS: Show retry in place when the desktop cannot confirm idle inhibition. Save and restore Stay awake.")
            check_release_candidate_updates(binary, session, helper, home, frames)
            print("PASS: Offer release candidates only after the switch is on, also after a restart.")
            check_sleep_without_camera(binary, session, helper, home, frames)
            print("PASS: Save camera detection and report a missing camera.")
            check_sleep_camera_choice(binary, session, helper, home, frames)
            print("PASS: Save the chosen camera, an incremented sleep time and active hours.")
        finally:
            session.stop()


if __name__ == "__main__":
    main()
