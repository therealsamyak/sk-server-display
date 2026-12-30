# Development

This is one Rust app that uses GPUI. On Linux, first install the [Zed build dependencies](https://zed.dev/docs/development/linux).

| Path | Content |
| --- | --- |
| `src/config.rs`, `src/config/` | The tables of `config.toml`, their checks, loading and saving |
| `src/dashboard/` | Views, cards and windows |
| `src/metrics/` | Data sources and polling |
| `src/platform/` | Displays, power, cameras and updates |
| `src/profile/` | Profile import and export |
| `src/wallpaper/` | Presets, slideshows and the picker |

## Checks

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

The UI checks run in a virtual KWin display. They need Python 3.12, Qt 6, KWayland, libei, Wayland headers, pkg-config, a C++ compiler, Spectacle, `kscreen-doctor`, ImageMagick, Tesseract, and PyGObject for the system Python.

```sh
cargo build --locked
python3 tests/qa/dashboard.py --app target/debug/server-status-display
python3 tests/qa/config_edits.py --app target/debug/server-status-display --out /tmp/config-edits
python3 tests/qa/camera_sleep.py --app target/debug/server-status-display
python3 tests/qa/screen_sizes.py --app target/debug/server-status-display --out /tmp/screen-sizes
python3 tests/qa/system_update.py --app target/debug/server-status-display --out /tmp/system-update
```

The release workflow also runs the [Kani proofs](../proofs/README.md).

## Benchmark

Build once with network access first. The runtime part needs KWin Wayland.

```sh
out=$(mktemp -d)
cargo bench --locked --bench display -- build --out "$out"
cargo bench --locked --bench display -- run --config config.example.toml \
  --app current="$out/target/release/server-status-display" --out "$out"
```

## Forks

To publish your own builds, change the release URLs in `src/platform/release.rs` and the bundle identifier in `assets/macos/Info.plist`.
