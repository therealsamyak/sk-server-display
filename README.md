[![Latest Release Deployment](https://github.com/therealsamyak/sk-server-display/actions/workflows/release.yml/badge.svg)](https://github.com/therealsamyak/sk-server-display/actions/workflows/release.yml)

# Server Status Display

Turn a spare screen into a dashboard for your clock, computers, services, disks and AI usage.

![Dashboard over a Kokomi wallpaper](assets/screenshots/yolanda-kokomi.png)

Select a card to see more, such as your AI usage by day:

![Dashboard with the AI Usage card open](assets/screenshots/fu-xuan-stars.png)

Choose from 59 wallpaper layouts, or add your own images:

![Wallpaper gallery](assets/screenshots/wallpaper-presets.png)

Play your favorites as a slideshow:

![Slideshow editor](assets/screenshots/wallpaper-slideshows.png)

The wallpaper images are not included. See the [artists and links](WALLPAPERS.md).

## Install

Download the file for your device from [GitHub Releases](https://github.com/therealsamyak/sk-server-display/releases) and open it. There is no installer.

- **Windows:** if SmartScreen blocks the app, select **More info** > **Run anyway**.
- **macOS (Apple silicon):** run `chmod +x <file>`, then `./<file>`. If macOS blocks it, select **Open Anyway** under **System Settings** > **Privacy & Security**.
- **Linux:** run `chmod +x <file>`, then `./<file>`. You need Ubuntu 24.04 or a system with glibc 2.39 or later.

## Set it up

The app starts with the clock and a card for your computer. All settings are in one file, `config.toml`. To add the rest, give your coding agent this repository and ask:

> Set up Server Status Display for me. Follow docs/setup.md, and ask me which computers and services to show.

You can also follow the [setup steps](docs/setup.md) yourself. If you used version 0.2 or a 0.3.0 release candidate, follow the [migration guide](docs/migration.md) first.

## Use it

- Tap the top-right corner, or move the pointer there, to show the toolbar.
- Select **T3 Code** to use [T3 Code](https://t3.codes/) in a window inside the dashboard. See [T3 Code](docs/t3-code.md).
- If your system has an update, select **System update** to restart or to open its update screen. See [System updates](docs/system-updates.md).
- Open **Settings** and select **Windowed** or **Fullscreen** to change the window. In fullscreen, the dashboard covers all other windows on its display. **Reload** and **Quit** are next to them.
- Select a card to open it. Press **Esc** to close it.
- To scroll, drag up or down with a finger or the mouse, or use the wheel. A bar at the right shows the position while you scroll.
- Open **Settings** to change wallpapers or let a camera sleep the display when you leave.

| Key | Action |
| --- | --- |
| **R** | Read the settings and all cards again |
| **U** | Open AI Usage |
| **D** | Move to the next display, if there is more than one |
| **F11** | Switch between fullscreen and a window |
| **Ctrl+Q** or **Command+Q** | Quit |

[License](LICENSE.md) · [Wallpaper credits](WALLPAPERS.md) · [Model credits](assets/models/README.md) · [Development](docs/development.md)
