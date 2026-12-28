# Desktop development

Cargo builds one GPUI application. The entry point in `src/main.rs` handles platform startup. `src/app.rs` parses arguments, loads the profile and starts GPUI.

- `src/dashboard/` owns the root view, cached feed panels and windows.
- `src/metrics/` collects readings and schedules polls.
- `src/platform/` integrates with displays, power management, cameras and app updates.
- `src/profile/` imports and exports portable profiles.
- `src/wallpaper/` loads artwork and manages presets, slideshows and the picker.

## Checks

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

The [Kani proofs](../proofs/README.md) compile selected modules separately to avoid pulling GPUI into the verifier.

## Benchmarks

The Rust benchmark in `bench/` times the entire application. The build command uses an isolated target directory, touches the dashboard view for the second build and writes build-results.json plus the release executable. It runs Cargo offline, so build once with network access to populate the dependency cache. Install `strip` for the binary size comparison.

```sh
out=$(mktemp -d)
cargo bench --locked --bench display -- build --out "$out"
cargo bench --locked --bench display -- run --config config.example.toml \
  --app current="$out/target/release/server-status-display" --out "$out"
```

The runtime command needs Linux, a desktop session with KWin Wayland, D-Bus and access to `/proc`. Spectacle captures a screenshot when available. Repeat `--app label=path` to compare builds on the same machine. The report in `run-results.json` includes startup milestones and steady-state CPU, GPU and memory samples. GPU measurements depend on driver support for DRM counters.

## Desktop UI checks

The separate Python driver uses synthetic profiles, a virtual KWin display and a small C++ input helper. It needs Python 3.12+, Qt 6, KWayland, libei, Wayland client headers, pkg-config, a C++ compiler, Spectacle, ImageMagick and Tesseract. Camera checks use fixtures available only in debug builds.

```sh
cargo build --locked
python3 tests/qa/dashboard.py --app target/debug/server-status-display
```

Pass `--out` with a new directory to keep screenshots.

## Forks

The app checks this repository for updates. To publish your own builds, change the two release URLs in `src/platform/release.rs` and the bundle identifier in `assets/macos/Info.plist`.
