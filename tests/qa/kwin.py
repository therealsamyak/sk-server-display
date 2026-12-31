"""Linux desktop QA in a private KWin session."""

from __future__ import annotations

import atexit
import os
import shlex
import signal
import subprocess
import time
from dataclasses import dataclass
from functools import cache
from pathlib import Path
from tempfile import TemporaryDirectory

from session import remove_alpha, stop_process


@cache
def input_helper() -> Path:
    """Build the program that sends input to KWin."""
    folder = TemporaryDirectory(prefix="qa-kwin-input-", ignore_cleanup_errors=True)
    atexit.register(folder.cleanup)
    output = Path(folder.name) / "kwin-input"
    flags = subprocess.check_output(
        ["pkg-config", "--cflags", "--libs", "Qt6DBus", "libei-1.0", "wayland-client"],
        text=True,
    )
    subprocess.run(
        [
            "c++", "-std=c++17", "-Wall", "-Wextra", "-Werror", "-I/usr/include/KWayland",
            str(Path(__file__).with_name("kwin_input.cpp")),
            "-o", str(output), *shlex.split(flags), "-lKWaylandClient",
        ],
        check=True,
    )
    return output


@dataclass
class KWinSession:
    """A nested KWin session on its own D-Bus session bus."""

    width: int
    height: int
    socket: str
    bus_address: str
    dbus: subprocess.Popen
    kwin: subprocess.Popen
    kwin_config: TemporaryDirectory

    def session_env(self) -> dict[str, str]:
        env = dict(os.environ)
        env.pop("DISPLAY", None)
        env["WAYLAND_DISPLAY"] = self.socket
        env["DBUS_SESSION_BUS_ADDRESS"] = self.bus_address
        return env

    def send_input(self, *arguments: str) -> None:
        subprocess.run([str(input_helper()), *arguments], env=self.session_env(), check=True, timeout=5)

    def capture(self, screenshot: Path) -> None:
        shot = subprocess.run(
            ["spectacle", "-b", "-n", "-f", "-o", str(screenshot)],
            env=self.session_env(), check=False, capture_output=True, text=True, timeout=10,
        )
        if shot.returncode or not screenshot.exists():
            raise RuntimeError(f"Spectacle failed with {shot.returncode}: {shot.stderr}")
        remove_alpha(screenshot)

    def before_app_start(self) -> None:
        pass

    def app_started(self, process: subprocess.Popen) -> None:
        pass

    def stop(self) -> None:
        try:
            stop_process(self.kwin, timeout=10)
            self.stop_bus_helpers()
        finally:
            stop_process(self.dbus, timeout=10)
            self.kwin_config.cleanup()

    def set_display_scale(self, scale: float) -> None:
        subprocess.run(
            ["kscreen-doctor", f"output.1.scale.{scale:g}"],
            env=self.session_env(), check=True, capture_output=True, timeout=10,
        )
        time.sleep(0.5)

    def stop_bus_helpers(self) -> None:
        if not self.bus_address:
            return
        # KWin starts helper services on this bus. Stop them with the bus.
        bus_variable = f"DBUS_SESSION_BUS_ADDRESS={self.bus_address}".encode()
        for proc in Path("/proc").iterdir():
            if not proc.name.isdigit():
                continue
            pid = int(proc.name)
            if pid in (os.getpid(), self.dbus.pid, self.kwin.pid):
                continue
            try:
                environ = (proc / "environ").read_bytes()
            except OSError:
                continue
            if bus_variable in environ.split(b"\0"):
                try:
                    os.kill(pid, signal.SIGTERM)
                except ProcessLookupError:
                    pass


def start_kwin_session(socket: str, width: int, height: int) -> KWinSession:
    """Starts KWin with one virtual display of `width` x `height` physical pixels."""
    runtime_dir = Path(os.environ["XDG_RUNTIME_DIR"])
    if (runtime_dir / socket).exists():
        raise FileExistsError(runtime_dir / socket)
    dbus = subprocess.Popen(
        ["dbus-daemon", "--session", "--nofork", "--print-address=1"],
        stdout=subprocess.PIPE,
        text=True,
    )
    try:
        assert dbus.stdout is not None
        bus_address = dbus.stdout.readline().strip()
        if not bus_address:
            raise RuntimeError("private D-Bus did not report an address")
        env = dict(os.environ)
        env.pop("DISPLAY", None)
        env["DBUS_SESSION_BUS_ADDRESS"] = bus_address
        # KWin saves display settings. Keep them out of the tester's own desktop.
        kwin_config = TemporaryDirectory(prefix="qa-kwin-config-", ignore_cleanup_errors=True)
        env["XDG_CONFIG_HOME"] = kwin_config.name
        # Without animations, a new window has its position at once.
        (Path(kwin_config.name) / "kdeglobals").write_text("[KDE]\nAnimationDurationFactor=0\n")
        # Some distributions let only installed programs send input and take screenshots.
        env["KWIN_WAYLAND_NO_PERMISSION_CHECKS"] = env["KWIN_SCREENSHOT_NO_PERMISSION_CHECKS"] = "1"
        kwin = subprocess.Popen(
            ["kwin_wayland", "--virtual", "--no-lockscreen", "--socket", socket,
             "--width", str(width), "--height", str(height)],
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
    except BaseException:
        stop_process(dbus, timeout=10)
        raise
    session = KWinSession(width, height, socket, bus_address, dbus, kwin, kwin_config)
    try:
        for _ in range(100):
            if (runtime_dir / socket).exists():
                time.sleep(1.0)
                return session
            if kwin.poll() is not None:
                break
            time.sleep(0.1)
        raise RuntimeError("nested KWin did not start")
    except BaseException:
        session.stop()
        raise
