# Benchmarks and UI testing

Run these commands from the repository root on Linux.

## Performance benchmarks

Requires Rust, `strip`, `uv`, `kwin_wayland`, `dbus-daemon`, and `spectacle`. Run `cargo fetch --locked` first to cache dependencies.

```sh
out=$(mktemp -d)
uv run bench/status_display_bench.py build --out "$out"
uv run bench/status_display_bench.py run --config config.example.toml --out "$out" \
  --app "current=$out/target/release/server-status-display"
```

Results go to `build-results.json` and `run-results.json` in the output directory. Repeat `--app LABEL=BINARY` to compare builds. Keep screenshots from private configs out of Git.

## Programmatic UI testing

The runner drives the Linux app. It checks config reload, the retry button when sleep prevention fails, and the Sleep settings on the Advanced page without a camera and with fixture cameras. It also checks the tray icon, the away screen on one and two displays, and Lock when I return. Debug builds read fake camera names from `STATUS_DISPLAY_CAMERA_FIXTURE`, separated by commas. Fixture cameras never open. In debug builds, `STATUS_DISPLAY_PRESENCE_SCENE` names a file: camera detection reads the person fixture image while the file contains `person`, and the empty room image otherwise.

The away screen checks run a fake tray host on the nested session bus and a fake logind on a private system bus. Lock requests never reach the session of the computer that runs the tests.

Also requires `tesseract`, ImageMagick (`magick`), `pkg-config`, a C++ compiler, and the Qt 6, KWayland, and Wayland client development libraries.

```sh
cargo build --locked
uv run bench/status_display_qa.py --app target/debug/server-status-display
```

Pass `--out <new-directory>` to save screenshots.
