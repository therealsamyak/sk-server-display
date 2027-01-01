# Configuration

All settings are in one file, `config.toml`. [config.example.toml](../config.example.toml) lists every key. This page has the facts that it does not show. To start, follow the [setup steps](setup.md). To change from 0.2 or an early 0.3 version, follow the [migration guide](migration.md).

```toml
clock_format = "24h"

[window]
display = "primary"

[[host]]
name = "This machine"
source = "local"

[[host]]
name = "Office server"
source = "glances"
url = "http://office.example.com:61208"

[camera_sleep]
enabled = true
active_hours = { start = "08:00", end = "22:00" }

[wallpapers]
play = "Night"

[[wallpapers.images]]
id = "lake"
path = "images/lake.jpg"

[[wallpapers.slideshows]]
name = "Night"
items = ["lake", "yolanda-kokomi"]
```

- Every key and table is optional. What you leave out keeps its default, and a card without a table stays hidden.
- The same file works on Windows, macOS and Linux. A key that a system does not need has no effect there.
- An unknown key or a wrong value is an error. `server-status-display --check-config` prints the line, column and key of each problem, and exits with 0 or 2.
- Relative paths start at the folder of the file.
- Put no tokens or passwords in the file.

## Changes from the app

**Settings**, **Stay awake** and the AI Usage range save each choice in the same file. The app writes only that key, in the newest version of the file, and keeps your comments and order. If the file has an error, the app changes nothing and shows the error.

**F11** and the display button change only the current run.

## Changes in the file

The open app looks at the file and the `presets` folder about once per second. It applies each save and each new preset image without a restart. Every key applies this way. Only the cards that you change start again.

- If the file has a mistake or is missing, the app keeps the last settings. A notice on the dashboard shows the line, the key and what is allowed, until the file is right. The log lists all mistakes.
- `--display` and `--windowed` win over `[window]` until you close the app.
- **Reload** in **Settings** starts the dashboard again. **R** only reads the file and all cards again. Close and start the app after you change an environment variable, such as the one that `token_env` names.

## Cards

- `host = []` shows no computer. Without `host`, the app shows this one.
- `[ai_usage]` with `enabled = false` hides the AI Usage card and stops all its reads.
- The **T3 Code** button needs a running T3 Code server, or the desktop app and the `t3` command. `[t3_code]` with `enabled = false` hides it.
- `[updates]` with `check = false` stops the checks for new versions of this app and hides the version button. With `system = false`, the dashboard does not check for [updates of the operating system](system-updates.md).

## Uptime Kuma

`poll_interval_seconds` is the time between two reads of the status page, from 10 to 86400. The default is 30. If your monitors check less often than once a minute, use their interval. A larger value shows an outage later.

The card becomes stale after 3 intervals without an answer, and offline after 15.

## Scrutiny

- `glances_url` adds used space. It is the Glances URL of the computer with the disks.
- Glances must list a file system on the disk's own device, such as `/dev/sda1`. If not, the card shows only the capacity.
- Glances in a container sees only mounted file systems. Mount one read-only folder from each disk.
- `[[scrutiny.raid]]` joins the disks of one array. `level` is 0, 1, 4, 5, 6 or 10.

## AI Usage

Without `[ai_usage.t3]` or `[ai_usage.proxy]`, the app reads `~/.codex` and `~/.claude/projects`, or `CODEX_HOME` and `CLAUDE_CONFIG_DIR`. Antigravity usage needs one of the tables. Use one table at most. Ranges are calendar days that end today. The card stays hidden until there is usage to show.

Both tables need HTTPS, or HTTP over loopback or Tailscale. `allow_http = true` permits other HTTP, which sends tokens unencrypted.

### `ai_usage.t3`

This table adds up the usage of 1 to 8 T3 Code servers. `time_zone` is an IANA name. Pair each server once:

1. On the server, run `t3 auth pairing create --scope diagnostics:read --ttl 5m --label "Server Status Display" --json`. The code is `credential` in the output.
2. On the display, run `server-status-display --pair-t3-usage 1`. The number is the position in `servers`. Send the code on standard input, not as an argument.
3. Run `server-status-display --check-t3-usage` to test all ranges.

### `ai_usage.proxy`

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

## Wallpapers

- An image `id` has 1 to 64 characters. It cannot be a [preset id](../WALLPAPERS.md), `plain`, `all` or `favorites`.
- `show`, `favorites` and `items` take image ids, preset ids and `plain`, the solid background.
- `play` takes `all` (the presets in random order), `favorites` or the name of a slideshow. A slideshow cannot be named "all" or "favorites", also not in capitals.
- A slideshow waits while Settings, btop, T3 Code or an update dialog is open. An expanded card does not stop it.
- Use `show` or `play`, not both. Without them, the background is plain.

## Sleep

With camera detection on, the screen turns off when the camera sees no person for the set time, and on when a person returns. The computer stays awake. `keep_awake` then has no effect. Frames stay on the device.

- **Active hours** keep the screen on for part of each day, with the camera off. The camera starts at the end time and turns the screen on and off until the next start. An end before the start is on the next day. Without `active_hours`, the camera decides all day. Opening **Settings** > **Advanced** starts the camera for the camera check.
- `camera` is the ID of one camera, which **Settings** > **Advanced** saves. Without it, the app uses the first camera.
- Only one display can be connected.
- Linux needs KDE Plasma on Wayland, GNOME or X11, and read and write access to the camera device.
- Windows and macOS need camera permission in the system settings.
- While the screen is off, the dashboard reads no metrics and the slideshow waits. Both continue when the screen turns on. If you turn it on without a person in view, move the pointer over the dashboard or press a key.
- While a person is in view, the computer does not lock itself for inactivity.
- The app cannot unlock a computer. While the screen is off, the computer can lock after its own time. `stay_signed_in`, or **Settings** > **Advanced** > **Stay signed in**, prevents this. Anyone the camera sees can then use the computer.
- macOS decides alone when it locks. Change **Require password after screen saver begins or display is turned off** in **System Settings** > **Lock Screen**. `stay_signed_in` has no effect there.
- On Windows laptops, the computer must be plugged in. The screen also turns on and off while the computer is locked. With `stay_signed_in`, closing the lid does not lock it while the camera has the screen off. To lock it, press **Windows** + **L**.

## Command line

Run `--help` for all options. Release files have longer names, such as `server-status-display-linux-x86_64`. In PowerShell, add `| Out-Host` to wait for the output.

- `--config <file>` uses another configuration. This file must exist.
- `--check-config` checks the configuration without opening the app.
- `--display <last|auto|primary|number>` and `--windowed` win over `[window]` for one run.
- `--export-profile <folder>` and `--import-profile <folder>` move a setup to another device, without credentials, comments or `[ai_usage.t3]`. They clear the device-local camera ID and keep the other `[camera_sleep]` settings.
