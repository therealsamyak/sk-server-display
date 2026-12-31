#include <KWayland/Client/fakeinput.h>
#include <KWayland/Client/registry.h>
#include <QCoreApplication>
#include <QDBusInterface>
#include <QDBusReply>
#include <QDBusUnixFileDescriptor>
#include <QPointF>
#include <QThread>
#include <libei.h>
#include <linux/input-event-codes.h>
#include <wayland-client.h>

#include <fcntl.h>
#include <poll.h>

#include <cstdio>
#include <cstdlib>
#include <memory>
#include <string_view>

// Turn the wheel at the pointer. GPUI ignores the axis events of FakeInput,
// because they have no wheel steps, so this uses the input emulation of KWin.
static bool scrollWheel(int steps) {
    QDBusInterface kwin(QStringLiteral("org.kde.KWin"), QStringLiteral("/org/kde/KWin/EIS/RemoteDesktop"),
                        QStringLiteral("org.kde.KWin.EIS.RemoteDesktop"));
    constexpr int pointerCapability = 2;
    const QDBusReply<QDBusUnixFileDescriptor> socket = kwin.call(QStringLiteral("connectToEIS"), pointerCapability);
    if (!socket.isValid()) {
        return false;
    }
    std::unique_ptr<ei, decltype(&ei_unref)> client(ei_new_sender(nullptr), ei_unref);
    if (ei_setup_backend_fd(client.get(), fcntl(socket.value().fileDescriptor(), F_DUPFD_CLOEXEC, 0)) != 0) {
        return false;
    }
    pollfd ready{ei_get_fd(client.get()), POLLIN, 0};
    while (poll(&ready, 1, 2000) > 0) {
        ei_dispatch(client.get());
        while (ei_event *next = ei_get_event(client.get())) {
            std::unique_ptr<ei_event, decltype(&ei_event_unref)> event(next, ei_event_unref);
            ei_device *device = ei_event_get_device(next);
            switch (ei_event_get_type(next)) {
            case EI_EVENT_SEAT_ADDED:
                ei_seat_bind_capabilities(ei_event_get_seat(next), EI_DEVICE_CAP_POINTER,
                                          EI_DEVICE_CAP_SCROLL, nullptr);
                break;
            case EI_EVENT_DEVICE_RESUMED:
                if (ei_device_has_capability(device, EI_DEVICE_CAP_SCROLL)) {
                    ei_device_start_emulating(device, 1);
                    ei_device_scroll_discrete(device, 0, 120 * steps);
                    ei_device_frame(device, ei_now(client.get()));
                    ei_device_stop_emulating(device);
                    // The reply shows that KWin has read the steps.
                    auto *ping = ei_new_ping(client.get());
                    ei_ping(ping);
                    ei_ping_unref(ping);
                }
                break;
            case EI_EVENT_PONG:
                return true;
            case EI_EVENT_DISCONNECT:
                return false;
            default:
                break;
            }
        }
    }
    return false;
}

int main(int argc, char **argv) {
    QCoreApplication app(argc, argv);
    if (argc < 2 || argc > 6) {
        return 2;
    }
    const std::string_view action(argv[1]);
    std::unique_ptr<wl_display, decltype(&wl_display_disconnect)> display(
        wl_display_connect(nullptr), wl_display_disconnect);
    if (!display) {
        std::fputs("Could not connect to the QA Wayland display.\n", stderr);
        return 1;
    }

    KWayland::Client::Registry registry;
    registry.create(display.get());
    registry.setup();
    if (wl_display_roundtrip(display.get()) < 0) {
        return 1;
    }
    const auto interface = registry.interface(KWayland::Client::Registry::Interface::FakeInput);
    if (!interface.name) {
        std::fputs("The QA compositor does not provide KWin FakeInput.\n", stderr);
        return 1;
    }

    std::unique_ptr<KWayland::Client::FakeInput> input(
        registry.createFakeInput(interface.name, interface.version));
    input->authenticate(QStringLiteral("Status Display QA"), QStringLiteral("Drive an isolated test window"));
    if (action == "find" && argc == 2) {
        input->requestKeyboardKeyPress(KEY_LEFTCTRL);
        input->requestKeyboardKeyPress(KEY_F);
        input->requestKeyboardKeyRelease(KEY_F);
        input->requestKeyboardKeyRelease(KEY_LEFTCTRL);
    } else if (action == "type" && argc == 3) {
        constexpr unsigned keys[] = {
            KEY_A, KEY_B, KEY_C, KEY_D, KEY_E, KEY_F, KEY_G, KEY_H, KEY_I,
            KEY_J, KEY_K, KEY_L, KEY_M, KEY_N, KEY_O, KEY_P, KEY_Q, KEY_R,
            KEY_S, KEY_T, KEY_U, KEY_V, KEY_W, KEY_X, KEY_Y, KEY_Z,
        };
        for (char ch : std::string_view(argv[2])) {
            if (ch < 'a' || ch > 'z') {
                return 2;
            }
            input->requestKeyboardKeyPress(keys[ch - 'a']);
            input->requestKeyboardKeyRelease(keys[ch - 'a']);
        }
    } else if (action == "key" && argc == 3) {
        const std::string_view name(argv[2]);
        const unsigned key = name == "tab" ? KEY_TAB
            : name == "enter"              ? KEY_ENTER
            : name == "escape"             ? KEY_ESC
                                           : KEY_RESERVED;
        if (key == KEY_RESERVED) {
            return 2;
        }
        input->requestKeyboardKeyPress(key);
        input->requestKeyboardKeyRelease(key);
    } else if ((action == "move" || action == "click") && argc == 4) {
        input->requestPointerMoveAbsolute(QPointF(std::strtol(argv[2], nullptr, 10),
                                                  std::strtol(argv[3], nullptr, 10)));
        if (action == "click") {
            input->requestPointerButtonClick(BTN_LEFT);
        }
    } else if (action == "scroll" && argc == 5) {
        // A positive count scrolls down.
        input->requestPointerMoveAbsolute(QPointF(std::strtol(argv[2], nullptr, 10),
                                                  std::strtol(argv[3], nullptr, 10)));
        if (wl_display_roundtrip(display.get()) < 0
            || !scrollWheel(std::strtol(argv[4], nullptr, 10))) {
            std::fputs("Could not turn the wheel in the QA compositor.\n", stderr);
            return 1;
        }
    } else if (action == "drag" && argc == 6) {
        // KWin releases the button when this process ends, so one call makes the whole drag.
        const QPointF start(std::strtol(argv[2], nullptr, 10), std::strtol(argv[3], nullptr, 10));
        const QPointF end(std::strtol(argv[4], nullptr, 10), std::strtol(argv[5], nullptr, 10));
        input->requestPointerMoveAbsolute(start);
        // The app binds the pointer again when this new input device appears.
        wl_display_roundtrip(display.get());
        QThread::msleep(200);
        input->requestPointerButtonPress(BTN_LEFT);
        for (int step = 1; step <= 10; ++step) {
            input->requestPointerMoveAbsolute(start + (end - start) * step / 10);
            wl_display_roundtrip(display.get());
            QThread::msleep(20);
        }
        input->requestPointerButtonRelease(BTN_LEFT);
    } else if (action == "touch" && argc == 6) {
        // One finger. With the same start and end, this is a tap.
        const QPointF start(std::strtol(argv[2], nullptr, 10), std::strtol(argv[3], nullptr, 10));
        const QPointF end(std::strtol(argv[4], nullptr, 10), std::strtol(argv[5], nullptr, 10));
        wl_display_roundtrip(display.get());
        QThread::msleep(200);
        input->requestTouchDown(0, start);
        input->requestTouchFrame();
        for (int step = 1; step <= 10 && start != end; ++step) {
            input->requestTouchMotion(0, start + (end - start) * step / 10);
            input->requestTouchFrame();
            wl_display_roundtrip(display.get());
            QThread::msleep(20);
        }
        // A finger that rests before it lifts leaves no momentum.
        QThread::msleep(100);
        input->requestTouchUp(0);
        input->requestTouchFrame();
    } else {
        return 2;
    }
    return wl_display_roundtrip(display.get()) < 0 ? 1 : 0;
}
