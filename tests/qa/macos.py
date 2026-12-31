"""macOS desktop QA: input and display modes through Core Graphics, and `screencapture`.

The terminal needs the Accessibility and Screen Recording permissions.
"""

from __future__ import annotations

import ctypes
import os
import subprocess
import sys
import time
from ctypes import c_bool, c_double, c_int32, c_size_t, c_uint16, c_uint32, c_uint64, c_void_p
from pathlib import Path

from session import smallest_mode

graphics = ctypes.CDLL("/System/Library/Frameworks/ApplicationServices.framework/ApplicationServices")
foundation = ctypes.CDLL("/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation")

# Virtual key codes of the letters a to z on an ANSI keyboard.
LETTERS = dict(zip("abcdefghijklmnopqrstuvwxyz", (
    0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9, 13, 7, 16, 6,
)))
KEYS = {"tab": 48, "enter": 36, "escape": 53}
COMMAND = 1 << 20
LEFT_DOWN, LEFT_UP, MOVED, LEFT_DRAGGED = 1, 2, 5, 6
# One step of a wheel moves by three lines on the other systems.
LINES_PER_STEP = 3


DISPLAY_IS_ASLEEP = """
import ctypes
graphics = ctypes.CDLL("/System/Library/Frameworks/ApplicationServices.framework/ApplicationServices")
print(graphics.CGDisplayIsAsleep(graphics.CGMainDisplayID()))
"""


class Point(ctypes.Structure):
    _fields_ = [("x", c_double), ("y", c_double)]


def declare(library, name: str, result, *arguments) -> None:
    function = getattr(library, name)
    function.restype, function.argtypes = result, arguments


declare(graphics, "CGMainDisplayID", c_uint32)
declare(graphics, "CGDisplayCopyAllDisplayModes", c_void_p, c_uint32, c_void_p)
declare(graphics, "CGDisplayCopyDisplayMode", c_void_p, c_uint32)
declare(graphics, "CGDisplaySetDisplayMode", c_int32, c_uint32, c_void_p, c_void_p)
for size in ("Width", "Height", "PixelWidth"):
    declare(graphics, f"CGDisplayModeGet{size}", c_size_t, c_void_p)
declare(graphics, "CGEventCreateMouseEvent", c_void_p, c_void_p, c_uint32, Point, c_uint32)
declare(graphics, "CGEventCreateKeyboardEvent", c_void_p, c_void_p, c_uint16, c_bool)
declare(graphics, "CGEventCreateScrollWheelEvent2", c_void_p, c_void_p, c_uint32, c_uint32, c_int32, c_int32, c_int32)
declare(graphics, "CGEventSetFlags", None, c_void_p, c_uint64)
declare(graphics, "CGEventPost", None, c_uint32, c_void_p)
declare(foundation, "CFArrayGetCount", c_size_t, c_void_p)
declare(foundation, "CFArrayGetValueAtIndex", c_void_p, c_void_p, c_size_t)
declare(foundation, "CFRelease", None, c_void_p)


class MacSession:
    def __init__(self, width: int, height: int) -> None:
        self.display = graphics.CGMainDisplayID()
        self.saved_mode = graphics.CGDisplayCopyDisplayMode(self.display)
        # The list owns its modes, so keep it.
        self.mode_list = graphics.CGDisplayCopyAllDisplayModes(self.display, None)
        modes = {}
        for index in range(foundation.CFArrayGetCount(self.mode_list)):
            mode = foundation.CFArrayGetValueAtIndex(self.mode_list, index)
            points = graphics.CGDisplayModeGetWidth(mode)
            # Text recognition and positions need one pixel for each point.
            if graphics.CGDisplayModeGetPixelWidth(mode) == points:
                modes[points, graphics.CGDisplayModeGetHeight(mode)] = mode
        self.width, self.height = smallest_mode(set(modes), width, height)
        # macOS ends the mode when this process ends.
        if error := graphics.CGDisplaySetDisplayMode(self.display, modes[self.width, self.height], None):
            raise OSError(f"macOS refused the display mode {self.width}x{self.height}: error {error}")
        time.sleep(1)

    def session_env(self) -> dict[str, str]:
        return dict(os.environ)

    def stop(self) -> None:
        graphics.CGDisplaySetDisplayMode(self.display, self.saved_mode, None)
        foundation.CFRelease(self.saved_mode)
        foundation.CFRelease(self.mode_list)

    def before_app_start(self) -> None:
        # The space of an earlier fullscreen app closes first. Until then, no other window can become fullscreen.
        time.sleep(1.5)

    def app_started(self, process: subprocess.Popen) -> None:
        time.sleep(2)  # macOS moves a new window into its fullscreen space.

    def awake_requests(self, process: subprocess.Popen) -> set[str]:
        """Read the power assertions of the app."""
        report = subprocess.check_output(["pmset", "-g", "assertions"], text=True, timeout=10)
        requests = set()
        for line in report.splitlines():
            if line.strip().startswith(f"pid {process.pid}("):
                if "DisplaySleep" in line:
                    requests.add("display")
                if "SystemSleep" in line or "NoIdleSleep" in line:
                    requests.add("system")
        return requests

    def display_is_on(self) -> bool:
        # Core Graphics keeps the first answer in a process without an event loop, so ask from a new one.
        asleep = subprocess.check_output([sys.executable, "-c", DISPLAY_IS_ASLEEP], text=True, timeout=10)
        return asleep.strip() == "0"

    def app_icon_shown(self, process: subprocess.Popen) -> bool:
        """Only a foreground app has an icon in the Dock."""
        app = subprocess.check_output(["lsappinfo", "find", f"pid={process.pid}"], text=True, timeout=10).strip()
        kind = subprocess.check_output(["lsappinfo", "info", "-only", "ApplicationType", app], text=True, timeout=10)
        return "Foreground" in kind

    def capture(self, screenshot: Path) -> None:
        subprocess.run(["screencapture", "-x", "-m", "-t", "png", str(screenshot)], check=True, timeout=10)
        # The image has an alpha channel, which hides inverted text from the text recognition.
        subprocess.run(["magick", str(screenshot), "-alpha", "off", str(screenshot)], check=True, timeout=20)

    def send_input(self, *arguments: str) -> None:
        action, *values = arguments
        if action == "find":
            self.key(LETTERS["f"], COMMAND)
        elif action == "type":
            for letter in values[0]:
                self.key(LETTERS[letter])
        elif action == "key":
            self.key(KEYS[values[0]])
        else:
            x, y, *rest = map(int, values)
            self.mouse(MOVED, x, y)
            if action == "click":
                self.mouse(LEFT_DOWN, x, y)
                self.mouse(LEFT_UP, x, y)
            elif action == "scroll":
                # A positive count scrolls down.
                lines = -LINES_PER_STEP if rest[0] > 0 else LINES_PER_STEP
                line_unit = 1
                for _ in range(abs(rest[0])):
                    self.post(graphics.CGEventCreateScrollWheelEvent2(None, line_unit, 1, lines, 0, 0))
            elif action == "drag":
                time.sleep(0.2)
                self.mouse(LEFT_DOWN, x, y)
                for step in range(1, 11):
                    x_now, y_now = x + (rest[0] - x) * step // 10, y + (rest[1] - y) * step // 10
                    self.mouse(LEFT_DRAGGED, x_now, y_now)
                    time.sleep(0.02)
                self.mouse(LEFT_UP, *rest)
            elif action != "move":
                raise ValueError(action)

    def key(self, code: int, flags: int = 0) -> None:
        for down in (True, False):
            event = graphics.CGEventCreateKeyboardEvent(None, code, down)
            graphics.CGEventSetFlags(event, flags)
            self.post(event)

    def mouse(self, kind: int, x: int, y: int) -> None:
        self.post(graphics.CGEventCreateMouseEvent(None, kind, Point(x, y), 0))

    @staticmethod
    def post(event: int) -> None:
        hardware_events = 0
        graphics.CGEventPost(hardware_events, event)
        foundation.CFRelease(event)
        # Events without a pause can arrive together, and an app can lose some.
        time.sleep(0.01)
