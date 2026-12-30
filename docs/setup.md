# Setup

## 1. Copy the configuration

Copy [config.example.toml](../config.example.toml) to the path below. For a LAN without Tailscale, copy [config.lan.example.toml](../config.lan.example.toml).

| OS | Path |
| --- | --- |
| Windows | `%APPDATA%\server-status-display\config.toml` |
| macOS | `~/Library/Application Support/server-status-display/config.toml` |
| Linux | `~/.config/server-status-display/config.toml`, or under `$XDG_CONFIG_HOME` |

## 2. Turn on cards

Uncomment the tables for the cards that the user wants, and replace the example values. Put top-level keys above the first table. The app rejects unknown keys.

| Table | Card | Needs |
| --- | --- | --- |
| `[[host]]`, `source = "local"` | This computer | Nothing |
| `[[host]]`, `source = "glances"` | Another computer | Glances v4 or v5: `glances -w`, port 61208 |
| `[[host]]`, `source = "tailscale"` | Online status only | The device name in Tailscale |
| `[tailscale]` | **Tailnet** | `show_devices = true` |
| `[uptime_kuma]` | **Services** | A public status page. `status_page` is its slug. |
| `[scrutiny]` | **Disks** | Scrutiny |
| None, `[usage_t3]` or `[usage_proxy]` | **AI Usage** | See [AI Usage](configuration.md#ai-usage) |

- Glances, Uptime Kuma and Scrutiny must answer without a sign-in. Keep them on a private network.
- HTTPS needs a certificate from a public authority. For a private certificate, use HTTP.
- `direct_metrics_http = true` skips proxies and rejects redirects for these three services.
- `fallback_device` shows the Tailscale status when Glances does not answer.
- `show_btop` adds a process view to a Glances card.

## 3. Choose a usage source

- **This computer:** add nothing.
- **Several T3 Code servers:** add [`[usage_t3]`](configuration.md#usage_t3) and pair each server.
- **Your own endpoint:** add [`[usage_proxy]`](configuration.md#usage_proxy).

## 4. Choose wallpapers

To add your own image, select **Settings** > **Wallpapers** > **Import image** in the app. An agent can edit the [state file](configuration.md#state-file) instead.

Presets contain no images. Save each image in the `preset_wallpapers` folder under its ID from [WALLPAPERS.md](../WALLPAPERS.md), such as `yolanda-kokomi.png`. An image of your own with a preset ID gets that preset's layout and colors.

## 5. Check the result

1. Start the app, or press **R** in the open app. A card that fails shows the reason.
2. If you use T3 Code, run `server-status-display --check-t3-usage`.
3. To start with the computer, add the app to the autostart settings of the OS. See [System updates](system-updates.md#start-the-dashboard-after-a-restart).
