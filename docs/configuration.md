# Configuration

[config.example.toml](../config.example.toml) lists every key. This page has the facts that it does not show. To start, follow the [setup steps](setup.md).

## Scrutiny

- `glances_url` adds used space. It is the Glances URL of the computer with the disks.
- Glances must list a file system on the disk's own device, such as `/dev/sda1`. If not, the card shows only the capacity.
- Glances in a container sees only mounted file systems. Mount one read-only folder from each disk.
- `[[scrutiny.raid]]` joins the disks of one array. `level` is 0, 1, 4, 5, 6 or 10.

## AI Usage

Without a table, the app reads `~/.codex` and `~/.claude/projects`, or `CODEX_HOME` and `CLAUDE_CONFIG_DIR`. Antigravity usage needs one of the tables. Use one table at most. Ranges are calendar days that end today. The card stays hidden until there is usage to show.

Both tables need HTTPS, or HTTP over loopback or Tailscale. `allow_http = true` permits other HTTP, which sends tokens unencrypted.

### `usage_t3`

This table adds up the usage of 1 to 8 T3 Code servers. `time_zone` is an IANA name. Pair each server once:

1. On the server, run `t3 auth pairing create --scope diagnostics:read --ttl 5m --label "Server Status Display" --json`. The code is `credential` in the output.
2. On the display, run `server-status-display --pair-t3-usage 1`. The number is the position in `servers`. Send the code on standard input, not as an argument.
3. Run `server-status-display --check-t3-usage` to test all ranges.

### `usage_proxy`

The app sends GET to `url` each minute, with the token from the variable that `token_env` names. It adds `?range=24h`, `?range=30d` or `?range=90d`. No query means 7 days.

```json
{
  "start_date": "2026-12-19",
  "days": [10, 20, 30, 40, 50, 60, 70],
  "providers": {
    "codex": [4, 8, 12, 16, 20, 24, 28],
    "claude": [3, 6, 9, 12, 15, 18, 21],
    "antigravity": [2, 4, 6, 8, 10, 12, 14]
  },
  "tokens": { "input": 40, "cache_read": 200, "cache_write": 10, "output": 30 }
}
```

- `days` has one total for each day, oldest first, ending today. The arrays in `providers` have the same length.
- For `24h`, replace `start_date` with `start_time`: midnight today in RFC 3339 with an offset. `days` then has one total for each hour so far.
- `providers`, each array in it and `tokens` are optional. The card shows `antigravity` as **Gemini**, and tokens without a provider as **Other**. `input` leaves out cached tokens. The response limit is 16 KB.

## State file

The app saves in-app choices in `status-display-state.toml`, next to `config.toml`. Quit the app before you edit it. Write only the keys you need.

```toml
usage_range = "7d" # "24h", "7d", "30d" or "90d"
keep_awake = false
hide_app_icon = false # macOS and Windows
release_candidates = false # Also offer release candidates as updates

[presence] # Camera sleep
enabled = false
absence_timeout_seconds = 300 # 10 to 86400
# active_hours = { enabled = true, start = "08:00", end = "22:00" } # Local time

[[imports]]
id = 1
name = "Lake"
path = "images/lake.jpg" # Absolute, or relative to this file
placement = "split" # "bottom", "left", "right" or "split"
appearance = "glass" # "glass" or "opaque"

[[settings.slideshows]]
name = "Night"
styles = [1, "yolanda-kokomi"] # Import IDs and preset IDs
interval_minutes = 30

[playback]
mode = "slideshow"
selection = { custom = "Night" } # Or "all" or "favorites"
```

For one wallpaper, use `mode = "fixed"` and an ID as the `selection`.

## Sleep

With camera detection on, the screen turns off when the camera sees no person for the set time, and on when a person returns. The computer stays awake. `keep_awake` then has no effect. Frames stay on the device.

- **Active hours** keep the screen on for part of each day, with the camera off. The camera starts at the end time and turns the screen on and off until the next start. An end before the start is on the next day. Opening **Settings** > **Advanced** starts the camera for the camera check.
- Only one display can be connected.
- Linux needs KDE Plasma on Wayland, GNOME or X11, and read and write access to the camera device.
- Windows and macOS need camera permission in the system settings.
- While a person is in view, the computer does not lock itself for inactivity.
- On Windows laptops, the computer must be plugged in. The screen also turns on and off while the computer is locked.
- The app cannot unlock a computer. By default, Windows laptops can lock some time after the screen turns off. To return to the dashboard without signing in, turn on **Settings** > **Advanced** > **Stay signed in**. Anyone the camera sees can then use the computer. To lock it, press **Windows** + **L**. Closing the lid does not lock it while the camera has the screen off.

## Command line

Run `--help` for all options. Release files have longer names, such as `server-status-display-linux-x86_64`. In PowerShell, add `| Out-Host` to wait for the output.

- `--config <file>` uses another configuration.
- `--display <last|auto|primary|number>` selects the display. `--windowed` starts in a window.
- `--export-profile <folder>` and `--import-profile <folder>` move a setup to another device, without credentials or `[usage_t3]`.
