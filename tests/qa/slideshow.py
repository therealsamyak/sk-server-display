"""Check that the slideshow timer swipes to each next wallpaper, also with an expanded card."""

from __future__ import annotations

import argparse
import os
import subprocess
import time
from pathlib import Path
from tempfile import TemporaryDirectory

from driver import DashboardCheckFailed, wait_for_qa_frame
from overflow import enter_window, glances_server, wait_for_open_window, write_profile
from session import QaSession, start_app, start_qa_session, stop_process

WIDTH = 1280
HEIGHT = 720
# One strong color for each wallpaper, so one pixel tells which one shows.
SLIDES = {"red": "#602020", "green": "#206020", "blue": "#202060"}
# The shortest time per slide is one minute.
SLIDE_SECONDS = 60
CHANGE_TIMEOUT = SLIDE_SECONDS + 15


def slideshow_config(home: Path) -> str:
    images = ""
    for name, color in SLIDES.items():
        path = home / f"{name}.png"
        subprocess.run(["magick", "-size", f"{WIDTH}x{HEIGHT}", f"xc:{color}", str(path)], check=True)
        images += (
            f'[[wallpapers.images]]\nid = "{name}"\npath = "{path.as_posix()}"\n'
            'placement = "split"\nappearance = "opaque"\n'
        )
    favorites = ", ".join(f'"{name}"' for name in SLIDES)
    return f'[wallpapers]\nplay = "favorites"\nfavorites = [{favorites}]\ninterval_minutes = 1\n{images}'


def edge_slides(session: QaSession, screenshot: Path) -> tuple[str, str]:
    """The wallpapers at the left and the right edge. During a swipe, they differ."""
    screenshot.unlink(missing_ok=True)
    session.capture(screenshot)
    shown = []
    for x in (2, WIDTH - 3):
        text = subprocess.check_output(
            ["magick", str(screenshot), "-format", f"%[fx:p{{{x},2}}.r] %[fx:p{{{x},2}}.g] %[fx:p{{{x},2}}.b]", "info:"],
            text=True, timeout=20,
        )
        channels = [float(value) for value in text.split()]
        shown.append(tuple(SLIDES)[channels.index(max(channels))])
    return shown[0], shown[1]


def wait_for_swipe(session: QaSession, frames: Path, before: str, after: str) -> None:
    """Wait until the timer replaces `before`, and require a frame with both wallpapers."""
    deadline = time.monotonic() + CHANGE_TIMEOUT
    swiped = False
    while time.monotonic() < deadline:
        edges = edge_slides(session, frames / f"slide-{after}.png")
        if edges == (before, after):
            swiped = True
            (frames / f"slide-{after}.png").replace(frames / f"swipe-to-{after}.png")
        elif edges == (after, after):
            if not swiped:
                raise DashboardCheckFailed(f"The wallpaper changed to {after} without a visible swipe")
            return
        elif edges != (before, before):
            raise DashboardCheckFailed(f"Expected {before} or {after} at the edges, not {edges}")
    raise DashboardCheckFailed(f"{before} did not change to {after} in {CHANGE_TIMEOUT} s")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    args.out.mkdir(parents=True)
    with TemporaryDirectory(prefix="slideshow-") as directory, glances_server() as port:
        scratch = Path(directory)
        env = write_profile(scratch / "profile", port, ("Alpha", "Bravo"), slideshow_config(scratch))
        session = start_qa_session(f"slideshow-{os.getpid()}", WIDTH, HEIGHT)
        try:
            running = start_app(args.app.resolve(strict=True), None, session, env_overrides=env)
            try:
                tops = wait_for_open_window(session, args.out / "open.png", "alpha", "bravo")
                enter_window(session, tops["bravo"])
                session.send_input("click", "200", str(tops["bravo"]))
                wait_for_qa_frame(session, args.out / "expanded.png", "bravo", "done")
                wait_for_swipe(session, args.out, "red", "green")
                wait_for_swipe(session, args.out, "green", "blue")
                wait_for_qa_frame(session, args.out / "still-expanded.png", "bravo", "done")
            finally:
                stop_process(running)
            print("PASS: Swipe to each next wallpaper on time while a card is expanded.", flush=True)
        finally:
            session.stop()


if __name__ == "__main__":
    main()
