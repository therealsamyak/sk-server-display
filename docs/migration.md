# Move to one configuration file

Versions 0.2.0 to 0.2.2 and 0.3.0-rc5 used two files: `config.toml` and `status-display-state.toml`. The app now uses only `config.toml`, with a new format. It does not read, change or delete `status-display-state.toml`, and it does not convert old settings. An old key in `config.toml` stops the app with an error.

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

   If the app starts with `--config <file>`, both files are in the folder of that file. One or both files can be missing. The app then used its defaults.
3. Copy both files to a backup folder. An older app version needs them again if you go back.

## 2. Write the new `config.toml`

Read both old files, and write one new `config.toml` in the same folder. Keep the comments of the user. Copy only keys that the old files have. Every new key is optional.

Put `clock_format`, `temperature_unit`, `direct_metrics_http` and `host = []` above the first table.

### From the old `config.toml`

"Since" is the first of these versions with the key.

| Old key | Since | New key |
| --- | --- | --- |
| `preset_wallpapers` | 0.2.0 | `presets` in `[wallpapers]` |
| `direct_metrics_http` | 0.2.0 | Same |
| `[[host]]` with `name`, `source`, `url`, `device`, `fallback_device`, `show_btop` | 0.2.0 | Same |
| `[uptime_kuma]` with `url`, `status_page` | 0.2.0 | Same |
| `[scrutiny]` with `url` | 0.2.0 | Same |
| `[tailscale]` with `show_devices`, `command` | 0.2.0 | Same |
| `clock_format`, `temperature_unit` | 0.3.0-rc5 | Same |
| `glances_url` in `[scrutiny]` | 0.3.0-rc5 | Same |
| `[[scrutiny.raid]]` with `level`, `name`, `devices` | 0.3.0-rc5 | Same |
| `[[scrutiny.raid1]]` | 0.3.0-rc5 | `[[scrutiny.raid]]` |
| `[usage_t3]` with `time_zone`, `servers`, `allow_http` | 0.3.0-rc5 | `[ai_usage.t3]` with the same keys |
| `[usage_proxy]` with `url`, `token_env`, `allow_http` | 0.3.0-rc5 | `[ai_usage.proxy]` with the same keys |

### From the old `status-display-state.toml`

| Old key | Since | New key |
| --- | --- | --- |
| `[[imports]]` | 0.2.0 | `[[wallpapers.images]]` |
| `id` in `[[imports]]`, a number such as `1` | 0.2.0 | `id`, a text such as `"lake"`. See [image ids](#image-ids). |
| `name`, `path`, `placement`, `appearance` in `[[imports]]` | 0.2.0 | Same |
| `styles` in `[settings.favorites]` | 0.2.0 | `favorites` in `[wallpapers]` |
| `interval_minutes` in `[settings.favorites]` | 0.2.0 | `interval_minutes` in `[wallpapers]`. It now also sets the time for `all`. |
| `name` in `[settings.favorites]` | 0.2.0 | Leave out |
| `[[settings.slideshows]]` with `name`, `interval_minutes` | 0.2.0 | `[[wallpapers.slideshows]]` with the same keys |
| `styles` in `[[settings.slideshows]]` | 0.2.0 | `items` |
| `[playback]` with `mode = "fixed"`, `selection = "plain"` | 0.2.0 | Leave out |
| `[playback]` with `mode = "fixed"`, `selection = "hills"` | 0.2.0 | `show = "hills"` in `[wallpapers]` |
| `[playback]` with `mode = "fixed"`, `selection = 1` | 0.2.0 | `show = "lake"`, the new id of that image |
| `[playback]` with `mode = "slideshow"`, `selection = "all"` | 0.2.0 | `play = "all"` in `[wallpapers]` |
| `[playback]` with `mode = "slideshow"`, `selection = "favorites"` | 0.2.0 | `play = "favorites"` |
| `[playback]` with `mode = "slideshow"`, `selection = { custom = "Night" }` or `[playback.selection]` with `custom = "Night"` | 0.2.0 | `play = "Night"` |
| `keep_awake` | 0.3.0-rc5 | `keep_awake` in `[power]` |
| `hide_app_icon` | 0.3.0-rc5 | `hide_app_icon` in `[window]` |
| `release_candidates` | 0.3.0-rc5 | `release_candidates` in `[updates]` |
| `usage_range` | 0.3.0-rc5 | `range` in `[ai_usage]` |
| `[presence]` with `enabled`, `absence_timeout_seconds`, `camera`, `stay_signed_in` | 0.3.0-rc5 | `[camera_sleep]` with the same keys |
| `active_hours` in `[presence]` with `enabled = true` | 0.3.0-rc5 | `active_hours = { start = "08:00", end = "22:00" }` in `[camera_sleep]`, with the old times and without `enabled` |
| `active_hours` in `[presence]` with `enabled = false` | 0.3.0-rc5 | Leave out |

### Image ids

- Choose a short id for each image, for example from its name. Use 1 to 64 characters.
- An id cannot be a preset id from [WALLPAPERS.md](../WALLPAPERS.md), `plain`, `all` or `favorites`, and no two images can have the same id.
- Replace each old number in `favorites`, `items` and `show` with the new id.
- Preset ids did not change.
- Leave out an entry whose image is not in the file any more. It is an error now.
- Leave the image files where they are. Relative paths still start at the folder of `config.toml`.
- A slideshow cannot be named "All" or "Favorites", also not in small letters. Choose another name.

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
- The **T3 Code** button is new. It shows only on a computer with T3 Code. To hide it, set `enabled = false` in `[t3_code]`.
- The time for `all` was always 60 minutes. It is now the same as for `favorites`.
- `display` and `fullscreen` in `[window]` can replace the options `--display` and `--windowed` in a shortcut or service. The options still work, and win over the file.
- **Fullscreen** and **Windowed** in **Settings** are now saved. **F11** is not.
- `host = []` shows no computer, `show_btop = false` now also works with `source = "local"`, and `check = false` in `[updates]` stops the update checks.

## 4. Sign-ins

- **T3 Code servers for AI Usage:** the sign-ins are not in the two files, and they stay. If you change the URL of a server, [pair it again](configuration.md#ai_usaget3).
- **Your own usage endpoint:** the token stays in the environment variable that `token_env` names. Never write the token in the file.
- **Camera:** the permission of the system stays.

## 5. Check the result

1. Run the new version with `--check-config`, and with `--config <file>` if you use another path. It opens no window and writes nothing. Correct each problem that it prints, until it prints `OK` and exits with 0.
2. If you use `[ai_usage.t3]`, run `--check-t3-usage`.
3. Start the app, and compare the cards and the wallpaper with before.
4. Keep the backup. When the user is satisfied, they can delete `status-display-state.toml`.

A folder from `--export-profile` of an old version has the same two files. Convert it in the same way before you import it.
