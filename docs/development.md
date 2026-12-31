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

Clippy also runs strict rules against the usual faults of generated code: matches must name each variant of an enum, functions have limits for length, nesting and complexity, and hidden errors, stubs and silent exceptions fail. The rules are in `[lints]` in `Cargo.toml`, with their limits in `clippy.toml`. If a rule is wrong for one line, use `#[expect(clippy::rule, reason = "...")]` there.

GitHub Actions runs no checks. Its only workflow builds and publishes a release, so run the checks on your own computer before you merge. Before a release, also run these commands:

```sh
cargo fmt --manifest-path proofs/Cargo.toml -- --check
sha256sum --check assets/models/SHA256SUMS
cargo test --locked -p nokhwa-bindings-linux --lib # Linux only
```

Then run the [Kani proofs](../proofs/README.md).

### Desktop checks

The desktop checks in `tests/qa` start a debug build, send real input, and read the screen.

```sh
cargo build --locked
python3 tests/qa/run.py --app target/debug/server-status-display --out /tmp/desktop-checks
```

To run only some of them, add their names, such as `dashboard services`. All systems need Python 3.12, ImageMagick 7 and Tesseract 5. Text recognition gives the expected results with the `eng` model of [`tessdata` 4.1.0](https://github.com/tesseract-ocr/tessdata/releases/tag/4.1.0). If your package has another one, put that file in a folder and set `TESSDATA_PREFIX` to it. Each system also has its own needs:

| System | Display | Needs |
| --- | --- | --- |
| Linux | A virtual KWin display, so your desktop stays free | KWin 6, Spectacle, `kscreen-doctor`, Qt 6, KWayland, libei, Wayland headers, pkg-config, a C++ compiler, and PyGObject for the system Python |
| Windows | Your real display | An administrator terminal, a scale of 100 %, and the UTC time zone |
| macOS | Your real display | The Accessibility and Screen Recording permissions for your terminal |

On Windows and macOS, the checks change the display mode and control the pointer and the keyboard. First set `STATUS_DISPLAY_QA_DESKTOP=1`. Do not use the computer until they end.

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

## Platform differences

Each feature must work on Linux, Windows and macOS with the native interface of the system. These are the only differences, because a system gives apps no way to do more:

| Feature | Difference | Reason |
| --- | --- | --- |
| `hide_app_icon` | No effect on Linux | The fullscreen dashboard has no taskbar entry there. Wayland gives a normal window no control over its entry. |
| Fullscreen while `hide_app_icon` is on | On macOS, another app that you open shows in front of the dashboard | macOS gives native fullscreen only to an app with a Dock icon, so the dashboard uses a borderless window. |
| `stay_signed_in` | No effect on macOS | Only the user can change when macOS locks. |
| Restart for a system update | macOS opens its update screen instead | macOS lets no app start the restart for an update. |
| Checks with touch input | Only on Linux | KWin takes test touches in the virtual display. The other systems use mouse drags. |
| Virtual display for checks and the benchmark | Only on Linux | Windows and macOS have no nested desktop, so they use the real display. |

If you add another difference, add it here with its reason.

## Release versions

Use dot-separated prerelease numbers for new release lines, such as `0.4.0-rc.1` through `0.4.0-rc.10`. Standard SemVer tools compare dot-separated numeric identifiers numerically, while unseparated labels such as `rc10` sort below `rc9` in strict SemVer.

The in-app updater also compares numeric runs inside prerelease identifiers numerically, so transitions such as `0.4.0-rc9` to `0.4.0-rc10`, `0.4.0-rc9` to `0.4.0-rc.10`, and `0.4.0-beta9` to `0.4.0-beta10` all upgrade automatically.

## Forks

To publish your own builds, change the release URLs in `src/platform/release.rs` and the bundle identifier in `assets/macos/Info.plist`.
