# Android 0.3.0 test build

This standalone ARM64 app requires Android 11 (API 30) or later and uses the [shared GPUI dashboard](../mobile/dashboard.rs).
It reads phone battery, RAM, storage and uptime locally. It requests no Android
permissions. It has no remote feed, camera sleep, or automatic updater.

## Home screen

Find Server Status Display in the launcher's widget picker. Server overview,
Containers, Coding agents, Services and Fleet and storage show a fixed sample
dashboard with a Demo data label. Tap any card to open the app.

Phone metrics shows the clock and local battery, RAM and storage snapshots.
Android updates the clock directly. The widget requests a refresh every 30
minutes and shows the sample time because Android can defer updates. Tap the
timestamp to refresh or the rest of the card to open the app.

## Build

On Linux x86-64, use JDK 17, Python 3, Rust with the aarch64-linux-android target,
cargo-gc, Android SDK platform 35, Build Tools 35.0.0 and NDK r27d. Set
JAVA_HOME and ANDROID_HOME. Set ANDROID_NDK_HOME for a nonstandard NDK location.

Run these commands in this directory. Keep the locally generated development key
in local/test.p12 private and reuse it for upgrades. Never publish this test key
or use it for production signing.

```sh
./build.sh
adb -s "$ANDROID_SERIAL" install --no-incremental -r target/apk/status-display.apk
```

## Private wallpapers and offscreen test

For local testing on Android 11 or newer, set ANDROID_SERIAL to the target device.
Put four trusted portrait JPEGs with simple ASCII file names in local/portraits/.
The instrumented build allows run-as to populate private storage. The normal
build keeps these files across upgrades and uses a solid background without them.
The test changes the selection to the third image in alphabetical order.

```sh
set -eu
: "${ANDROID_SERIAL:?Select one device}"
pkg=io.github.therealsamyak.serverstatusdisplay
./build.sh --test
adb -s "$ANDROID_SERIAL" install --no-incremental -r target/apk/status-display-test.apk
adb -s "$ANDROID_SERIAL" shell run-as "$pkg" mkdir -p files/portraits
for path in local/portraits/*.jpg; do
    name=${path##*/}
    case "$name" in *[!A-Za-z0-9._-]*) exit 1 ;; esac
    adb -s "$ANDROID_SERIAL" shell -T "run-as $pkg sh -c 'cat > files/portraits/$name'" < "$path"
done
adb -s "$ANDROID_SERIAL" shell am instrument -w "$pkg/$pkg.Offscreen"
```

The test uses an app-owned 810×1755 virtual display and dispatches touch events to
the test Activity. It never targets the primary display. Look for INSTRUMENTATION_CODE: -1.
The dashboard, status-board, status-board-scrolled, gallery, selection,
rotation, back, next, reopened, reopened-gallery, dismissed and widget PNGs are private test artifacts in the
app cache. Widget files are named widget-phone, widget-overview,
widget-containers, widget-agents, widget-services and widget-fleet. Retrieve
them with, for example,
`adb -s "$ANDROID_SERIAL" exec-out run-as "$pkg" cat cache/gallery.png > local/gallery.png`.
Reinstall the normal build afterwards to remove instrumentation and debugging.
