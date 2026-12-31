"""Check the toolbar and Settings on common screen sizes and scale factors."""

import argparse
import os
import subprocess
import sys
import time
from pathlib import Path
from tempfile import TemporaryDirectory

from driver import DashboardCheckFailed, read_qa_frame
from session import ScreenUnavailable, start_app, start_qa_session, stop_process

# Physical pixels and scale factor.
SCREENS = (
    "2560x1600@2",  # 13-inch Windows laptop at 200 %: 1280x800.
    "2560x1600@1.5",
    "2940x1912@2",  # 13-inch MacBook: 1470x956.
    "3420x2224@2",  # 15-inch MacBook: 1710x1112.
    "1920x1080@1",
    "1366x768@1",
    "1280x720@1",
    "1024x600@1",  # Small touch panels.
    "800x480@1",
    "2560x1440@1",
    "3840x2160@1.5",
    "3840x2160@1",
    "3440x1440@1",
    "1080x1920@1",
)
TOOLBAR_BUTTONS = 4
# Smallest comfortable touch target, in logical pixels. Borders can lose a pixel each to rounding.
TOUCH_HEIGHT = 44


def gray_line(frame: Path, crop: str) -> bytes:
    return subprocess.check_output(
        ["magick", str(frame), "-crop", crop, "+repage", "-colorspace", "Gray", "-depth", "8", "gray:-"],
    )


def filled_runs(line: bytes) -> list[tuple[int, int]]:
    """Start and end of each run that differs from the plain background at the screen edge."""
    background = line[-1]
    runs, start = [], None
    for position, shade in enumerate((*line, background)):
        if abs(shade - background) > 3 and start is None:
            start = position
        elif abs(shade - background) <= 3 and start is not None:
            runs.append((start, position))
            start = None
    return runs


def check_screen(binary: Path, scratch: Path, frames: Path, screen: str) -> str:
    size, scale = screen.split("@")
    scale = float(scale)
    physical = [int(pixels) for pixels in size.split("x")]
    if sys.platform != "linux":
        # A real desktop keeps its scale. Use a mode with the same space for the dashboard.
        physical, scale = [round(pixels / scale) for pixels in physical], 1
    config = scratch / "config.toml"
    config.write_text('[[host]]\nname = "Office"\nsource = "local"\n', encoding="utf-8")
    session = start_qa_session(f"screen-{os.getpid()}", *physical)
    width = round(session.width / scale)
    try:
        if scale != 1:
            session.set_display_scale(scale)
        running = start_app(binary, config, session)
        try:
            time.sleep(2)
            # A tap in the corner shows the toolbar. The pointer stays off the buttons.
            session.send_input("click", str(width - 3), "3")
            time.sleep(1)
            toolbar = frames / f"{screen}-toolbar.png"
            read_qa_frame(session, toolbar)
            shot = subprocess.check_output(["magick", "identify", "-format", "%w %h", str(toolbar)], text=True)
            shot_width, shot_height = map(int, shot.split())
            density = shot_width / width
            # The column at the left of the Settings label gives the top and bottom of the row,
            # and then of the T3 Code button below it.
            # The right margin is 32 of 1600 design pixels, with the limits of `StatusLayout`.
            inset = 32 * min(max(width / 1600, 0.6), 2) + 6
            right_half = shot_width // 2
            columns = gray_line(toolbar, f"1x{shot_height // 2}+{shot_width - round(inset * density)}+0")
            stacked = [run for run in filled_runs(columns) if run[1] - run[0] > 20 * density][:2]
            if len(stacked) != 2:
                raise DashboardCheckFailed(f"No T3 Code button below Settings at {screen}: {stacked}")
            (top, bottom), (t3_top, t3_bottom) = stacked
            if t3_top - bottom < 2 or abs((t3_bottom - t3_top) - (bottom - top)) > 2:
                raise DashboardCheckFailed(f"Uneven Settings and T3 Code buttons at {screen}: {stacked}")
            row = top + round(5 * density)
            runs = [
                (start + right_half, end + right_half)
                for start, end in filled_runs(gray_line(toolbar, f"{shot_width - right_half}x1+{right_half}+{row}"))
            ]
            buttons = [run for run in runs if run[1] - run[0] > 20 * density][-TOOLBAR_BUTTONS:]
            if len(buttons) != TOOLBAR_BUTTONS:
                raise DashboardCheckFailed(f"{len(buttons)} toolbar buttons at {screen}: {runs}")
            widths = [end - start for start, end in buttons]
            gaps = [after[0] - before[1] for before, after in zip(buttons, buttons[1:])]
            # Rounding to physical pixels can move each edge by one pixel.
            if max(widths) - min(widths) > 2 or max(gaps) - min(gaps) > 2 or min(gaps) < 2:
                raise DashboardCheckFailed(f"Uneven toolbar at {screen}: widths {widths}, gaps {gaps}")
            others = [run for run in runs if run not in buttons]
            if others and buttons[0][0] - others[-1][1] < min(gaps):
                raise DashboardCheckFailed(f"The display selector touches the buttons at {screen}")
            if (bottom - top) / density < TOUCH_HEIGHT - 2:
                raise DashboardCheckFailed(f"The buttons are too low for touch at {screen}: {bottom - top}")
            start, end = buttons[-1]
            session.send_input(
                "click",
                str(round((start + end) / 2 / density)), str(round((top + bottom) / 2 / density)),
            )
            time.sleep(1.5)
            words = read_qa_frame(
                session, frames / f"{screen}-settings.png", (0, 0, shot_width, round(130 * density)),
            )
            tab = next((word for word in words if word["text"].strip("|") == "Advanced"), None)
            if tab is None:
                raise DashboardCheckFailed(f"No Advanced tab at {screen}: {[word['text'] for word in words]}")
            center = [int(tab[edge]) + int(tab[size]) / 2 for edge, size in (("left", "width"), ("top", "height"))]
            session.send_input("click", *(str(round(at / density)) for at in center))
            time.sleep(1)
            read_qa_frame(session, frames / f"{screen}-advanced.png")
            return f"button {widths[0] / density:.0f}x{(bottom - top) / density:.0f}, gap {gaps[0] / density:.0f}"
        finally:
            stop_process(running)
    finally:
        session.stop()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", type=Path, required=True, help="Debug build of the app.")
    parser.add_argument("--out", type=Path, required=True, help="New directory for the screenshots.")
    parser.add_argument("--screen", choices=SCREENS, help="Check only one screen.")
    args = parser.parse_args()
    args.out.mkdir(parents=True)
    with TemporaryDirectory(prefix="screen-sizes-") as directory:
        scratch = Path(directory)
        for screen in [args.screen] if args.screen else SCREENS:
            try:
                result = check_screen(args.app.resolve(strict=True), scratch, args.out, screen)
            except ScreenUnavailable as error:
                print(f"SKIP: {screen}: {error}.", flush=True)
                continue
            print(f"PASS: {screen}: {result}", flush=True)


if __name__ == "__main__":
    main()
