# `config.toml`

The app works without a config file. To connect several devices and services, follow the [setup guide](setup.md). To customize the app, copy the [example config](../config.example.toml) to the path in the [quick start](../README.md#quick-start). Press **R** in the app after saving your edits.

Use `--config <file>` to select a different file. On Linux, if you set `XDG_CONFIG_HOME`, the default path is `$XDG_CONFIG_HOME/server-status-display/config.toml`.

To reread all settings and artwork with the original launch options, hover over **Refresh** and select **Reload App** below it. On Linux, the app opens a fresh dashboard in the current process so a supervising service keeps running.

## General

Put top-level settings before the first table.

### `preset_wallpapers`

Folder of JPEG or PNG presets for the **Settings** menu. Relative paths start at the config file's folder. Name each image after its [style ID](../WALLPAPERS.md), such as `yolanda-kokomi.png`. The app ignores files with other names. To use your own images, select **Settings** > **Wallpapers** > **Import image**, or [edit the state file](#state-file).

```toml
preset_wallpapers = "wallpapers"
```

In **Settings**, press **Ctrl+F** (**Command+F** on macOS) to search the current gallery by name. Select **Clear** to show all entries again. Search also works when adding wallpapers to a slideshow. Select a thumbnail to preview it or **Favorite** to add it to the Favorites slideshow.

### `clock_format`

Format of the clock and the hour labels in the AI Usage chart, `"24h"` or `"12h"`. Default `"24h"`.

```toml
clock_format = "12h"
```

### `temperature_unit`

Unit of all temperatures, `"celsius"` or `"fahrenheit"`. Default `"celsius"`.

```toml
temperature_unit = "fahrenheit"
```

### `direct_metrics_http`

Connect directly to Glances, Uptime Kuma, and Scrutiny. Default `false`. When enabled, the app skips proxies and requires URLs that work without redirects.

```toml
direct_metrics_http = true
```

For a LAN-only display, start with the [LAN example](../config.lan.example.toml) and use addresses reachable from the display. The clock, local metrics, and local wallpapers work offline.

## T3 Usage

Use `[usage_t3]` to pool usage from T3 Code servers you already run. List each environment once and choose the IANA time zone you use in T3's Usage view. Omit `[usage_proxy]` when using T3. With neither table, the app reads local sessions.

`servers` takes up to 8 entries. The app is tested with T3 Code 0.1.18. See the [certificate limits](setup.md#1-prepare-your-services) for HTTPS.

```toml
[usage_t3]
time_zone = "America/Los_Angeles"
servers = ["http://127.0.0.1:3773", "https://t3.example.ts.net"]
```

Use each server's origin, with HTTPS or HTTP over loopback or Tailscale. To use HTTP on a LAN without Tailscale, add `allow_http = true`. HTTP sends the pairing code and usage unencrypted, so use it only on a network you trust. The app reads all four ranges from each server and counts shared transcript sources once. A server that cannot be reached or returns an unsupported format makes the pooled reading unavailable.

### Pair with a T3 Code server

Do these steps once for each server:

1. On the computer that runs the T3 Code server, create a read-only pairing code. The code is the `credential` value in the output.

   ```sh
   t3 auth pairing create --scope diagnostics:read --ttl 5m --label "Server Status Display" --json
   ```

2. On the display, run this command as the user who runs the dashboard. See [Run commands](setup.md#run-commands) for the program name.

   ```sh
   server-status-display --config <path> --pair-t3-usage 1
   ```

   The command reads standard input to the end. Paste the code, press **Enter**, then press **Ctrl+D**. Do not put the code in the command.

   On Windows, do not paste the code after the command, because the shell does not wait. Use PowerShell, and paste the code at its prompt:

   ```powershell
   Read-Host "Pairing code" | .\server-status-display-windows-x86_64.exe --config <path> --pair-t3-usage 1 | Out-Host
   ```

The number is the server's position in `servers`. Use `2` for the second server. The app keeps a device-bound key and automatically renews its T3 session. Pair again if that session is revoked or its renewal window lapses. Portable profiles omit T3 Usage settings, and credentials stay in the display user's local data directory.

Run `server-status-display --config <path> --check-t3-usage` to check the connection for all four ranges without displaying usage totals.

## `usage_proxy`

Omit `[usage_proxy]` to read only local sessions. Add it to read only the proxy summary, once a minute. The app skips local sessions in proxy mode and shows an error if the proxy fails. Refresh the configuration to change sources.

```toml
[usage_proxy]
url = "https://usage.example.org/v1/usage"
token_env = "STATUS_DISPLAY_USAGE_TOKEN"
```

Set `url` to the full usage endpoint URL without a query string. The app uses GET and sends no query for the default seven days. For other selections, it sends a single query parameter, `?range=24h`, `?range=30d` or `?range=90d`. Loopback and Tailscale addresses, including `*.ts.net` names, also accept HTTP. To use HTTP on a LAN without Tailscale, add `allow_http = true`. HTTP sends the token and usage unencrypted, so use it only on a network you trust. Set `token_env` to the name of the environment variable that holds the read-only bearer token before launching the app. Omit it for an endpoint authenticated by the network. HTTP redirects are rejected.

The endpoint returns a JSON object of at most 16 KB:

```json
{
  "start_date": "2026-12-19",
  "days": [10, 20, 30, 40, 50, 60, 70],
  "providers": {
    "codex": [4, 8, 12, 16, 20, 24, 28],
    "claude": [6, 12, 18, 24, 30, 36, 42]
  },
  "tokens": { "input": 40, "cache_read": 200, "cache_write": 10, "output": 30 },
  "incomplete": false
}
```

The app displays the totals returned by the proxy. It accepts the `incomplete` field without showing a warning. Only local session reads can trigger a verification warning.

For daily ranges, return `start_date` in `YYYY-MM-DD` format and 7, 30 or 90 entries in `days`, oldest first and ending today in the proxy's reporting calendar. For the rolling 24 hours, return `start_time` as an RFC 3339 timestamp with an offset and optional fractional seconds, beginning 24 elapsed hours before the request. Return 24 hourly entries in `days`, oldest first. Each supplied provider array must match the length of `days`. A seven-day-only proxy still works for the default range. The card shows tokens outside `codex` and `claude` as **Other**. The optional `tokens` object splits the selected range by type. Its `input` leaves out cached tokens. Omit it if the full breakdown is unavailable.

## Host cards

Add one `[[host]]` block per card. Cards appear in file order. Without any host blocks, the app shows one local card named **This machine**.

### `host.name` and `host.source`

Both keys are required. `name` sets the card label. Choose a `source` for the information you want to see.

- `local` shows system metrics and power status for the display computer.
- `glances` shows system metrics for a remote host.
- `tailscale` shows a device's online status, OS, and last-seen time when available.

```toml
[[host]]
name = "This machine"
source = "local"
```

### `host.url`

Glances v4 or v5 base URL. Required for `source = "glances"`. Use an HTTP or HTTPS URL without credentials, query parameters, or a fragment. See the [password and certificate limits](setup.md#1-prepare-your-services).

```toml
[[host]]
name = "Server"
source = "glances"
url = "http://glances.example.com:61208"
```

### `host.fallback_device` and `host.show_btop`

Local cards always offer **btop**. The app samples local processes only while that view is open.

For Glances hosts, both settings are optional. `fallback_device` shows the named Tailscale device's presence when Glances is unavailable. `show_btop` adds a **btop** button to the expanded card. Its default is `false`.

```toml
[[host]]
name = "Server"
source = "glances"
url = "http://glances.example.com:61208"
fallback_device = "server"
show_btop = true
```

### `host.device`

Tailscale device name. Required for `source = "tailscale"`. It can differ from the card label.

```toml
[[host]]
name = "Travel laptop"
source = "tailscale"
device = "laptop"
```

## Uptime Kuma

Add `[uptime_kuma]` to show the **Services** panel.

### `uptime_kuma.url` and `uptime_kuma.status_page`

Both keys are required. `url` is the Kuma base URL. `status_page` is the last part of the status page address, such as `display` for `/status/display`. Use a page the display can open without signing in. Add the monitors you want to see to that page. See the [certificate limits](setup.md#1-prepare-your-services) for HTTPS.

```toml
[uptime_kuma]
url = "https://status.example.com"
status_page = "display"
```

## Scrutiny

Add `[scrutiny]` to show the **Disks** panel.

### `scrutiny.url`

Required Scrutiny base URL.

```toml
[scrutiny]
url = "https://disks.example.com"
```

### `scrutiny.glances_url`

Optional Glances v4 or v5 base URL of the computer with the disks. Scrutiny does not report used space, so the app reads it from Glances and shows used and total space for the file systems on each disk.

```toml
[scrutiny]
url = "https://disks.example.com"
glances_url = "http://glances.example.com:61208"
```

A disk shows only its capacity if Glances does not answer or lists no file system under the disk's device name, such as `/dev/sda1`. This includes LVM, encrypted and software RAID devices with their own names. Glances in a container sees only the file systems that are mounted into the container. If Scrutiny reports the same device name for several computers, those disks also show only their capacity.

When a disk has not passed, its state replaces its temperature to make room for used space.

### `scrutiny.raid`

Optional RAID arrays. Each disk keeps its own temperature and state. Lines join the disks of an array to their shared space, with the RAID level above the line.

```toml
[[scrutiny.raid]]
level = 1
devices = ["sda", "sdb"]
```

- `level` is 0, 1, 4, 5, 6 or 10. Default 1.
- `devices` has the device names from Scrutiny. List each device once.

If Scrutiny does not report one of the disks, that disk shows as unknown. If several computers use one of the device names, the disks are not joined.

## Tailscale

The `[tailscale]` table is optional.

### `tailscale.show_devices`

Show the **Tailnet** panel. Default `false`. Devices that already have their own cards are omitted.

```toml
[tailscale]
show_devices = true
```

### `tailscale.command`

Tailscale executable name or path. Default `"tailscale"`. Applies to the Tailnet panel and Tailscale host cards.

```toml
[tailscale]
command = "tailscale"
```

## State file

The app saves the choices you make in the dashboard in `status-display-state.toml`, next to `config.toml`. You can edit this file to set up the app without the menus. Quit the app first, because it replaces the file when it saves a setting. Write only the keys you need. The app uses the defaults for the others and rejects unknown keys.

This example sets up wallpapers:

```toml
[settings]
slideshows = []

[settings.favorites]
name = "Favorites"
styles = [1, 2]
interval_minutes = 60

[[imports]]
id = 1
name = "Lake"
path = "images/lake.jpg"
placement = "split"
appearance = "glass"

[[imports]]
id = 2
name = "City"
path = "images/city.png"
placement = "bottom"
appearance = "opaque"

[playback]
mode = "slideshow"
selection = "favorites"
```

- `id` is a unique number. Slideshows and `selection` refer to an imported image by this number. They refer to a preset by its style ID in quotes.
- `path` is absolute or relative to this file.
- `placement` is `bottom`, `left`, `right` or `split`. `split` puts devices on the left and services on the right.
- `appearance` is `glass` or `opaque`.
- To show one wallpaper, set `mode = "fixed"` and `selection = 1`.

To play a slideshow of your own, add it under `settings.slideshows` and select it by name. Each name must be unique, and `Favorites` is taken. All three keys are required.

```toml
[[settings.slideshows]]
name = "Night"
styles = ["yolanda-kokomi", "cyrene-bow"]
interval_minutes = 30

[playback]
mode = "slideshow"
selection = { custom = "Night" }
```

With `mode = "slideshow"`, `selection` is `"all"` for all presets, `"favorites"`, or `{ custom = "<name>" }`.

The file also holds these settings. Put `keep_awake`, `usage_range` and `hide_app_icon` at the top, before the first table.

| Key | Values | Default |
| --- | --- | --- |
| `keep_awake` | `true` or `false`. The **Stay awake** choice from the toolbar. The app applies it at each start. | `false` |
| `usage_range` | `"24h"`, `"7d"`, `"30d"` or `"90d"`. The range on the **AI Usage** card. | `"7d"` |
| `hide_app_icon` | `true` or `false`. See [App icon](#app-icon). | `false` |
| `[presence]` | Camera detection. See [Sleep](#sleep). Set both `enabled` (`true` or `false`) and `absence_timeout_seconds` (`10` to `86400`). `camera` is an optional camera ID. | Off, `300` |

## Launch options

Run the executable with `--help` to list its flags or `--version` to see the installed version.

- `--config <file>` selects an existing config file.
- `--display <selector>` accepts `last` (default), `auto`, `primary`, or a number starting at `1`. The default selects the highest-numbered display. On Windows, `auto` prefers a physical display. With multiple Wayland displays, the fullscreen dashboard uses the selected output if the compositor supports wlr layer-shell version 4 or later and the app connects through a named Wayland socket. Other windows can appear in front of the dashboard on that output. The compositor controls placement for normal windows and connections without layer-shell support.
- `--windowed` starts the app in a window. The default is fullscreen.
- `--export-profile <directory>` copies the config, artwork, and slideshow settings to a portable directory.
- `--import-profile <directory>` restores a portable profile. Use `--config` to select a new path. Import resets the Tailscale command to `tailscale` and removes the proxy's `token_env`. Review the imported endpoints before launching. Set a custom command or credential name locally if needed.

## Sleep

Camera detection is off by default. To turn it on, select **Settings**, select **Advanced**, and turn on **Use camera detection**. If more than one camera is connected, select a camera under **Camera**. The default is the first camera that the system reports. Enter a time under **Sleep after**, then select **Save**. The app saves these settings in the app state file, not in `config.toml`.

When camera detection is on and no person is seen for the set time, the display sleeps. When a person returns, the display wakes. The computer stays awake, so detection continues. Camera detection does not stop the automatic screen lock. To lock the computer when you walk away, set your screen lock in your system settings. While a person is in view, the system idle time can still turn off the display. To keep the display on, also turn on **Stay awake**, which stops the automatic screen lock on most systems. The time can be from 10 seconds to 24 hours. The default is 5 minutes. When camera detection is off, the app does not open the camera.

A [person detector](../assets/models/README.md) built into the app checks one frame each second on this device. The app does not save or upload frames. The camera light stays on while detection runs.

The app turns the display off with a command that turns off every display of the session. For this reason, it sleeps the display only when one display is connected. With more displays, the dashboard stays on and the **Advanced** page shows the limitation.

| OS | Sleep and wake | Camera access |
| --- | --- | --- |
| Windows | Monitor power command. A zero mouse move wakes the display. | Allow desktop apps in **Settings > Privacy & security > Camera**. |
| macOS | `pmset displaysleepnow`. `caffeinate -u` wakes the display. | Allow the app or its terminal in **System Settings > Privacy & Security > Camera**. |
| Linux | `kscreen-doctor --dpms` on KDE Plasma (Wayland), the Mutter power mode on GNOME, or `xset dpms` on X11. Other desktops are not supported. | Your user needs read and write access to the camera device, such as `/dev/video0`. |

If the camera is denied, missing, or disconnected, the page shows the reason. The app does not use another camera in place of a selected camera that is disconnected. While camera detection is on, the app tries the camera again every 30 seconds, so a camera that you connect later starts to work. If detection stops while the display sleeps, the app wakes the display. If the display cannot sleep, it stays on.

`--export-profile` keeps the sleep time but turns camera detection off and clears the selected camera. Turn it on again on the new device.

## App icon

On macOS and Windows, you can hide the app icon while the app is open. Select **Settings**, select **Advanced**, and turn on **Hide Dock icon** on macOS or **Hide taskbar button** on Windows. The setting is off by default, and the app saves it in the app state file.

| OS | Effect |
| --- | --- |
| macOS | The app has no Dock icon, no menu bar, and no entry in the app switcher. Use the dashboard toolbar to change settings or quit. |
| Windows | The app has no taskbar button. Alt+Tab still shows the app. |
| Linux | Not available. Wayland does not let an app hide its own taskbar entry. |
