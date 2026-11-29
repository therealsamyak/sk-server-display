"""Fake D-Bus services for the away screen and tray QA.

A StatusNotifierWatcher on the nested session bus stands in for a desktop
tray. A logind session on a private system bus records lock requests, so the
QA never locks the real session of the computer that runs it.
"""

import asyncio
import subprocess
import threading
from dataclasses import dataclass, field

from dbus_next import BusType, Message, MessageType, Variant
from dbus_next.aio import MessageBus
from dbus_next.service import PropertyAccess, ServiceInterface, dbus_property, method, signal


class FakeTrayWatcher(ServiceInterface):
    def __init__(self, items: list[str]) -> None:
        super().__init__("org.kde.StatusNotifierWatcher")
        self.items = items

    @method()
    def RegisterStatusNotifierItem(self, service: "s"):  # noqa: F821
        self.items.append(service)
        self.StatusNotifierItemRegistered(service)

    @method()
    def RegisterStatusNotifierHost(self, service: "s"):  # noqa: F821
        pass

    @signal()
    def StatusNotifierItemRegistered(self, service: "s") -> "s":  # noqa: F821
        return service

    @dbus_property(access=PropertyAccess.READ)
    def RegisteredStatusNotifierItems(self) -> "as":  # noqa: F821
        return list(self.items)

    @dbus_property(access=PropertyAccess.READ)
    def IsStatusNotifierHostRegistered(self) -> "b":  # noqa: F821
        return True

    @dbus_property(access=PropertyAccess.READ)
    def ProtocolVersion(self) -> "i":  # noqa: F821
        return 0


class FakeLoginSession(ServiceInterface):
    def __init__(self, locks: list[str]) -> None:
        super().__init__("org.freedesktop.login1.Session")
        self.locks = locks

    @method()
    def Lock(self):
        self.locks.append("lock")

    @dbus_property(access=PropertyAccess.READ)
    def LockedHint(self) -> "b":  # noqa: F821
        return bool(self.locks)


@dataclass
class FakeDesktopBus:
    """Fake tray and logind services, served from a background thread."""

    session_address: str
    system: subprocess.Popen
    system_address: str
    tray_items: list[str] = field(default_factory=list)
    locks: list[str] = field(default_factory=list)
    loop: asyncio.AbstractEventLoop = field(default_factory=asyncio.new_event_loop)
    session_bus: MessageBus | None = None

    def start(self) -> None:
        ready = threading.Event()

        async def serve() -> None:
            self.session_bus = await MessageBus(bus_address=self.session_address).connect()
            self.session_bus.export("/StatusNotifierWatcher", FakeTrayWatcher(self.tray_items))
            await self.session_bus.request_name("org.kde.StatusNotifierWatcher")
            system_bus = await MessageBus(bus_address=self.system_address).connect()
            system_bus.export(
                "/org/freedesktop/login1/session/auto", FakeLoginSession(self.locks),
            )
            await system_bus.request_name("org.freedesktop.login1")
            ready.set()

        def run() -> None:
            asyncio.set_event_loop(self.loop)
            self.loop.create_task(serve())
            self.loop.run_forever()

        threading.Thread(target=run, daemon=True).start()
        if not ready.wait(10):
            raise RuntimeError("The fake desktop services did not start")

    def call_tray_menu(self, label: str) -> None:
        """Clicks a tray menu entry the way a desktop tray host does."""
        asyncio.run_coroutine_threadsafe(self._click_menu(label), self.loop).result(10)

    async def _click_menu(self, label: str) -> None:
        assert self.session_bus is not None
        service = self.tray_items[-1]
        reply = await self.session_bus.call(Message(
            destination=service, path="/MenuBar", interface="com.canonical.dbusmenu",
            member="GetLayout", signature="iias", body=[0, -1, []],
        ))
        if reply.message_type != MessageType.METHOD_RETURN:
            raise RuntimeError(f"GetLayout failed: {reply.body}")
        _, (_, _, children) = reply.body
        for child in children:
            item_id, properties, _ = child.value
            if properties.get("label") and properties["label"].value == label:
                reply = await self.session_bus.call(Message(
                    destination=service, path="/MenuBar", interface="com.canonical.dbusmenu",
                    member="Event", signature="isvu",
                    body=[item_id, "clicked", Variant("i", 0), 0],
                ))
                if reply.message_type != MessageType.METHOD_RETURN:
                    raise RuntimeError(f"Event failed: {reply.body}")
                return
        raise RuntimeError(f"The tray menu has no {label!r} entry")

    def stop(self) -> None:
        self.loop.call_soon_threadsafe(self.loop.stop)
        self.system.terminate()
        self.system.wait(timeout=10)


def start_fake_desktop_bus(session_address: str) -> FakeDesktopBus:
    system = subprocess.Popen(
        ["dbus-daemon", "--session", "--nofork", "--print-address=1"],
        stdout=subprocess.PIPE,
        text=True,
    )
    assert system.stdout is not None
    bus = FakeDesktopBus(session_address, system, system.stdout.readline().strip())
    bus.start()
    return bus
