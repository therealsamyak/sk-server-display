//! The installed app that installs the updates of a Linux system.

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use gpui::App;

use crate::t3_code::find_program;

/// Update apps of single distributions: Arch Linux and CachyOS, and then Linux
/// Mint. The desktop starts their entries, so an entry can open a terminal.
const UPDATE_APP_ENTRIES: [&str; 2] = ["arch-update.desktop", "mintupdate.desktop"];

/// Desktop in `XDG_CURRENT_DESKTOP`, one of its programs, and the arguments for it.
type DesktopProgram = (&'static str, &'static str, &'static [&'static str]);
const ENTRY_LAUNCHERS: [DesktopProgram; 2] = [
    ("KDE", "kioclient", &["exec"]),
    ("GNOME", "gio", &["launch"]),
];
const UPDATE_APPS: [DesktopProgram; 3] = [
    ("KDE", "plasma-discover", &["--mode", "update"]),
    ("GNOME", "gnome-software", &["--mode=updates"]),
    ("GNOME", "update-manager", &[]),
];

/// Program and arguments that open the updates of this system, if there are any.
pub(super) fn system_update_command() -> Option<Vec<PathBuf>> {
    let folders = std::env::var_os("XDG_DATA_DIRS")
        .filter(|folders| !folders.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let entries: Vec<_> = std::env::split_paths(&folders)
        .map(|folder| folder.join("applications"))
        .collect();
    choose_update_command(
        &std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default(),
        &entries,
        // Discover and GNOME Software cannot update Arch Linux without PackageKit.
        Path::new("/var/lib/pacman/local").exists(),
        |program| find_program(program, &[]),
    )
}

fn choose_update_command(
    current_desktop: &str,
    entry_folders: &[PathBuf],
    only_entries: bool,
    find: impl Fn(&str) -> Option<PathBuf>,
) -> Option<Vec<PathBuf>> {
    let choose = |programs: &[DesktopProgram]| {
        let is_current = |name: &str| current_desktop.split(':').any(|desktop| desktop == name);
        // Programs of the current desktop come first.
        let (own, other): (Vec<_>, Vec<_>) = programs
            .iter()
            .partition(|(desktop, ..)| is_current(desktop));
        own.into_iter().chain(other).find_map(|(_, program, args)| {
            let args = args.iter().map(PathBuf::from);
            Some([find(program)?].into_iter().chain(args).collect::<Vec<_>>())
        })
    };
    let entry = UPDATE_APP_ENTRIES.iter().find_map(|name| {
        let mut paths = entry_folders.iter().map(|folder| folder.join(name));
        paths.find(|path| path.is_file())
    });
    match entry {
        Some(entry) => {
            let mut command = choose(&ENTRY_LAUNCHERS)?;
            command.push(entry);
            Some(command)
        }
        None if only_entries => None,
        None => choose(&UPDATE_APPS),
    }
}

pub(in super::super) fn open_update_screen(_: &App) {
    use std::os::unix::process::CommandExt as _;

    let Some(command) = system_update_command() else {
        log::warn!("no app for the system updates is installed");
        return;
    };
    let app = Command::new(&command[0])
        .args(&command[1..])
        // Ctrl+C in the terminal of the dashboard must not close the app.
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match app {
        // Reap the app when it closes.
        Ok(mut app) => drop(std::thread::spawn(move || app.wait())),
        Err(error) => log::warn!("could not open the system updates: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choose(desktop: &str, folders: &[PathBuf], pacman: bool, programs: &[&str]) -> String {
        choose_update_command(desktop, folders, pacman, |program| {
            programs.contains(&program).then(|| program.into())
        })
        .unwrap_or_default()
        .iter()
        .map(|word| word.file_name().unwrap().to_string_lossy())
        .collect::<Vec<_>>()
        .join(" ")
    }

    #[test]
    fn update_app_of_the_distribution_or_the_desktop_opens() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("arch-update.desktop"), "").unwrap();
        let entry = [folder.path().to_owned()];
        let (discover, software) = ("plasma-discover", "gnome-software");
        for (desktop, folders, pacman, programs, expected) in [
            (
                "KDE",
                &[][..],
                false,
                &[software, discover][..],
                "plasma-discover --mode update",
            ),
            (
                "ubuntu:GNOME",
                &[],
                false,
                &[discover, software],
                "gnome-software --mode=updates",
            ),
            (
                "ubuntu:GNOME",
                &[],
                false,
                &[discover, "update-manager"],
                "update-manager",
            ),
            ("XFCE", &[], false, &["update-manager"], "update-manager"),
            ("KDE", &[], false, &[], ""),
            ("KDE", &[], true, &[discover], ""),
            (
                "KDE",
                &entry,
                true,
                &["gio", "kioclient"],
                "kioclient exec arch-update.desktop",
            ),
            (
                "sway",
                &entry,
                true,
                &["gio"],
                "gio launch arch-update.desktop",
            ),
            ("KDE", &entry, true, &[discover], ""),
        ] {
            assert_eq!(choose(desktop, folders, pacman, programs), expected);
        }
    }
}
