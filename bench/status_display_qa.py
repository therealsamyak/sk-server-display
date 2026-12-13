# /// script
# requires-python = ">=3.12"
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

from status_display_bench import NestedSession, start_app, start_nested_session

WIDTH = 1920
HEIGHT = 1080
RELOAD_ERROR = "could not reload configuration"
# Settings menu content below the tabs. Small button text needs a cropped,
# enlarged, inverted copy for OCR.
PICKER_REGION = (345, 106, 1230, 934)
GALLERY_REGION = (345, 106, 1230, 330)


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
            ["tesseract", str(source), "stdout", "--psm", "6" if region == PICKER_REGION else "11", "tsv"],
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


def click_camera_detection_switch(
    helper: Path, session: NestedSession, words: list[dict[str, str]],
) -> None:
    # The switch has no text. It ends the 640-pixel row that starts with its label.
    for index, word in enumerate(words[:-2]):
        if [entry["text"] for entry in words[index:index + 3]] == ["Use", "camera", "detection"]:
            x = int(word["left"]) + 640 - 22
            y = int(word["top"]) + int(word["height"]) // 2
            send_qa_input(helper, session, "click", str(x), str(y))
            return
    raise RuntimeError("The camera detection switch is missing")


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


def check_gallery_search(
    binary: Path, session: NestedSession, helper: Path, home: Path, frames: Path,
) -> None:
    # Even without artwork the preset catalog is searchable. Use a separate profile.
    folder = home / "server-status-display"
    folder.mkdir(parents=True)
    (folder / "config.toml").write_text(
        'preset_wallpapers = "."\n[[host]]\nname = "Gallery display"\nsource = "local"\n',
        encoding="utf-8",
    )
    running = start_app(binary, None, session, env_overrides={"XDG_CONFIG_HOME": str(home)})
    try:
        wait_for_qa_frame(session, frames / "gallery-startup.png", "gallery display")
        send_qa_input(helper, session, "move", str(WIDTH - 85), "57")
        words = wait_for_qa_frame(session, frames / "gallery-toolbar.png", "settings")
        click_qa_word(helper, session, words, "Settings")
        words = wait_for_qa_frame(
            session, frames / "gallery.png", "search", "kokomi", "nilou", region=GALLERY_REGION,
        )
        click_qa_word(helper, session, words, "Search")
        time.sleep(0.35)  # GPUI installs the text input handler on the next frame.
        send_qa_input(helper, session, "type", "kokomi")
        wait_for_qa_frame(
            session, frames / "gallery-match.png", "yolanda kokomi", "clear", "1 wallpaper",
            absent="nilou", region=GALLERY_REGION,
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
        "use camera detection", "detected nearby", absent="sleep after", region=PICKER_REGION,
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


def click_sleep_time(
    helper: Path, session: NestedSession, minutes: dict[str, str], increments: int = 1,
) -> None:
    left = int(minutes["left"])
    row = int(minutes["top"]) + int(minutes["height"]) // 2 + 84
    for _ in range(increments):
        send_qa_input(helper, session, "click", str(left + 96 - 23), str(row))
    send_qa_input(helper, session, "click", str(left + 2 * (96 + 8) + 26), str(row))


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
        # The stepper and Save share the row below the two 44px text inputs.
        # Tesseract skips the filled Save button on some desktop themes.
        minutes = next(word for word in words if word["text"] == "Minutes")
        click_sleep_time(helper, session, minutes)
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
            check_gallery_search(binary, session, helper, scratch / "gallery", frames)
            print("PASS: Filter the gallery, show no matches and clear the search.")
            home = scratch / "config"
            check_profile_refresh(binary, session, helper, home, frames)
            print("PASS: Reload a new, missing, and restored default profile.")
            check_unavailable_idle_inhibition(binary, session, helper, home, frames)
            print("PASS: Show retry in place when the desktop cannot confirm idle inhibition.")
            check_sleep_without_camera(binary, session, helper, home, frames)
            print("PASS: Save camera detection and report a missing camera.")
            check_sleep_camera_choice(binary, session, helper, home, frames)
            print("PASS: Save the chosen camera and a typed sleep time.")
        finally:
            session.stop()


if __name__ == "__main__":
    main()
