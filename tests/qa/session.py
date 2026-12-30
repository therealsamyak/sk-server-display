"""Run desktop QA in a private KWin session."""

from __future__ import annotations

import os
import signal
import subprocess
import time
from dataclasses import dataclass
from pathlib import Path
from tempfile import TemporaryDirectory


def stop_process(process: subprocess.Popen, *, timeout: float = 5) -> None:
    if process.poll() is None:
        process.terminate()
    try:
        process.wait(timeout=timeout)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()


def start_app(
    binary: Path,
    config: Path | None,
    session: NestedSession,
    *,
    env_overrides: dict[str, str] | None = None,
    arguments: tuple[str, ...] = (),
    log: Path | None = None,
) -> subprocess.Popen:
    env = session.session_env()
    env["RUST_LOG"] = "info"
    # Keep the tester's own agent sessions off the screenshots.
    env["CODEX_HOME"] = env["CLAUDE_CONFIG_DIR"] = "/nonexistent"
    # Never read or restart the tester's own system. Without files, no system update waits.
    env["STATUS_DISPLAY_SYSTEM_UPDATE_FIXTURE"] = "/nonexistent"
    if env_overrides is not None:
        env.update(env_overrides)
    command = [str(binary), *arguments]
    if config is not None:
        command.extend(("--config", str(config)))
    with open(log or os.devnull, "wb") as output:
        return subprocess.Popen(
            command, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=output,
        )


@dataclass
class NestedSession:
    """A nested KWin session on its own D-Bus session bus."""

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


def start_nested_session(socket: str, width: int, height: int) -> NestedSession:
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
    session = NestedSession(socket, bus_address, dbus, kwin, kwin_config)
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
