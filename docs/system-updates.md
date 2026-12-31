# See system updates in the dashboard

If your operating system has an update, the dashboard shows a **System update** button below **Settings**. It works on Windows, macOS and Linux. Without an update, there is no button.

To turn it off, set `system = false` under `[updates]` in `config.toml`.

Only the system itself counts: Windows, macOS, the Linux kernel, or a new release of the distribution. Updates of other apps and packages show nothing.

The dashboard does not download or install updates, and it does not ask for a password. It can do two things:

- **Restart:** if an update waits for a restart, select **System update**, and then **Update and restart** or **Restart**. The dashboard first checks again that the restart is still needed.
- **Open system updates:** if an update is not installed yet, this button opens the update screen of your system.

Save open work before you restart. The dashboard never closes other apps by force, so they can ask about unsaved work, and you can cancel. An update that installs during a restart then installs at the next one. The dashboard leaves fullscreen, so that you can see these questions. Press **F11** to go back.

## Start the dashboard after a restart

Add the dashboard to the apps that start with your computer once. On Windows:

1. Press **Windows** + **R**, enter `shell:startup`, and select **OK**.
2. Put a shortcut to the dashboard in the folder that opens.
3. Under **Settings** > **Apps** > **Startup**, check that the app is on.

On macOS, use **System Settings** > **General** > **Login Items & Extensions**. On Linux, use the autostart settings of your desktop. You may need to unlock the computer before the dashboard shows.

## What each system reports

The dashboard checks for a waiting restart every 30 minutes, and for available updates every 6 hours. If a check fails, the log has one line and the dashboard shows no new button.

| System | Restart waits | Update available |
| --- | --- | --- |
| Windows | Windows Update or Windows servicing needs a restart | Cumulative, security and feature updates that Windows already found |
| macOS | Not reported by macOS | macOS and Command Line Tools updates that macOS already found |
| Arch Linux and similar | The modules of the running kernel are gone | The package of the running kernel, with `checkupdates` from `pacman-contrib` |
| Debian, Ubuntu and similar | `/run/reboot-required`, if a kernel package set it | The installed kernel package, and a new Ubuntu release |
| Fedora and similar | A new kernel that PackageKit prepared, or `/run/reboot-required` | The kernel package, if PackageKit is installed |
| openSUSE | `/run/reboot-needed` | Not checked |
| ostree and bootc systems | A staged deployment | Not checked |
| NixOS | The booted kernel or initrd is not the current one | Not checked |

- Only `checkupdates` uses the network. It keeps its own package lists in `server-status-display/checkupdates` in your cache folder. All other checks read what the system already knows.
- On Fedora, `dnf upgrade` in a terminal does not report a waiting restart.
- On Linux, **Open system updates** opens Arch-Update, the Linux Mint Update Manager, Discover, GNOME Software or the Ubuntu Software Updater. Without one, the dialog tells you to use the package manager.

## How the restart works

- **Windows:** the restart also installs the waiting updates. It fails if another user is signed in.
- **Linux:** the dashboard asks KDE Plasma or GNOME to restart. In other desktops, it asks systemd-logind and stops if an app blocks the restart.
- **macOS:** the dashboard cannot restart the Mac for an update. Use **Open system updates**.
