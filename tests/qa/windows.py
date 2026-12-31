"""Windows desktop QA: input, screenshots and display modes through Win32."""

from __future__ import annotations

import ctypes
import os
import re
import subprocess
import time
import uuid
from ctypes import wintypes
from functools import cached_property
from pathlib import Path

from session import smallest_mode

user32 = ctypes.WinDLL("user32", use_last_error=True)
gdi32 = ctypes.WinDLL("gdi32", use_last_error=True)

KEYS = {"tab": 0x09, "enter": 0x0D, "escape": 0x1B}
VK_CONTROL = 0x11
KEY_UP = 0x0002
MOUSE_MOVE, MOUSE_LEFT_DOWN, MOUSE_LEFT_UP, MOUSE_WHEEL, MOUSE_ABSOLUTE = 0x0001, 0x0002, 0x0004, 0x0800, 0x8000
WHEEL_STEP = 120
GET_FOREGROUND_LOCK_TIMEOUT, SET_FOREGROUND_LOCK_TIMEOUT = 0x2000, 0x2001


class MouseInput(ctypes.Structure):
    _fields_ = [
        ("dx", wintypes.LONG), ("dy", wintypes.LONG), ("data", wintypes.DWORD), ("flags", wintypes.DWORD),
        ("time", wintypes.DWORD), ("extra", ctypes.c_size_t),
    ]


class KeyboardInput(ctypes.Structure):
    _fields_ = [
        ("key", wintypes.WORD), ("scan", wintypes.WORD), ("flags", wintypes.DWORD),
        ("time", wintypes.DWORD), ("extra", ctypes.c_size_t),
    ]


class InputUnion(ctypes.Union):
    _fields_ = [("mouse", MouseInput), ("keyboard", KeyboardInput)]


class Input(ctypes.Structure):
    _fields_ = [("kind", wintypes.DWORD), ("value", InputUnion)]


class DeviceMode(ctypes.Structure):
    """`DEVMODEW` with the display part of its unions."""

    _fields_ = [
        ("device_name", wintypes.WCHAR * 32), ("spec_version", wintypes.WORD), ("driver_version", wintypes.WORD),
        ("size", wintypes.WORD), ("driver_extra", wintypes.WORD), ("fields", wintypes.DWORD),
        ("position", wintypes.POINT), ("orientation", wintypes.DWORD), ("fixed_output", wintypes.DWORD),
        ("printer", ctypes.c_short * 5), ("form_name", wintypes.WCHAR * 32), ("log_pixels", wintypes.WORD),
        ("bits_per_pixel", wintypes.DWORD), ("width", wintypes.DWORD), ("height", wintypes.DWORD),
        ("flags", wintypes.DWORD), ("frequency", wintypes.DWORD), ("reserved", wintypes.DWORD * 8),
    ]


class BitmapHeader(ctypes.Structure):
    _fields_ = [
        ("size", wintypes.DWORD), ("width", wintypes.LONG), ("height", wintypes.LONG), ("planes", wintypes.WORD),
        ("bits", wintypes.WORD), ("compression", wintypes.DWORD), ("image_size", wintypes.DWORD),
        ("x_resolution", wintypes.LONG), ("y_resolution", wintypes.LONG),
        ("colors_used", wintypes.DWORD), ("colors_important", wintypes.DWORD),
    ]


WindowCallback = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
user32.SetProcessDpiAwarenessContext.argtypes = [ctypes.c_void_p]
user32.SendInput.argtypes = [wintypes.UINT, ctypes.POINTER(Input), ctypes.c_int]
user32.EnumDisplaySettingsW.argtypes = [wintypes.LPCWSTR, wintypes.DWORD, ctypes.POINTER(DeviceMode)]
user32.ChangeDisplaySettingsW.argtypes = [ctypes.POINTER(DeviceMode), wintypes.DWORD]
user32.SystemParametersInfoW.argtypes = [wintypes.UINT, wintypes.UINT, ctypes.c_void_p, wintypes.UINT]
user32.EnumWindows.argtypes = [WindowCallback, wintypes.LPARAM]
user32.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
user32.IsWindowVisible.argtypes = user32.SetForegroundWindow.argtypes = [wintypes.HWND]
user32.GetForegroundWindow.restype = wintypes.HWND
user32.GetWindowTextLengthW.argtypes = [wintypes.HWND]
user32.GetDC.argtypes, user32.GetDC.restype = [wintypes.HWND], wintypes.HDC
user32.ReleaseDC.argtypes = [wintypes.HWND, wintypes.HDC]
gdi32.CreateCompatibleDC.argtypes, gdi32.CreateCompatibleDC.restype = [wintypes.HDC], wintypes.HDC
gdi32.CreateCompatibleBitmap.argtypes = [wintypes.HDC, ctypes.c_int, ctypes.c_int]
gdi32.CreateCompatibleBitmap.restype = wintypes.HBITMAP
gdi32.SelectObject.argtypes, gdi32.SelectObject.restype = [wintypes.HDC, wintypes.HGDIOBJ], wintypes.HGDIOBJ
gdi32.BitBlt.argtypes = [
    wintypes.HDC, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int,
    wintypes.HDC, ctypes.c_int, ctypes.c_int, wintypes.DWORD,
]
gdi32.GetDIBits.argtypes = [
    wintypes.HDC, wintypes.HBITMAP, wintypes.UINT, wintypes.UINT, ctypes.c_void_p,
    ctypes.POINTER(BitmapHeader), wintypes.UINT,
]
gdi32.DeleteObject.argtypes, gdi32.DeleteDC.argtypes = [wintypes.HGDIOBJ], [wintypes.HDC]


def check(result, call: str):
    if not result:
        raise OSError(ctypes.get_last_error(), f"{call} failed")
    return result


def display_modes() -> dict[tuple[int, int], DeviceMode]:
    modes, index = {}, 0
    while True:
        mode = DeviceMode(size=ctypes.sizeof(DeviceMode))
        if not user32.EnumDisplaySettingsW(None, index, ctypes.byref(mode)):
            return modes
        if mode.bits_per_pixel == 32 and mode.orientation == 0:
            modes[mode.width, mode.height] = mode
        index += 1


class DisplayState:
    """Follows whether Windows has the display on."""

    def __init__(self) -> None:
        self.on = True
        callback = ctypes.WINFUNCTYPE(wintypes.ULONG, ctypes.c_void_p, wintypes.ULONG, ctypes.c_void_p)

        def changed(_context, _kind, setting) -> int:
            # A setting has a GUID, the length of its data and the data: 0 off, 1 on, 2 dimmed.
            self.on = ctypes.cast(setting, ctypes.POINTER(wintypes.DWORD))[5] != 0
            return 0

        # Windows keeps pointers to these.
        self.callback = callback(changed)
        self.parameters = (ctypes.c_void_p * 2)(ctypes.cast(self.callback, ctypes.c_void_p), None)
        console_display_state = uuid.UUID("6fe69556-704a-47a0-8f24-c28d936fda47").bytes_le
        self.registration = ctypes.c_void_p()
        notify_callback = 2
        error = ctypes.WinDLL("powrprof").PowerSettingRegisterNotification(
            console_display_state, notify_callback, self.parameters, ctypes.byref(self.registration),
        )
        if error:
            raise OSError(error, "PowerSettingRegisterNotification failed")


class WindowsSession:
    def __init__(self, width: int, height: int) -> None:
        self.started_apps: set[str] = set()
        # Pixels, not units of the display scale.
        per_monitor_v2 = ctypes.c_void_p(-4)
        user32.SetProcessDpiAwarenessContext(per_monitor_v2)
        if (scale := user32.GetDpiForSystem()) != 96:
            raise SystemExit(f"Set the display scale to 100 %, not {scale * 100 // 96} %, and sign in again.")
        if time.timezone or time.daylight:
            raise SystemExit("Set the time zone to UTC (`tzutil /s UTC`). Windows apps cannot have another one.")
        modes = display_modes()
        self.width, self.height = smallest_mode(set(modes), width, height)
        # A temporary mode. Windows also ends it when this process ends.
        temporary = 0x4
        if user32.ChangeDisplaySettingsW(ctypes.byref(modes[self.width, self.height]), temporary) != 0:
            raise OSError(f"Windows refused the display mode {self.width}x{self.height}")
        time.sleep(1)
        # Let a new app take the focus from this terminal.
        self.focus_lock = wintypes.DWORD()
        user32.SystemParametersInfoW(GET_FOREGROUND_LOCK_TIMEOUT, 0, ctypes.byref(self.focus_lock), 0)
        user32.SystemParametersInfoW(SET_FOREGROUND_LOCK_TIMEOUT, 0, None, 0)

    def session_env(self) -> dict[str, str]:
        return dict(os.environ)

    def stop(self) -> None:
        self.stop_reloaded_apps()
        user32.SystemParametersInfoW(SET_FOREGROUND_LOCK_TIMEOUT, 0, ctypes.c_void_p(self.focus_lock.value), 0)
        user32.ChangeDisplaySettingsW(None, 0)

    def stop_reloaded_apps(self) -> None:
        """Reload starts a new process on Windows, which outlives the one that the check started."""
        script = (
            "Get-CimInstance Win32_Process | ? ExecutablePath -eq $env:QA_APP"
            " | % { Stop-Process -Force -Id $_.ProcessId; Wait-Process -ErrorAction Ignore -Id $_.ProcessId }"
        )
        for app in self.started_apps:
            subprocess.run(
                ["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", script],
                env={**os.environ, "QA_APP": app}, check=True, timeout=30,
            )

    def before_app_start(self) -> None:
        pass

    def app_started(self, process: subprocess.Popen) -> None:
        self.started_apps.add(str(Path(str(process.args[0])).resolve()))
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline and process.poll() is None:
            if window := self.app_window(process.pid):
                user32.SetForegroundWindow(window)
                time.sleep(0.5)  # Windows moves a new window while it opens.
                return
            time.sleep(0.05)

    def awake_requests(self, process: subprocess.Popen) -> set[str]:
        """Read the requests of the app from `powercfg`, which needs an administrator."""
        # The report has a device name in place of the drive letter.
        path = Path(str(process.args[0])).resolve()
        program = str(path).removeprefix(path.drive).lower()
        report = subprocess.run(["powercfg", "/requests"], check=False, capture_output=True, text=True, timeout=10)
        if report.returncode:
            raise PermissionError(f"powercfg /requests failed: {report.stdout}{report.stderr}")
        kinds = re.split(r"^(\w+):$", report.stdout, flags=re.MULTILINE)
        return {
            kind.lower() for kind, requests in zip(kinds[1::2], kinds[2::2])
            if kind in ("DISPLAY", "SYSTEM") and program in requests.lower()
        }

    @cached_property
    def display_state(self) -> DisplayState:
        return DisplayState()

    def display_is_on(self) -> bool:
        return self.display_state.on

    def app_icon_shown(self, process: subprocess.Popen) -> bool:
        """Look for the button of the window in the taskbar."""
        script = (
            "Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes;"
            "$root = [Windows.Automation.AutomationElement]::RootElement;"
            "$class = [Windows.Automation.AutomationElement]::ClassNameProperty;"
            "$bar = $root.FindFirst('Children', (New-Object Windows.Automation.PropertyCondition $class, 'Shell_TrayWnd'));"
            "if (!$bar) { throw 'no taskbar' };"
            "$bar.FindAll('Descendants', [Windows.Automation.Condition]::TrueCondition) | % { $_.Current.Name }"
        )
        names = subprocess.run(
            ["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", script],
            capture_output=True, text=True, timeout=30, check=True,
        ).stdout
        # A taskbar that groups its buttons shows the name of the program, not the title of the window.
        return "server status display" in names.replace("-", " ").lower()

    @staticmethod
    def app_window(pid: int) -> int | None:
        found = []

        def visit(window, _):
            owner = wintypes.DWORD()
            user32.GetWindowThreadProcessId(window, ctypes.byref(owner))
            if owner.value == pid and user32.IsWindowVisible(window) and user32.GetWindowTextLengthW(window):
                found.append(window)
            return True

        user32.EnumWindows(WindowCallback(visit), 0)
        return found[0] if found else None

    def send_input(self, *arguments: str) -> None:
        action, *values = arguments
        if action == "find":
            self.keys(ord("F"), VK_CONTROL)
        elif action == "type":
            for letter in values[0]:
                self.keys(ord(letter.upper()))
        elif action == "key":
            self.keys(KEYS[values[0]])
        else:
            x, y, *rest = map(int, values)
            self.move(x, y)
            if action == "click":
                self.mouse(MOUSE_LEFT_DOWN)
                self.mouse(MOUSE_LEFT_UP)
            elif action == "scroll":
                # A positive count scrolls down.
                for _ in range(abs(rest[0])):
                    self.mouse(MOUSE_WHEEL, data=-WHEEL_STEP if rest[0] > 0 else WHEEL_STEP)
            elif action == "drag":
                time.sleep(0.2)
                self.mouse(MOUSE_LEFT_DOWN)
                for step in range(1, 11):
                    self.move(x + (rest[0] - x) * step // 10, y + (rest[1] - y) * step // 10)
                    time.sleep(0.02)
                self.mouse(MOUSE_LEFT_UP)
            elif action != "move":
                raise ValueError(action)

    def keys(self, key: int, modifier: int | None = None) -> None:
        pressed = [modifier, key] if modifier else [key]
        events = [(code, 0) for code in pressed] + [(code, KEY_UP) for code in reversed(pressed)]
        for code, flags in events:
            self.send(Input(1, InputUnion(keyboard=KeyboardInput(key=code, flags=flags))))

    def move(self, x: int, y: int) -> None:
        # Absolute positions go from 0 to 65535. Aim at the center of the pixel.
        self.mouse(
            MOUSE_MOVE | MOUSE_ABSOLUTE,
            dx=(2 * x + 1) * 32768 // self.width, dy=(2 * y + 1) * 32768 // self.height,
        )

    def mouse(self, flags: int, dx: int = 0, dy: int = 0, data: int = 0) -> None:
        self.send(Input(0, InputUnion(mouse=MouseInput(dx, dy, data & 0xFFFFFFFF, flags))))

    @staticmethod
    def send(event: Input) -> None:
        check(user32.SendInput(1, ctypes.byref(event), ctypes.sizeof(Input)), "SendInput")

    def capture(self, screenshot: Path) -> None:
        screen = check(user32.GetDC(None), "GetDC")
        memory = check(gdi32.CreateCompatibleDC(screen), "CreateCompatibleDC")
        bitmap = check(gdi32.CreateCompatibleBitmap(screen, self.width, self.height), "CreateCompatibleBitmap")
        previous = gdi32.SelectObject(memory, bitmap)
        try:
            source_copy = 0x00CC0020
            check(gdi32.BitBlt(memory, 0, 0, self.width, self.height, screen, 0, 0, source_copy), "BitBlt")
            gdi32.SelectObject(memory, previous)
            # A negative height gives the top row first.
            header = BitmapHeader(ctypes.sizeof(BitmapHeader), self.width, -self.height, 1, 32)
            pixels = ctypes.create_string_buffer(self.width * self.height * 4)
            check(
                gdi32.GetDIBits(memory, bitmap, 0, self.height, pixels, ctypes.byref(header), 0), "GetDIBits",
            )
        finally:
            gdi32.DeleteObject(bitmap)
            gdi32.DeleteDC(memory)
            user32.ReleaseDC(None, screen)
        subprocess.run(
            ["magick", "-size", f"{self.width}x{self.height}", "-depth", "8", "bgra:-", "-alpha", "off", str(screenshot)],
            input=pixels.raw, check=True, timeout=20,
        )
