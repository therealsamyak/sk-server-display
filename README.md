# SK Status Display

A fullscreen dashboard for the clock, system metrics, and service status.

[Screenshots](assets/screenshots/)

## Quick start

1. Download the build for your device from [GitHub Releases](https://github.com/therealsamyak/sk-server-display/releases) and open it. The dashboard starts with the clock and a local device card.
2. Copy [config.example.toml](config.example.toml) to the path below for your OS. Create the folder if needed, then edit the file.
3. Press **R** in the app to load your settings.

| OS | Configuration path |
| --- | --- |
| Windows | `%APPDATA%\server-status-display\config.toml` |
| macOS | `~/Library/Application Support/server-status-display/config.toml` |
| Linux | `~/.config/server-status-display/config.toml` |

See the [configuration reference](docs/configuration.md) for all settings and the [LAN example](config.lan.example.toml) for a LAN-only setup. Select **Settings** in the app to change the background. Select **Settings** > **Advanced** to let a camera [sleep the display](docs/configuration.md#sleep) when no one is around, or to [hide the app icon](docs/configuration.md#app-icon).

## Desktop controls

Tap the top-right edge or move the pointer there to reveal the toolbar. Expand a local or remote host card and select **btop** to see CPU, memory, network and processes. Remote hosts need [Glances and `show_btop`](docs/configuration.md#hostfallback_device-and-hostshow_btop).

Use **Refresh** (R), the display selector (D), **Windowed** or **Fullscreen** (F11), and **Quit** (Ctrl+Q or Command+Q). Press **Esc** to dismiss the current overlay or expanded cards. Dialogs have their own close buttons.

## Coding agent usage

The **Usage** card shows today's Codex and Claude Code tokens with a small graph of the last seven days. Select the card, press **U** or use **Usage** in the toolbar to expand it. The expanded card shows the weekly total, each provider's share, daily lines and token types. Point at or tap the chart to see one day. The card stays hidden until this computer has usage or a proxy is configured.

The app reads local JSONL records every minute from `~/.codex/sessions` and `~/.claude/projects`. It respects `CODEX_HOME` and `CLAUDE_CONFIG_DIR`. T3 Code can stay closed. Totals stay in memory. Counts include cached tokens and archived Codex rollouts in `~/.codex/archived_sessions`. They describe recorded activity on this device, not an account quota or bill.

With a [usage proxy configured](docs/configuration.md#usage_proxy), the card shows the proxy's totals while the proxy answers. Switch between **Local** and **Proxy** in the expanded card. The two are never added together, because the same request can appear in both.

For older Codex forks, the app compares the opening token records with the parent session to avoid counting copied history twice. If the parent is missing, **Partial data** means the totals may include copied tokens.

## Build from source

Run `cargo run --release --locked`. On Linux, install the system libraries from the [Zed build guide](https://zed.dev/docs/development/linux) first.

See the [development guide](docs/development.md) for tests, Kani proofs, desktop UI checks and Cargo benchmarks.

[License](LICENSE.md) · [Wallpaper credits](WALLPAPERS.md) · [Model credits](assets/models/README.md)
