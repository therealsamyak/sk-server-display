# Development

This is one Rust app that uses GPUI. It builds on Linux, Windows and macOS.

Before you build, install the tools for your platform:

- Linux: the [Zed build dependencies](https://zed.dev/docs/development/linux).
- Windows: the Visual Studio C++ build tools. On ARM64, also add the Clang component and put its `bin` folder on `PATH`.
- macOS: the Xcode command line tools.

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

Each pull request to `main` runs these commands on Linux x86_64 and ARM64, Windows x86_64 and ARM64, and macOS Apple Silicon.

The UI checks run only on Linux, in a virtual KWin display. They need Python 3.12, Qt 6, KWayland, libei, Wayland headers, pkg-config, a C++ compiler, Spectacle, `kscreen-doctor`, ImageMagick, Tesseract, and PyGObject for the system Python.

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

The benchmark runs on Linux, Windows and macOS. Build once with network access first. On Windows, run these commands in Git Bash.

```sh
out=$(mktemp -d)
cargo bench --locked --bench display -- build --out "$out"
cp config.example.toml "$out/config.toml"
cargo bench --locked --bench display -- run --config "$out/config.toml" \
  --app current="$out/target/release/server-status-display" --out "$out"
```

The `run` command shows the app in one of two places:

- Linux uses a nested KWin Wayland session, so it needs KWin. Set its size with `--width` and `--height`.
- Windows and macOS have no nested compositor, so the app fills the primary display. Keep the desktop unlocked and do not use it during a run.

Each platform writes the same result fields from its own system interfaces.

| Field | Linux | Windows | macOS |
| --- | --- | --- | --- |
| `cpu_percent` | `/proc` | Process times | `proc_pid_rusage` |
| `child_cpu_percent` | Reaped children | All children, in a job object | Reaped children |
| `gpu_percent` | DRM `fdinfo` | GPU Engine performance counters | I/O Registry |
| `rss_mib_mean`, `rss_mib_max` | Resident set | Working set | Resident size |
| `footprint_mib_mean` | Proportional set size | Private working set | Physical footprint |

The systems count memory differently. Compare builds on one platform, not one platform with another.

For the screenshot, macOS needs the Screen Recording permission for your terminal.

## Forks

To publish your own builds, change the release URLs in `src/platform/release.rs` and the bundle identifier in `assets/macos/Info.plist`.
