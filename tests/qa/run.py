"""Run all desktop checks, or the given ones, and list the results."""

from __future__ import annotations

import argparse
import subprocess
import sys
import time
from pathlib import Path

SUITES = (
    "dashboard", "config_edits", "overflow", "services", "usage_corners", "system_update", "screen_sizes",
    "camera_sleep", "slideshow",
)
# The camera checks need no screenshots.
WITHOUT_SCREENSHOTS = {"camera_sleep"}


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", type=Path, required=True, help="Debug build of the app.")
    parser.add_argument("--out", type=Path, required=True, help="New directory for the screenshots.")
    parser.add_argument("suites", nargs="*", metavar="suite", help=f"One or more of: {', '.join(SUITES)}.")
    args = parser.parse_args()
    if unknown := set(args.suites) - set(SUITES):
        parser.error(f"unknown suites: {', '.join(sorted(unknown))}")
    args.out.mkdir(parents=True)
    failed = []
    for suite in args.suites or SUITES:
        print(f"== {suite}", flush=True)
        command = [sys.executable, str(Path(__file__).with_name(f"{suite}.py")), "--app", str(args.app)]
        if suite not in WITHOUT_SCREENSHOTS:
            command += ["--out", str(args.out / suite)]
        began = time.monotonic()
        code = subprocess.run(command, check=False).returncode
        print(f"== {suite}: {'failed' if code else 'passed'} after {time.monotonic() - began:.0f} s", flush=True)
        if code:
            failed.append(suite)
    if failed:
        sys.exit(f"Failed: {', '.join(failed)}")


if __name__ == "__main__":
    main()
