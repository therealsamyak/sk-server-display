# Server Status Display

A fullscreen dashboard for the clock, system metrics, and service status.

[Screenshots](assets/screenshots/)

## Quick start

1. Download the build for your device from [GitHub Releases](https://github.com/therealsamyak/sk-server-display/releases) and open it. The dashboard starts with the clock and a local device card. Each download is the program itself, with no installer:
   - **Linux:** run `chmod +x <file>`, then `./<file>`. You need glibc 2.39 or later, as in Ubuntu 24.04.
   - **macOS (Apple silicon only):** run `chmod +x <file>`, then `./<file>`. The app is not notarized. If macOS blocks it, select **Open Anyway** under **System Settings** > **Privacy & Security**.
   - **Windows:** open the `.exe` file. The app is not signed. If SmartScreen blocks it, select **More info** > **Run anyway**.
2. Copy [config.example.toml](config.example.toml) to the path below for your OS. Create the folder if needed, then edit the file.
3. Press **R** in the app to load your settings.

| OS | Configuration path |
| --- | --- |
| Windows | `%APPDATA%\server-status-display\config.toml` |
| macOS | `~/Library/Application Support/server-status-display/config.toml` |
| Linux | `~/.config/server-status-display/config.toml` |

To connect your own devices, services and coding agents, follow the [setup guide](docs/setup.md). See the [configuration reference](docs/configuration.md) for all settings and the [LAN example](config.lan.example.toml) for a LAN-only setup. Select **Settings** in the app to change the background. Select **Settings** > **Advanced** to let a camera [sleep the display](docs/configuration.md#sleep) when no one is around, or to [hide the app icon](docs/configuration.md#app-icon).

## Desktop controls

Tap the top-right edge or move the pointer there to reveal the toolbar. Expand a local or remote host card and select **btop** to see CPU, memory, network and processes. Remote hosts need [Glances and `show_btop`](docs/configuration.md#hostfallback_device-and-hostshow_btop).

Use **Refresh** (R), the display selector (D), **Windowed** or **Fullscreen** (F11), and **Quit** (Ctrl+Q or Command+Q). Press **Esc** to dismiss the current overlay or expanded cards. Dialogs have their own close buttons.

## Coding agent usage

The **AI Usage** card shows a token total and graph for the last seven days by default. Select the card or press **U** to choose **Past 24h**, **7 days**, **30 days** or **90 days**. **Past 24h** shows today by hour, starting at midnight. The other ranges count full calendar days, including today. The compact card uses the same range, even after you restart the app. The expanded card shows provider shares and token types. Point at or tap the graph to inspect an hour or day. The card stays hidden until this computer has usage or a proxy is configured.

In local mode, the app reads JSONL records every minute from `~/.codex/sessions` and `~/.claude/projects`. It respects `CODEX_HOME` and `CLAUDE_CONFIG_DIR`. T3 Code can stay closed. Totals stay in memory. Counts include cached tokens and archived Codex rollouts in `~/.codex/archived_sessions`. They describe recorded activity on this device, not an account quota or bill.

By default, AI Usage reads local sessions only. Configure [T3 Usage](docs/configuration.md#t3-usage) to pool your T3 Code environments, or a [usage proxy](docs/configuration.md#usage_proxy) to read its totals. If the proxy is unavailable, the card shows the error without switching to local sessions.

For older Codex forks, the app compares the opening token records with the parent session to avoid counting copied history twice. If the parent is missing, the totals may include copied tokens. The app shows “Some local session records could not be verified.”

## Build from source

Run `cargo run --release --locked`. On Linux, install the system libraries from the [Zed build guide](https://zed.dev/docs/development/linux) first.

See the [development guide](docs/development.md) for tests, Kani proofs, desktop UI checks and Cargo benchmarks.

[License](LICENSE.md) · [Wallpaper credits](WALLPAPERS.md) · [Model credits](assets/models/README.md)
