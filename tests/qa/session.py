"""Run desktop QA with native input and screenshots.

Linux uses a private KWin session. Windows and macOS have no nested desktop, so
their sessions use the real one.
"""

from __future__ import annotations

import atexit
import json
import os
import subprocess
import sys
from functools import cache
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from socketserver import TCPServer
from tempfile import TemporaryDirectory
from threading import Thread
from typing import Protocol


class LocalServer(ThreadingHTTPServer):
    """An HTTP server that does not look up its own name, which makes macOS ask for local network access."""

    def server_bind(self) -> None:
        TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address[:2]


def remove_alpha(screenshot: Path) -> None:
    """Some systems add an alpha channel, which hides inverted text from the text recognition."""
    subprocess.run(["magick", str(screenshot), "-alpha", "off", str(screenshot)], check=True, timeout=20)


class ScreenUnavailable(Exception):
    """The computer has no display mode of at least the size that a check needs."""


class QaSession(Protocol):
    """A desktop with one display at a scale of 1. `width` and `height` are its pixels."""

    width: int
    height: int

    def session_env(self) -> dict[str, str]: ...

    def send_input(self, *arguments: str) -> None:
        """Take `move X Y`, `click X Y`, `drag X Y X Y`, `scroll X Y STEPS`, `type LETTERS`, `key NAME` or `find`.

        Linux also takes `touch X Y X Y` for one finger.
        """

    def capture(self, screenshot: Path) -> None: ...

    def before_app_start(self) -> None:
        """Wait until the desktop can take a new app, if an earlier one can still be in the way."""

    def app_started(self, process: subprocess.Popen) -> None:
        """Wait until a new app has its final position and the keyboard focus, if the desktop does not do that."""

    def stop(self) -> None: ...


class DesktopSession(QaSession, Protocol):
    """The real desktop of Windows or macOS, which also reports what the app asks the system for."""

    def awake_requests(self, process: subprocess.Popen) -> set[str]:
        """Which of `display` and `system` the app keeps awake."""
        ...

    def display_is_on(self) -> bool: ...

    def app_icon_shown(self, process: subprocess.Popen) -> bool:
        """Whether the taskbar or the Dock shows the app."""
        ...


def start_qa_session(name: str, width: int, height: int) -> QaSession:
    """Start a session with a display of `width` x `height` pixels.

    A real desktop uses its smallest display mode that contains this size.
    """
    if sys.platform == "linux":
        from kwin import start_kwin_session

        return start_kwin_session(name, width, height)
    if os.environ.get("STATUS_DISPLAY_QA_DESKTOP") != "1":
        sys.exit(
            "These checks take over the display, the pointer and the keyboard of this computer.\n"
            "Set STATUS_DISPLAY_QA_DESKTOP=1 to run them, and do not use the computer until they end.",
        )
    if sys.platform == "win32":
        from windows import WindowsSession

        return WindowsSession(width, height)
    from macos import MacSession

    return MacSession(width, height)


def smallest_mode(modes: set[tuple[int, int]], width: int, height: int) -> tuple[int, int]:
    fitting = [mode for mode in modes if mode[0] >= width and mode[1] >= height]
    if not fitting:
        raise ScreenUnavailable(f"This computer has no display mode for {width}x{height}")
    return min(fitting, key=lambda mode: (mode[0] * mode[1], mode))


def stop_process(process: subprocess.Popen, *, timeout: float = 5) -> None:
    if process.poll() is None:
        process.terminate()
    try:
        process.wait(timeout=timeout)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()


@cache
def t3_code_home() -> str:
    """Folder of a T3 Code server that only replies, so the T3 Code button shows on each computer."""

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            self.send_response(200)
            self.send_header("Content-Length", "2")
            self.end_headers()
            self.wfile.write(b"{}")

        def log_message(self, *args):
            pass

    server = LocalServer(("127.0.0.1", 0), Handler)
    Thread(target=server.serve_forever, daemon=True).start()
    folder = TemporaryDirectory(prefix="qa-t3-code-", ignore_cleanup_errors=True)
    atexit.register(folder.cleanup)
    state = Path(folder.name) / "userdata" / "server-runtime.json"
    state.parent.mkdir()
    state.write_text(json.dumps({"origin": f"http://127.0.0.1:{server.server_port}"}), encoding="utf-8")
    return folder.name


def start_app(
    binary: Path,
    config: Path | None,
    session: QaSession,
    *,
    env_overrides: dict[str, str] | None = None,
    arguments: tuple[str, ...] = (),
    log: Path | None = None,
) -> subprocess.Popen:
    env = session.session_env()
    env["RUST_LOG"] = "info"
    # Keep the tester's own agent sessions off the screenshots.
    env["CODEX_HOME"] = env["CLAUDE_CONFIG_DIR"] = "/nonexistent"
    env["T3CODE_HOME"] = t3_code_home()
    # Never read or restart the tester's own system. Without files, no system update waits.
    env["STATUS_DISPLAY_SYSTEM_UPDATE_FIXTURE"] = "/nonexistent"
    if env_overrides is not None:
        env.update(env_overrides)
    if sys.platform != "linux" and "XDG_CONFIG_HOME" in env:
        # Only Linux has a variable for the configuration folder.
        env["STATUS_DISPLAY_CONFIG_HOME"] = env.pop("XDG_CONFIG_HOME")
    command = [str(binary), *arguments]
    if config is not None:
        command.extend(("--config", str(config)))
    session.before_app_start()
    with open(log or os.devnull, "wb") as output:
        process = subprocess.Popen(
            command, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=output,
        )
    try:
        session.app_started(process)
    except BaseException:
        stop_process(process)
        raise
    return process
