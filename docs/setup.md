# Set up a full dashboard

This guide connects the dashboard to your own devices and services. Each part is optional. You can also give this page to a coding agent and tell it your addresses.

No device, address or account is built into the app. Your data sources come from `config.toml`. Your wallpaper and sleep choices come from `status-display-state.toml` in the same folder.

## 1. Prepare your services

Set up only the services that you want to see. The display must be able to reach each address.

| Card | What to run | What you need |
| --- | --- | --- |
| Display computer | Nothing | A label |
| Other computers | [Glances](https://glances.readthedocs.io/) v4 or v5 in web server mode: `glances -w` | Its URL. The default port is 61208. |
| Computers without Glances | [Tailscale](https://tailscale.com/) on that computer and on the display | The device name in Tailscale |
| **Services** | [Uptime Kuma](https://github.com/louislam/uptime-kuma) with a public status page | Its URL and the page slug |
| **Disks** | [Scrutiny](https://github.com/AnalogJ/scrutiny) | Its URL. For used space, also a Glances URL. |
| **AI Usage** | Codex or Claude Code on the display computer, T3 Code servers, or your own usage endpoint | See [step 3](#3-choose-a-usage-source) |

The app cannot sign in to Glances, Uptime Kuma or Scrutiny. Each must answer without a password or sign-in page. Keep them on a private network.

HTTPS certificates must come from a public certificate authority. The app does not read your system's certificates. For a private or self-signed certificate, use HTTP on your LAN instead. T3 Usage and a usage proxy then need [`allow_http`](configuration.md#t3-usage).

Tailscale is optional. On a LAN without Tailscale, start with the [LAN example](../config.lan.example.toml).

The Disks card can also show used space and [RAID arrays](configuration.md#scrutinyraid). Glances in a container sees only the file systems that are mounted into the container.

## 2. Write the configuration

1. Copy [config.example.toml](../config.example.toml) to the [path for your OS](../README.md#quick-start).
2. Turn on the settings that you need and replace the example names and addresses.
3. Start the app, or press **R** if it is open.

This example shows three computers, services, disks and pooled usage:

```toml
[[host]]
name = "Wall display"
source = "local"

[[host]]
name = "Home server"
source = "glances"
url = "http://home-server:61208"
fallback_device = "home-server"
show_btop = true

[[host]]
name = "Laptop"
source = "tailscale"
device = "laptop"

[uptime_kuma]
url = "http://home-server:3001"
status_page = "home"

[scrutiny]
url = "http://home-server:8080"

[usage_t3]
time_zone = "America/New_York"
servers = ["http://127.0.0.1:3773", "https://home-server.example.ts.net"]
```

Put top-level keys, such as `preset_wallpapers`, above the first `[table]` or `[[host]]` line. The [configuration reference](configuration.md) describes every setting.

## 3. Choose a usage source

- **This computer only:** add nothing. The app reads local Codex and Claude Code sessions.
- **Several computers with T3 Code:** add `[usage_t3]`, then [pair the display](configuration.md#pair-with-a-t3-code-server) once with each server.
- **Another tool:** add `[usage_proxy]` and serve the [documented JSON](configuration.md#usage_proxy) from your own endpoint.

To keep the **AI Usage** card hidden, add neither table. Then start the app with `CODEX_HOME` and `CLAUDE_CONFIG_DIR` set to an empty folder.

## 4. Choose wallpapers

Select **Settings** > **Wallpapers** > **Import image** to add your own image. Then choose where the panels appear. To make a slideshow, select **Settings** > **Slideshows**.

The built-in presets contain layouts and colors but no images. To use them, save the artwork from [WALLPAPERS.md](../WALLPAPERS.md) under each style ID and set [`preset_wallpapers`](configuration.md#preset_wallpapers). The app ignores other filenames in that folder.

You can also give your own image a preset's style ID. The image then gets that preset's complete look: clock position, colors and fonts. Imported images have only four placements and two appearances.

To set up wallpapers without the menus, [edit the state file](configuration.md#state-file).

## 5. Start the dashboard with the computer

Add the app to your login items on macOS, the Startup folder on Windows, or your desktop's autostart settings on Linux. If you use more than one configuration, add `--config <file>`. To choose a monitor, add [`--display`](configuration.md#launch-options).

## 6. Check the result

- A card with an error shows the reason. Open the same URL in a browser on the display computer.
- After you pair T3 Code, run `server-status-display --check-t3-usage`. See [Run commands](#run-commands).
- To copy the setup to another display, use [`--export-profile`](configuration.md#launch-options). It leaves out credentials and T3 Usage settings.

## Run commands

The docs write `server-status-display` for the program. A downloaded file has a longer name, such as `server-status-display-linux-x86_64`, and is not on your `PATH`. Type its path instead, such as `./server-status-display-linux-x86_64`.

On Windows, the shell does not wait for the program. In PowerShell, add `| Out-Host` to a command to wait for its output.
