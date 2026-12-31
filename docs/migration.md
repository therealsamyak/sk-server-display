# Move to one configuration file

Versions 0.2.0 to 0.2.2 and 0.3.0-rc1 to 0.3.0-rc5 used two files: `config.toml` and `status-display-state.toml`. The app now uses only `config.toml`, with a new format. It does not read, change or delete `status-display-state.toml`, and it does not convert old settings. An old key in `config.toml` stops the app with an error.

Give this page to your coding agent and ask:

> Move my Server Status Display settings to the new format. Follow this guide.

## 1. Quit and back up

1. Quit the app. Old versions write `status-display-state.toml` while they run.
2. Find the folder of the two files:

   | OS | Folder |
   | --- | --- |
   | Windows | `%APPDATA%\server-status-display\` |
   | macOS | `~/Library/Application Support/server-status-display/` |
   | Linux | `~/.config/server-status-display/`, or under `$XDG_CONFIG_HOME` |

   One or both files can be missing. The app then used its defaults.

   If the app starts with `--config <file>`, `<file>` is the old configuration, also with another name. The state file is in the same folder, and only the state file can be missing.
3. Copy both files to a backup folder. An older app version needs them again if you go back.

## 2. Write the new `config.toml`

Read both old files, and replace the old `config.toml` with the new one. With `--config <file>`, replace `<file>`. Keep the comments of the user. Copy only keys that the old files have. An old file can have fewer keys than the tables below, depending on its version. Every new key is optional.

Put `clock_format`, `temperature_unit` and `direct_metrics_http` above the first table. Leave out empty lists, such as `imports = []`, `slideshows = []` and `styles = []`.

### From the old `config.toml`

| Old key | New key |
| --- | --- |
| `preset_wallpapers` | `presets` in `[wallpapers]` |
| `direct_metrics_http` | Same |
| `[[host]]` with `name`, `source`, `url`, `device`, `fallback_device`, `show_btop` | Same |
| `host = []` | Leave out. It showed this computer, and now it shows none. Write it above the first table only if the user wants no computer. |
| `[uptime_kuma]` with `url`, `status_page` | Same |
| `[scrutiny]` with `url` | Same |
| `[tailscale]` with `show_devices`, `command` | Same |
| `clock_format`, `temperature_unit` | Same |
| `glances_url` in `[scrutiny]` | Same |
| `[[scrutiny.raid]]` with `level`, `name`, `devices` | Same |
| `[[scrutiny.raid1]]` | `[[scrutiny.raid]]` |
| `[usage_t3]` with `time_zone`, `servers`, `allow_http` | `[ai_usage.t3]` with the same keys |
| `[usage_proxy]` with `url`, `token_env`, `allow_http` | `[ai_usage.proxy]` with the same keys. An HTTP URL needs `allow_http = true`, unless it is on this computer or in Tailscale. |

### From the old `status-display-state.toml`

| Old key | New key |
| --- | --- |
| `[[imports]]` | `[[wallpapers.images]]` |
| `id` in `[[imports]]`, a number such as `1` | `id`, a text such as `"lake"`. See [image ids](#image-ids). |
| `name`, `path`, `placement`, `appearance` in `[[imports]]` | Same |
| `styles` in `[settings.favorites]` | `favorites` in `[wallpapers]` |
| `interval_minutes` in `[settings.favorites]` | `interval_minutes` in `[wallpapers]`. It now also sets the time for `all`. |
| `name` in `[settings.favorites]` | Leave out |
| `[[settings.slideshows]]` with `name`, `interval_minutes` | `[[wallpapers.slideshows]]` with the same keys |
| `styles` in `[[settings.slideshows]]` | `items` |
| `[playback]` with `mode = "fixed"`, `selection = "plain"` | Leave out |
| `[playback]` with `mode = "fixed"`, `selection = "hills"` or another preset id | `show = "hills"` in `[wallpapers]`, with that id |
| `[playback]` with `mode = "fixed"`, `selection = 1` | `show = "lake"`, the new id of that image |
| `[playback]` with `mode = "slideshow"`, `selection = "all"` | `play = "all"` in `[wallpapers]` |
| `[playback]` with `mode = "slideshow"`, `selection = "favorites"` | `play = "favorites"` |
| `[playback]` with `mode = "slideshow"`, `selection = { custom = "Night" }` or `[playback.selection]` with `custom = "Night"` | `play = "Night"`. Leave it out if the file has no slideshow with this name. |
| `keep_awake` | `keep_awake` in `[power]` |
| `hide_app_icon` | `hide_app_icon` in `[window]` |
| `release_candidates` | `release_candidates` in `[updates]` |
| `usage_range` | `range` in `[ai_usage]` |
| `[presence]` with `enabled`, `absence_timeout_seconds`, `camera`, `stay_signed_in` | `[camera_sleep]` with the same keys |
| `[presence.active_hours]`, or `active_hours` in `[presence]`, with `enabled = true` | `active_hours = { start = "08:00", end = "22:00" }` in `[camera_sleep]`, with the old times and without `enabled` |
| The same with `enabled = false` or without `enabled` | Leave out |

### Image ids

- Choose a short id for each image, for example from its name. Use 1 to 64 characters, without spaces at the ends.
- An id cannot be a preset id from [WALLPAPERS.md](../WALLPAPERS.md), `plain`, `all` or `favorites`, and no two images can have the same id.
- Replace each old number in `favorites`, `items` and `show` with the new id.
- Preset ids did not change.
- Leave out an image with an empty `path`.
- Leave out each use of an image that is not in the new file, in `favorites`, `items` and `show`. It is an error now.
- Leave the image files where they are. Relative paths still start at the folder of `config.toml`.

### Slideshow names

- A slideshow cannot be named "All" or "Favorites", in capital or small letters.
- Two names must differ in more than capital letters and spaces at the ends.
- If you change a name, change it in `play` too.

### Example

```toml
# Old status-display-state.toml
keep_awake = true

[[imports]]
id = 1
name = "Lake"
path = "images/lake.jpg"
placement = "split"
appearance = "glass"

[settings.favorites]
name = "Favorites"
styles = [1, "hills"]
interval_minutes = 60

[playback]
mode = "fixed"
selection = 1
```

```toml
# New config.toml
[power]
keep_awake = true

[wallpapers]
show = "lake"
favorites = ["lake", "hills"]
interval_minutes = 60

[[wallpapers.images]]
id = "lake"
name = "Lake"
path = "images/lake.jpg"
placement = "split"
appearance = "glass"
```

## 3. Check what is new

Ask the user about these points. The defaults need no key.

- **AI Usage** is new after 0.2.2. The card shows the Codex and Claude Code usage on this computer. To hide it and stop its reads, set `enabled = false` in `[ai_usage]`.
- The **System update** button is new. It shows only while the [operating system has an update](system-updates.md). To hide it, set `system = false` in `[updates]`.
- The **T3 Code** button is new. It shows only on a computer with T3 Code. To hide it, set `enabled = false` in `[t3_code]`.
- The time for `all` was always 60 minutes. It is now the same as for `favorites`.
- `display` and `fullscreen` in `[window]` can replace the options `--display` and `--windowed` in a shortcut or service. The options still work, and win over the file.
- **Fullscreen** and **Windowed** in **Settings** are now saved. **F11** is not.
- The open app applies each edit of the file by itself. There is no **Refresh** button. **Reload** and **Quit** are now at the top of **Settings**, and **R** still works.
- `stay_signed_in` now also works on Linux.
- `host = []` now shows no computer, `show_btop = false` now also works with `source = "local"`, and `check = false` in `[updates]` stops the checks for new versions of this app.

## 4. Sign-ins

- **T3 Code servers for AI Usage:** the sign-ins are not in the two files, and they stay. If you change the URL of a server, [pair it again](configuration.md#ai_usaget3).
- **Your own usage endpoint:** the token stays in the environment variable that `token_env` names. Never write the token in the file.
- **Camera:** the permission of the system stays.

## 5. Check the result

1. Run the new version with `--check-config`, and with `--config <file>` if you use another path. It opens no window and writes nothing. Correct each problem that it prints, until it prints `OK` and exits with 0.
2. If you use `[ai_usage.t3]`, run `--check-t3-usage`, also with `--config <file>` if you use another path.
3. Start the app, and compare the cards and the wallpaper with before.
4. Keep the backup. When the user is satisfied, they can delete `status-display-state.toml`.

A folder from `--export-profile` of an old version has the same two files. Convert it in the same way before you import it.
