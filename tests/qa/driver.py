"""Screenshots and text recognition for the dashboard tests."""

from __future__ import annotations

import csv
import os
import subprocess
import time
from pathlib import Path

from session import QaSession


class DashboardCheckFailed(RuntimeError):
    """The dashboard did not reach an expected state."""


# Settings menu content below the tabs. Small button text needs a cropped,
# enlarged, inverted copy for OCR.
PICKER_REGION = (345, 106, 1230, 934)
GALLERY_REGION = (345, 106, 1230, 330)


def recognize_text(image: Path | bytes, page_mode: int, *options: str) -> str:
    """Read the text of an image file, or of the bytes of an image."""
    return subprocess.run(
        ["tesseract", "stdin" if isinstance(image, bytes) else str(image), "stdout", "--psm", str(page_mode), *options],
        input=image if isinstance(image, bytes) else None,
        # More threads are slower for these small images, most of all when checks run at the same time.
        env={**os.environ, "OMP_THREAD_LIMIT": "1"},
        check=True, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=30,
    ).stdout.decode()


def read_qa_frame(
    session: QaSession, screenshot: Path, region: tuple[int, int, int, int] | None = None,
) -> list[dict[str, str]]:
    screenshot.unlink(missing_ok=True)
    session.capture(screenshot)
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
            timeout=20,
        )
    try:
        words = recognize_text(source, 6 if region == PICKER_REGION else 11, "-c", "tessedit_create_tsv=1")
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
    session: QaSession,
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
    session: QaSession, words: list[dict[str, str]], text: str,
) -> None:
    word = next(word for word in words if word["text"].strip(".").casefold() == text.casefold())
    x = int(word["left"]) + int(word["width"]) // 2
    y = int(word["top"]) + int(word["height"]) // 2
    session.send_input("click", str(x), str(y))


def click_settings_switch(
    session: QaSession, words: list[dict[str, str]], label: str,
) -> None:
    # The switch has no text. It ends the 640-pixel row that starts with its label.
    wanted = label.split()
    for index, word in enumerate(words):
        if [entry["text"] for entry in words[index:index + len(wanted)]] == wanted:
            x = int(word["left"]) + 640 - 22
            y = int(word["top"]) + int(word["height"]) // 2
            session.send_input("click", str(x), str(y))
            return
    raise DashboardCheckFailed(f"The switch {label!r} is missing")
