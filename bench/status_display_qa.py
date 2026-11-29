# /// script
# requires-python = ">=3.12"
# dependencies = ["dbus-next==0.2.3"]
# ///
"""Drive the dashboard with fixture profiles in an isolated KWin session."""

from __future__ import annotations

import argparse
import csv
import os
import shlex
import subprocess
import time
from pathlib import Path
from tempfile import TemporaryDirectory

from status_display_bench import AppProcess, NestedSession, start_app, start_nested_session
from status_display_qa_dbus import FakeDesktopBus, start_fake_desktop_bus

WIDTH = 1920
HEIGHT = 1080
RELOAD_ERROR = "could not reload configuration"
# Settings menu content below the tabs. Small button text needs a cropped,
# enlarged, inverted copy for OCR.
PICKER_REGION = (345, 106, 1230, 934)


def build_qa_input(output: Path) -> None:
    flags = subprocess.check_output(
        ["pkg-config", "--cflags", "--libs", "Qt6Core", "wayland-client"],
        text=True,
    )
    subprocess.run(
        [
            "c++", "-std=c++17", "-Wall", "-Wextra", "-Werror", "-I/usr/include/KWayland",
            str(Path(__file__).with_name("status_display_qa_input.cpp")),
            "-o", str(output), *shlex.split(flags), "-lKWaylandClient",
        ],
        check=True,
    )


def send_qa_input(helper: Path, session: NestedSession, *arguments: str) -> None:
    subprocess.run(
        [str(helper), *arguments], env=session.session_env(), check=True, timeout=5,
    )


def read_qa_frame(
    session: NestedSession, screenshot: Path, region: tuple[int, int, int, int] | None = None,
) -> list[dict[str, str]]:
    screenshot.unlink(missing_ok=True)
    subprocess.run(
        ["spectacle", "-b", "-n", "-f", "-o", str(screenshot)],
        env=session.session_env(),
        check=True,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        timeout=10,
    )
    source = screenshot
    if region:
        left, top, width, height = region
        source = screenshot.with_suffix(".ocr.png")
        subprocess.run(
            [
                "magick", str(screenshot), "-crop", f"{width}x{height}+{left}+{top}", "+repage",
                "-colorspace", "Gray", "-negate", "-resize", "200%", str(source),
            ],
            check=True,
            timeout=10,
        )
    try:
        words = subprocess.check_output(
            ["tesseract", str(source), "stdout", "--psm", "11", "tsv"],
            text=True,
            stderr=subprocess.DEVNULL,
            timeout=10,
        )
    finally:
        if region:
            source.unlink(missing_ok=True)
    found = [word for word in csv.DictReader(words.splitlines(), delimiter="\t") if word["text"]]
    if region:
        for word in found:
            for key, offset in (("left", region[0]), ("top", region[1])):
                word[key] = str(offset + int(word[key]) // 2)
            for key in ("width", "height"):
                word[key] = str(int(word[key]) // 2)
    return found


def wait_for_qa_frame(
    session: NestedSession,
    screenshot: Path,
    *expected: str,
    absent: str = "",
    region: tuple[int, int, int, int] | None = None,
) -> list[dict[str, str]]:
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        words = read_qa_frame(session, screenshot, region)
        text = " ".join(word["text"].lower() for word in words)
        if all(phrase in text for phrase in expected) and (not absent or absent not in text):
            return words
        time.sleep(0.15)
    raise RuntimeError(f"Expected {expected!r} in {screenshot.name}")


def qa_word_left(words: list[dict[str, str]], text: str) -> int:
    return int(next(word for word in words if word["text"].lower() == text)["left"])


def click_qa_word(
    helper: Path, session: NestedSession, words: list[dict[str, str]], text: str,
) -> None:
    word = next(word for word in words if word["text"].strip(".") == text)
    x = int(word["left"]) + int(word["width"]) // 2
    y = int(word["top"]) + int(word["height"]) // 2
    send_qa_input(helper, session, "click", str(x), str(y))


def click_qa_switch(
    helper: Path, session: NestedSession, words: list[dict[str, str]], label: str,
) -> None:
    # A switch has no text. It ends the 640-pixel row that starts with its label.
    parts = label.split()
    for index, word in enumerate(words[:len(words) - len(parts) + 1]):
        if [entry["text"] for entry in words[index:index + len(parts)]] == parts:
            x = int(word["left"]) + 640 - 22
            y = int(word["top"]) + int(word["height"]) // 2
            send_qa_input(helper, session, "click", str(x), str(y))
            return
    raise RuntimeError(f"The {label} switch is missing")


def click_camera_detection_switch(
    helper: Path, session: NestedSession, words: list[dict[str, str]],
) -> None:
    click_qa_switch(helper, session, words, "Use camera detection")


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
        send_qa_input(helper, session, "refresh")
        wait_for_qa_frame(session, frames / "first-refresh.png", "configured display")
        config.unlink()
        send_qa_input(helper, session, "refresh")
        wait_for_qa_frame(
            session, frames / "missing-config.png", "configured display", RELOAD_ERROR,
        )
        write_qa_profile(config, "Updated display")
        send_qa_input(helper, session, "refresh")
        wait_for_qa_frame(
            session, frames / "recovered-config.png", "updated display", absent=RELOAD_ERROR,
        )
    finally:
        running.stop()


def check_unavailable_idle_inhibition(
    binary: Path, session: NestedSession, helper: Path, home: Path, frames: Path,
) -> None:
    running = start_app(
        binary, None, session,
        env_overrides={
            "XDG_CONFIG_HOME": str(home),
            "DBUS_SESSION_BUS_ADDRESS": f"unix:path={home / 'missing-session-bus'}",
        },
    )
    try:
        wait_for_qa_frame(session, frames / "idle-startup.png", "updated display")
        send_qa_input(helper, session, "move", str(WIDTH - 85), "57")
        words = wait_for_qa_frame(session, frames / "idle-control.png", "stay awake")
        label = next(word for word in words if word["text"].lower() == "stay")
        x = int(label["left"]) + int(label["width"]) // 2
        y = int(label["top"]) + int(label["height"]) // 2
        send_qa_input(helper, session, "click", str(x), str(y))
        failed = wait_for_qa_frame(
            session, frames / "idle-request-failed.png", "retry stay awake", absent="allow sleep",
        )
        if qa_word_left(words, "windowed") != qa_word_left(failed, "windowed"):
            raise RuntimeError("The stay awake label change moved the toolbar")
    finally:
        running.stop()


def open_advanced_tab(
    binary: Path, session: NestedSession, helper: Path, home: Path, frames: Path,
    name: str, env: dict[str, str],
) -> tuple[object, list[dict[str, str]]]:
    running = start_app(binary, None, session, env_overrides={"XDG_CONFIG_HOME": str(home), **env})
    wait_for_qa_frame(session, frames / f"{name}-startup.png", "updated display")
    send_qa_input(helper, session, "move", str(WIDTH - 85), "57")
    words = wait_for_qa_frame(session, frames / f"{name}-toolbar.png", "settings")
    click_qa_word(helper, session, words, "Settings")
    words = wait_for_qa_frame(session, frames / f"{name}-picker.png", "advanced")
    click_qa_word(helper, session, words, "Advanced")
    words = wait_for_qa_frame(
        session, frames / f"{name}-off.png",
        "use camera detection", "detected nearby", absent="sleep after",
    )
    # Linux cannot hide its taskbar entry, so the page offers no switch for it.
    text = " ".join(word["text"].lower() for word in words)
    if "dock" in text or "taskbar" in text:
        raise RuntimeError("The Advanced page offers to hide the app icon on Linux")
    return running, words


def wait_for_qa_state(state: Path, text: str, failure: str) -> None:
    deadline = time.monotonic() + 5
    while text not in state.read_text(encoding="utf-8"):
        if time.monotonic() > deadline:
            raise RuntimeError(failure)
        time.sleep(0.1)


def check_sleep_without_camera(
    binary: Path, session: NestedSession, helper: Path, home: Path, frames: Path,
) -> None:
    state = home / "server-status-display" / "status-display-state.toml"
    # An empty fixture list hides the host's cameras, so this case never opens one.
    running, words = open_advanced_tab(
        binary, session, helper, home, frames, "sleep", {"STATUS_DISPLAY_CAMERA_FIXTURE": ""},
    )
    try:
        if state.exists() and "enabled = true" in state.read_text(encoding="utf-8"):
            raise RuntimeError("Sleep was on before the user turned it on")
        click_camera_detection_switch(helper, session, words)
        wait_for_qa_frame(
            session, frames / "sleep-no-camera.png", "sleep after", "minutes", "no camera found",
        )
        wait_for_qa_state(state, "enabled = true", "The camera detection choice was not saved")
        if running.process.poll() is not None:
            raise RuntimeError("The app stopped without a camera")
        click_camera_detection_switch(helper, session, words)
        wait_for_qa_frame(
            session, frames / "sleep-turned-off.png", "use camera detection",
            absent="sleep after",
        )
        wait_for_qa_state(state, "enabled = false", "Turning off camera detection was not saved")
    finally:
        running.stop()


def check_sleep_camera_choice(
    binary: Path, session: NestedSession, helper: Path, home: Path, frames: Path,
) -> None:
    state = home / "server-status-display" / "status-display-state.toml"
    running, words = open_advanced_tab(
        binary, session, helper, home, frames, "camera",
        {"STATUS_DISPLAY_CAMERA_FIXTURE": "Integrated Camera,USB Webcam"},
    )
    try:
        click_camera_detection_switch(helper, session, words)
        words = wait_for_qa_frame(
            session, frames / "camera-on.png", "integrated camera", "usb webcam", "camera check",
            "no camera image", "sleep after", "view license", region=PICKER_REGION,
        )
        click_qa_word(helper, session, words, "USB")
        wait_for_qa_state(state, 'camera = "fixture-camera-2"', "The camera choice was not saved")
        # The plus button ends the 96-pixel Minutes field, level with the Save button.
        minutes = next(word for word in words if word["text"] == "Minutes")
        save = next(word for word in words if word["text"] == "Save")
        send_qa_input(
            helper, session, "click",
            str(int(minutes["left"]) + 96 - 23),
            str(int(save["top"]) + int(save["height"]) // 2),
        )
        click_qa_word(helper, session, words, "Save")
        wait_for_qa_state(
            state, "absence_timeout_seconds = 360", "The typed sleep time was not saved",
        )
        words = wait_for_qa_frame(
            session, frames / "camera-chosen.png", "usb webcam", region=PICKER_REGION,
        )
        minutes_value = next(
            word for word in words
            if int(word["top"]) > int(minutes["top"]) and abs(int(word["left"]) - int(minutes["left"])) < 30
        )
        if minutes_value["text"] != "6":
            raise RuntimeError(f"The Minutes field shows {minutes_value['text']!r}, not 6")
    finally:
        running.stop()


def wait_for_app_log(running: AppProcess, text: str, failure: str, after: int = 0) -> int:
    """Waits for a log line that contains `text`. Returns the number of lines read."""
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        lines = list(running.lines)
        if any(text in line for _, line in lines[after:]):
            return len(lines)
        time.sleep(0.1)
    recent = "\n".join(line for _, line in list(running.lines)[-15:])
    raise RuntimeError(f"{failure}. Recent app log:\n{recent}")


def wait_for_qa_condition(check, failure: str) -> None:
    deadline = time.monotonic() + 10
    while not check():
        if time.monotonic() > deadline:
            raise RuntimeError(failure)
        time.sleep(0.1)


def end_away_with_pointer(helper: Path, session: NestedSession) -> None:
    # Input in the first second does not count, and the first pointer report only sets a start.
    time.sleep(1.2)
    send_qa_input(helper, session, "move", "400", "400")
    send_qa_input(helper, session, "move", "900", "700")


def close_status_window(session: NestedSession, scratch: Path) -> None:
    script = scratch / "close-window.js"
    script.write_text(
        "for (const window of workspace.windowList()) {\n"
        "    if (window.resourceClass == \"server-status-display\") window.closeWindow();\n"
        "}\n",
        encoding="utf-8",
    )
    env = session.session_env()
    loaded = subprocess.check_output(
        ["qdbus6", "org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting.loadScript",
         str(script), f"qa-close-{time.monotonic_ns()}"],
        env=env, text=True, timeout=5,
    ).strip()
    subprocess.run(
        ["qdbus6", "org.kde.KWin", f"/Scripting/Script{loaded}", "org.kde.kwin.Script.run"],
        env=env, check=True, timeout=5, stdout=subprocess.DEVNULL,
    )


def check_background_and_away(
    binary: Path, session: NestedSession, helper: Path, home: Path, frames: Path, scratch: Path,
) -> None:
    config = home / "server-status-display" / "config.toml"
    config.parent.mkdir(parents=True)
    write_qa_profile(config, "Updated display")
    state = home / "server-status-display" / "status-display-state.toml"
    desktop: FakeDesktopBus = start_fake_desktop_bus(session.bus_address)
    try:
        running, words = open_advanced_tab(
            binary, session, helper, home, frames, "away",
            {"DBUS_SYSTEM_BUS_ADDRESS": desktop.system_address},
        )
        try:
            if desktop.tray_items:
                raise RuntimeError("The tray icon started before the user turned it on")
            words = wait_for_qa_frame(
                session, frames / "away-advanced.png", "lock when i return", "run in background",
            )
            click_qa_switch(helper, session, words, "Run in background")
            wait_for_qa_state(state, "run_in_background = true", "Run in background was not saved")
            wait_for_qa_condition(lambda: desktop.tray_items, "The tray icon did not register")

            # Lock when I return starts on: the session locks before the away screen closes.
            seen = len(running.lines)
            desktop.call_tray_menu("Start away screen")
            seen = wait_for_app_log(running, "starting the away screen", "The tray did not start the away screen", seen)
            wait_for_qa_frame(session, frames / "away-screen.png", "updated display")
            end_away_with_pointer(helper, session)
            seen = wait_for_app_log(running, "the away screen ended", "Pointer motion did not end the away screen", seen)
            if desktop.locks != ["lock"]:
                raise RuntimeError(f"Expected one lock request, saw {desktop.locks}")

            # Closing the window keeps the app in the tray. A fullscreen
            # dashboard is a layer surface that KWin cannot close, so leave
            # fullscreen first.
            wait_for_qa_frame(session, frames / "away-ended.png", "updated display")
            send_qa_input(helper, session, "move", str(WIDTH - 85), "57")
            words = wait_for_qa_frame(session, frames / "away-ended-toolbar.png", "windowed")
            click_qa_word(helper, session, words, "Windowed")
            wait_for_qa_frame(session, frames / "away-windowed.png", "fullscreen")
            time.sleep(0.5)
            close_status_window(session, scratch)
            seen = wait_for_app_log(running, "running in the tray", "The window did not close to the tray", seen)
            time.sleep(0.5)
            if running.process.poll() is not None:
                raise RuntimeError("The app quit when its window closed with Run in background on")
            wait_for_qa_frame(session, frames / "away-closed-to-tray.png", absent="updated display")
            desktop.call_tray_menu("Show dashboard")
            words = wait_for_qa_frame(session, frames / "away-shown-again.png", "updated display")

            # Lock when I return off: the away screen closes without a lock.
            send_qa_input(helper, session, "move", str(WIDTH - 85), "57")
            words = wait_for_qa_frame(session, frames / "away-toolbar.png", "settings")
            click_qa_word(helper, session, words, "Settings")
            words = wait_for_qa_frame(session, frames / "away-picker.png", "advanced")
            click_qa_word(helper, session, words, "Advanced")
            words = wait_for_qa_frame(session, frames / "away-advanced-2.png", "lock when i return")
            click_qa_switch(helper, session, words, "Lock when I return")
            wait_for_qa_state(state, "lock_on_return = false", "Lock when I return was not saved")
            click_qa_word(helper, session, words, "Start")
            seen = wait_for_app_log(running, "starting the away screen", "The Start away screen button did nothing", seen)
            end_away_with_pointer(helper, session)
            seen = wait_for_app_log(running, "the away screen ended", "The away screen did not end", seen)
            if desktop.locks != ["lock"]:
                raise RuntimeError("The session locked with Lock when I return off")

            # The A key starts the away screen from the dashboard. KWin gives a
            # reopened window focus only after a click.
            wait_for_qa_frame(session, frames / "away-before-key.png", "updated display")
            send_qa_input(helper, session, "click", "960", "540")
            send_qa_input(helper, session, "away")
            seen = wait_for_app_log(running, "starting the away screen", "The A key did not start the away screen", seen)
            end_away_with_pointer(helper, session)
            wait_for_app_log(running, "the away screen ended", "The away screen did not end", seen)

            desktop.call_tray_menu("Quit")
            running.process.wait(timeout=10)
        finally:
            running.stop()
    finally:
        desktop.stop()


def check_camera_away_screen(
    binary: Path, session: NestedSession, helper: Path, home: Path, frames: Path, scratch: Path,
) -> None:
    state = home / "server-status-display" / "status-display-state.toml"
    scene = scratch / "presence-scene"
    scene.write_text("person", encoding="utf-8")
    desktop = start_fake_desktop_bus(session.bus_address)
    try:
        running, words = open_advanced_tab(
            binary, session, helper, home, frames, "camera-away",
            {
                "DBUS_SYSTEM_BUS_ADDRESS": desktop.system_address,
                "STATUS_DISPLAY_CAMERA_FIXTURE": "Integrated Camera",
                "STATUS_DISPLAY_PRESENCE_SCENE": str(scene),
            },
        )
        try:
            click_camera_detection_switch(helper, session, words)
            # The camera check shows the fixture frame and its person score.
            words = wait_for_qa_frame(
                session, frames / "camera-away-on.png", "when no one is around", "sleep after",
                "person in view", absent="no camera image", region=PICKER_REGION,
            )
            click_qa_word(helper, session, words, "Away")
            wait_for_qa_state(state, "away_screen = true", "The away screen choice was not saved")
            words = wait_for_qa_frame(
                session, frames / "camera-away-choice.png", "away screen after",
                region=PICKER_REGION,
            )
            # Set 0:10 with the minus and plus buttons under the Minutes and Seconds fields.
            minutes = next(word for word in words if word["text"] == "Minutes")
            seconds = next(word for word in words if word["text"] == "Seconds")
            save = next(word for word in words if word["text"] == "Save")
            row = str(int(save["top"]) + int(save["height"]) // 2)
            for _ in range(5):
                send_qa_input(helper, session, "click", str(int(minutes["left"]) + 22), row)
            for _ in range(10):
                send_qa_input(helper, session, "click", str(int(seconds["left"]) + 73), row)
            click_qa_word(helper, session, words, "Save")
            wait_for_qa_state(state, "absence_timeout_seconds = 10", "The away time was not saved")
            send_qa_input(helper, session, "move", "960", "540")

            # No person for ten seconds starts the away screen.
            seen = len(running.lines)
            scene.write_text("empty", encoding="utf-8")
            wait_for_qa_frame(
                session, frames / "camera-away-empty.png", "no one in view", "away screen in",
                region=PICKER_REGION,
            )
            deadline = time.monotonic() + 25
            while not any("starting the away screen" in line for _, line in list(running.lines)[seen:]):
                if time.monotonic() > deadline:
                    raise RuntimeError("Ten seconds with no person did not start the away screen")
                time.sleep(0.2)
            wait_for_qa_frame(session, frames / "camera-away-screen.png", "updated display")

            # A person returns: the session locks, then the away screen ends.
            scene.write_text("person", encoding="utf-8")
            wait_for_app_log(running, "the away screen ended", "A returning person did not end the away screen", seen)
            if desktop.locks != ["lock"]:
                raise RuntimeError(f"Expected one lock request, saw {desktop.locks}")
        finally:
            running.stop()
    finally:
        desktop.stop()


def check_away_blacks_out_other_displays(
    binary: Path, helper: Path, home: Path, frames: Path,
) -> None:
    session = start_nested_session(f"status-qa-two-{os.getpid()}", WIDTH, HEIGHT, outputs=2)
    try:
        # No system bus: a lock request cannot reach the real session.
        running = start_app(
            binary, None, session,
            env_overrides={
                "XDG_CONFIG_HOME": str(home),
                "DBUS_SYSTEM_BUS_ADDRESS": f"unix:path={home / 'missing-system-bus'}",
            },
        )
        try:
            wait_for_qa_frame(session, frames / "two-startup.png", "updated display")
            send_qa_input(helper, session, "away")
            wait_for_app_log(running, "starting the away screen", "The A key did not start the away screen")
            # The nested KWin draws no wallpaper, so an empty display is black too.
            # The log confirms the black away window, and the frame shows the dashboard.
            wait_for_app_log(
                running, "away screen covers 1 other displays",
                "The away screen did not cover the second display",
            )
            time.sleep(1.0)
            read_qa_frame(session, frames / "two-away.png")
            end_away_with_pointer(helper, session)
            wait_for_app_log(running, "the away screen ended", "The away screen did not end")
        finally:
            running.stop()
    finally:
        session.stop()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", required=True, type=Path, help="App binary to test.")
    parser.add_argument("--out", type=Path, help="New directory for screenshot evidence.")
    args = parser.parse_args()
    binary = args.app.resolve(strict=True)
    with TemporaryDirectory(prefix="status-display-qa-") as directory:
        scratch = Path(directory)
        frames = args.out.resolve() if args.out else scratch / "frames"
        frames.mkdir(parents=True)
        helper = scratch / "qa-input"
        build_qa_input(helper)
        session = start_nested_session(f"status-qa-{os.getpid()}", WIDTH, HEIGHT)
        try:
            home = scratch / "config"
            check_profile_refresh(binary, session, helper, home, frames)
            print("PASS: Reload a new, missing, and restored default profile.")
            check_unavailable_idle_inhibition(binary, session, helper, home, frames)
            print("PASS: Show retry in place when the desktop cannot confirm idle inhibition.")
            check_sleep_without_camera(binary, session, helper, home, frames)
            print("PASS: Save camera detection and report a missing camera.")
            check_sleep_camera_choice(binary, session, helper, home, frames)
            print("PASS: Save the chosen camera and a typed sleep time.")
            away_home = scratch / "config-away"
            check_background_and_away(binary, session, helper, away_home, frames, scratch)
            print("PASS: Run in the tray, start and end the away screen, and lock on return.")
            camera_home = scratch / "config-camera-away"
            config = camera_home / "server-status-display" / "config.toml"
            config.parent.mkdir(parents=True)
            write_qa_profile(config, "Updated display")
            check_camera_away_screen(binary, session, helper, camera_home, frames, scratch)
            print("PASS: Start the away screen after no person, and lock when a person returns.")
        finally:
            session.stop()
        check_away_blacks_out_other_displays(binary, helper, away_home, frames)
        print("PASS: Black out the second display during the away screen.")


if __name__ == "__main__":
    main()
