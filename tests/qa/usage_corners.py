"""Check the complete Usage graph and key in every corner on a short dashboard."""

from __future__ import annotations

import argparse
import os
import re
import subprocess
from datetime import datetime, timezone
from itertools import permutations
from pathlib import Path
from tempfile import TemporaryDirectory

from agents import usage_proxy
from driver import DashboardCheckFailed, wait_for_qa_frame
from session import start_app, start_qa_session, stop_process

WIDTH = 1600
# Settings and T3 Code, with a gap below each. `--system-update` adds the third button.
CONTROLS_HEIGHT = 2 * (44 + 8)
# A real desktop can need a taller display mode.
HEIGHT = 640 + CONTROLS_HEIGHT
PADDING = 32
CARD_WIDTH = round(0.30 * (WIDTH - 2 * PADDING))


def usage_text(frame: Path, *, header_y: int, right: bool) -> tuple[str, int, int]:
    """Read text inside the expanded card, excluding the clock and other cards."""
    x = WIDTH - PADDING - CARD_WIDTH if right else PADDING
    scan = subprocess.check_output([
        "magick", str(frame), "-crop", f"1x{HEIGHT}+{x + 8}+0", "+repage",
        "-depth", "8", "gray:-",
    ])
    top = bottom = header_y
    shade = scan[header_y]
    while top > 0 and scan[top - 1] == shade:
        top -= 1
    while bottom + 1 < HEIGHT and scan[bottom + 1] == shade:
        bottom += 1
    pixels = subprocess.check_output([
        "magick", str(frame), "-crop", f"{CARD_WIDTH}x{bottom - top + 1}+{x}+{top}",
        "+repage", "-colorspace", "Gray", "-negate", "-resize", "300%", "pgm:-",
    ])
    text = subprocess.check_output(
        ["tesseract", "stdin", "stdout", "--psm", "6"],
        input=pixels, stderr=subprocess.DEVNULL,
    ).decode().lower()
    return " ".join(text.split()), top, bottom


def check_corners(
    binary: Path, scratch: Path, frames: Path, cases: list[str], system_update: bool,
) -> None:
    global WIDTH, HEIGHT, CARD_WIDTH
    session = start_qa_session(f"usage-corners-{os.getpid()}", WIDTH, HEIGHT)
    WIDTH, HEIGHT = session.width, session.height
    CARD_WIDTH = round(0.30 * (WIDTH - 2 * PADDING))
    try:
        now = datetime(2026, 12, 19, 12, tzinfo=timezone.utc)
        with usage_proxy(now, deny_repeated_week=False, widest_totals=True) as (port, _, _, _):
            config = scratch / "config.toml"
            config.write_text(
                '[[host]]\nname = "Device fixture"\nsource = "local"\n'
                f'[uptime_kuma]\nurl = "http://127.0.0.1:{port}"\nstatus_page = "fixture"\n'
                f'[ai_usage.proxy]\nurl = "http://127.0.0.1:{port}/v1/usage"\n'
                'token_env = "SSD_QA_USAGE_TOKEN"\n',
                encoding="utf-8",
            )
            updates = scratch / "updates"
            updates.mkdir()
            if system_update:
                (updates / "state").write_text("restart\n", encoding="utf-8")
            for corners in cases:
                running = start_app(binary, config, session, env_overrides={
                    "STATUS_DISPLAY_QA_CORNERS": corners,
                    "STATUS_DISPLAY_SYSTEM_UPDATE_FIXTURE": str(updates),
                    "SSD_QA_USAGE_TOKEN": "fixture-token",
                    "TZ": "UTC",
                })
                try:
                    weekday = datetime.now(timezone.utc).strftime("%A").lower()
                    wait_for_qa_frame(
                        session, frames / f"{corners}-compact.png",
                        "device fixture", "services", "usage", "7 days", weekday,
                    )
                    if system_update:
                        # The first check runs some seconds after the start, and moves the cards.
                        wait_for_qa_frame(
                            session, frames / f"{corners}-button.png", "system update",
                            region=(WIDTH - 250, 20, 250, PADDING + CONTROLS_HEIGHT - 20),
                        )
                    session.send_input("type", "u")
                    frame = frames / f"{corners}-expanded.png"
                    words = wait_for_qa_frame(
                        session, frame, "cache write", "usage", "done", "device fixture", weekday,
                    )
                    positions = {
                        word["text"].lower(): (int(word["left"]), int(word["top"]))
                        for word in words
                    }
                    for label, expected_corner in zip(("device", weekday), corners[1:]):
                        x, y = positions[label]
                        actual = (2 if y >= HEIGHT // 2 else 0) + (1 if x >= WIDTH // 2 else 0)
                        if actual != int(expected_corner):
                            raise DashboardCheckFailed(f"{label} in the wrong corner in {corners}")
                    right = int(corners[0]) % 2 == 1
                    if (positions["services"][0] >= WIDTH // 2) != right:
                        raise DashboardCheckFailed(f"Services in the wrong column in {corners}")
                    text, top, bottom = usage_text(frame, header_y=positions["usage"][1], right=right)
                    labels = ("codex", "claude", "gemini", "other", "dec 13", "dec 19", "cache write", "output")
                    # Text recognition can read a small B as 8 and skip the point in the large total.
                    totals = ("33.33B", "27.77B", "21.12B", "17.77B", "33.3%", "27.8%", "21.1%", "17.8%", "66.66B")
                    patterns = [re.escape(total).replace("B", "[b8]") for total in totals]
                    if not all(re.search(pattern, text) for pattern in (r"99[. ]{1,2}99[b8]", *patterns)):
                        raise DashboardCheckFailed(f"Usage totals clipped in {corners}: {text}")
                    if not all(label in text for label in labels) or text.index("dec 19") >= text.index("output"):
                        raise DashboardCheckFailed(f"Usage chart or token key clipped in {corners}")
                    if (corners[0] in "01" and top > PADDING + 80 + CONTROLS_HEIGHT * right
                            or right and top < PADDING + CONTROLS_HEIGHT
                            or corners[0] in "23" and bottom < HEIGHT - PADDING - 5):
                        raise DashboardCheckFailed(f"Usage card did not stay anchored in {corners}")
                    print(f"PASS: Usage, Devices and clock in {corners}", flush=True)
                finally:
                    stop_process(running)
    finally:
        session.stop()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    cases = ["".join(corner) for corner in permutations("0123", 3)
             if int(corner[0]) % 2 != int(corner[1]) % 2]
    parser.add_argument("--case", choices=cases)
    parser.add_argument("--system-update", action="store_true", help="Also show the System update button.")
    args = parser.parse_args()
    if args.system_update:
        global CONTROLS_HEIGHT, HEIGHT
        CONTROLS_HEIGHT = 3 * (44 + 8)
        HEIGHT = 640 + CONTROLS_HEIGHT
    args.out.mkdir(parents=True)
    with TemporaryDirectory(prefix="usage-corners-") as scratch:
        check_corners(args.app.resolve(strict=True), Path(scratch), args.out,
                      [args.case] if args.case else cases, args.system_update)


if __name__ == "__main__":
    main()
