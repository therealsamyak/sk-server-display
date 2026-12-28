"""Input and OCR for the isolated KWin dashboard tests."""

from __future__ import annotations

import csv
import shlex
import subprocess
import time
from pathlib import Path

from session import NestedSession


class DashboardCheckFailed(RuntimeError):
    """The dashboard did not reach an expected state."""


# Settings menu content below the tabs. Small button text needs a cropped,
# enlarged, inverted copy for OCR.
PICKER_REGION = (345, 106, 1230, 934)
GALLERY_REGION = (345, 106, 1230, 330)


def build_qa_input(output: Path) -> None:
    flags = subprocess.check_output(
        ["pkg-config", "--cflags", "--libs", "Qt6DBus", "libei-1.0", "wayland-client"],
        text=True,
    )
    subprocess.run(
        [
            "c++", "-std=c++17", "-Wall", "-Wextra", "-Werror", "-I/usr/include/KWayland",
            str(Path(__file__).with_name("input.cpp")),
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
    # A recognized quote mark is plain text. By default, it would hide the rows after it.
    rows = csv.DictReader(words.splitlines(), delimiter="\t", quoting=csv.QUOTE_NONE)
    found = [word for word in rows if word["text"]]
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
    exact: str = "",
    region: tuple[int, int, int, int] | None = None,
) -> list[dict[str, str]]:
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        words = read_qa_frame(session, screenshot, region)
        text = " ".join(word["text"].lower() for word in words)
        # `exact` must match whole words, so "1 wallpaper" rejects "11 wallpapers".
        if (all(phrase in text for phrase in expected) and (not absent or absent not in text)
                and (not exact or f" {exact} " in f" {text} ")):
            return words
        time.sleep(0.15)
    wanted = (*expected, exact) if exact else expected
    raise DashboardCheckFailed(f"Expected {wanted!r} in {screenshot.name}")


def qa_word_left(words: list[dict[str, str]], text: str) -> int:
    return int(next(word for word in words if word["text"].lower() == text)["left"])


def click_qa_word(
    helper: Path, session: NestedSession, words: list[dict[str, str]], text: str,
) -> None:
    word = next(word for word in words if word["text"].strip(".").casefold() == text.casefold())
    x = int(word["left"]) + int(word["width"]) // 2
    y = int(word["top"]) + int(word["height"]) // 2
    send_qa_input(helper, session, "click", str(x), str(y))


def click_settings_switch(
    helper: Path, session: NestedSession, words: list[dict[str, str]], label: str,
) -> None:
    # The switch has no text. It ends the 640-pixel row that starts with its label.
    wanted = label.split()
    for index, word in enumerate(words):
        if [entry["text"] for entry in words[index:index + len(wanted)]] == wanted:
            x = int(word["left"]) + 640 - 22
            y = int(word["top"]) + int(word["height"]) // 2
            send_qa_input(helper, session, "click", str(x), str(y))
            return
    raise DashboardCheckFailed(f"The switch {label!r} is missing")
