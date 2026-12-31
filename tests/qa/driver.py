"""Screenshots and text recognition for the dashboard tests."""

from __future__ import annotations

import csv
import os
import subprocess
import time
from collections.abc import Iterator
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
    return read_screenshot(screenshot, region, 200 if region else 100)


def read_screenshot(
    screenshot: Path, region: tuple[int, int, int, int] | None, percent: int, *options: str,
) -> list[dict[str, str]]:
    left, top = region[:2] if region else (0, 0)
    enlarged = percent != 100
    source = screenshot
    if enlarged:
        crop = ["-crop", f"{region[2]}x{region[3]}+{left}+{top}", "+repage"] if region else []
        source = screenshot.with_suffix(".ocr.png")
        subprocess.run(
            [
                "magick", str(screenshot), *crop, "-colorspace", "Gray", "-negate",
                "-resize", f"{percent}%", str(source),
            ],
            check=True,
            timeout=20,
        )
    try:
        words = recognize_text(source, 6 if region == PICKER_REGION else 11, "-c", "tessedit_create_tsv=1", *options)
    finally:
        if enlarged:
            source.unlink(missing_ok=True)
    # A recognized quote mark is plain text. By default, it would hide the rows after it.
    rows = csv.DictReader(words.splitlines(), delimiter="\t", quoting=csv.QUOTE_NONE)
    found = [word for word in rows if word["text"]]
    if enlarged:
        for word in found:
            for key, offset in (("left", left), ("top", top), ("width", 0), ("height", 0)):
                word[key] = str(offset + int(word[key]) * 100 // percent)
    return found


def read_again(screenshot: Path, region: tuple[int, int, int, int] | None) -> Iterator[list[dict[str, str]]]:
    """Read text that the first reading can miss, because each system draws letters differently."""
    # Method 2 finds the threshold of each part of the image, for buttons with little contrast.
    if region:
        yield read_screenshot(screenshot, region, 200, "-c", "thresholding_method=2")
    yield read_screenshot(screenshot, region, 150)


def qa_readings(
    session: QaSession, screenshot: Path, region: tuple[int, int, int, int] | None, waited: float,
) -> Iterator[list[dict[str, str]]]:
    """Read one frame, in more ways once the check has waited for some time."""
    yield read_qa_frame(session, screenshot, region)
    # By then, the frame is probably right, and the text is hard to read.
    if waited > 4:
        yield from read_again(screenshot, region)


def wait_for_qa_frame(
    session: QaSession,
    screenshot: Path,
    *expected: str,
    absent: str = "",
    exact: str = "",
    region: tuple[int, int, int, int] | None = None,
) -> list[dict[str, str]]:
    started = time.monotonic()
    while time.monotonic() < started + 15:
        for words in qa_readings(session, screenshot, region, time.monotonic() - started):
            text = " ".join(word["text"].lower() for word in words)
            if absent and absent in text:
                break
            # `exact` must match whole words, so "1 wallpaper" rejects "11 wallpapers".
            if all(phrase in text for phrase in expected) and (not exact or f" {exact} " in f" {text} "):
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
