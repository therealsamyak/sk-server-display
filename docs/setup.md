# Setup

## 1. Copy the configuration

Copy [config.example.toml](../config.example.toml) to the path below. For a LAN without Tailscale, copy [config.lan.example.toml](../config.lan.example.toml).

| OS | Path |
| --- | --- |
| Windows | `%APPDATA%\server-status-display\config.toml` |
| macOS | `~/Library/Application Support/server-status-display/config.toml` |
| Linux | `~/.config/server-status-display/config.toml`, or under `$XDG_CONFIG_HOME` |

## 2. Turn on cards

Uncomment the tables for the cards that the user wants, and replace the example values. Put keys without a table above the first table. The app rejects unknown keys. If the user has a `status-display-state.toml` from an older version, first follow the [migration guide](migration.md).

| Table | Card | Needs |
| --- | --- | --- |
| `[[host]]`, `source = "local"` | This computer | Nothing |
| `[[host]]`, `source = "glances"` | Another computer | Glances v4 or v5: `glances -w`, port 61208 |
| `[[host]]`, `source = "tailscale"` | Online status only | The device name in Tailscale |
| `[tailscale]` | **Tailnet** | `show_devices = true` |
| `[uptime_kuma]` | **Services** | A public status page. `status_page` is its slug. Each group of the page is one service, which is down while one of its monitors is down. |
| `[scrutiny]` | **Disks** | Scrutiny |
| None, `[ai_usage.t3]` or `[ai_usage.proxy]` | **AI Usage** | See [AI Usage](configuration.md#ai-usage) |

- Glances, Uptime Kuma and Scrutiny must answer without a sign-in. Keep them on a private network.
- HTTPS needs a certificate from a public authority. For a private certificate, use HTTP.
- `direct_metrics_http = true` skips proxies and rejects redirects for these three services.
- `fallback_device` shows the Tailscale status when Glances does not answer.
- `show_btop` adds a process view to a Glances card. This computer has it by default.
- `host = []` shows no computer, and `enabled = false` in `[ai_usage]` hides **AI Usage**.

## 3. Choose a usage source

- **This computer:** add nothing.
- **Several T3 Code servers:** add [`[ai_usage.t3]`](configuration.md#ai_usaget3) and pair each server.
- **Your own endpoint:** add [`[ai_usage.proxy]`](configuration.md#ai_usageproxy).

## 4. Choose wallpapers

Add each image as a `[[wallpapers.images]]` block, and select it with `show` in `[wallpapers]`. For a slideshow, use `play`. You can also select **Settings** > **Wallpapers** > **Import image** in the app.

Presets contain no images. Save each image in the `presets` folder of `[wallpapers]` under its ID from [WALLPAPERS.md](../WALLPAPERS.md), such as `yolanda-kokomi.png`. An image of your own with a preset ID gets that preset's layout and colors.

## 5. Check the result

1. Run `server-status-display --check-config`. It prints the line and key of each problem.
2. Start the app. An open app applies each save by itself. A card that fails shows the reason.
3. If you use T3 Code, run `server-status-display --check-t3-usage`.
4. To start with the computer, add the app to the autostart settings of the OS. See [System updates](system-updates.md#start-the-dashboard-after-a-restart).
