//! The installed app that installs the updates of a Linux system.

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use gpui::App;

use crate::t3_code::find_program;

/// Update apps of single distributions: Arch Linux and CachyOS, and then Linux
/// Mint. The desktop starts their entries, so an entry can open a terminal.
const UPDATE_APP_ENTRIES: &[&str] = &["arch-update.desktop", "mintupdate.desktop"];
/// Update apps of a desktop in `XDG_CURRENT_DESKTOP`, with the arguments that
/// open their list of updates.
const UPDATE_APPS: &[(&str, &str, &[&str])] = &[
    ("KDE", "plasma-discover", &["--mode", "update"]),
    ("GNOME", "gnome-software", &["--mode=updates"]),
    ("GNOME", "update-manager", &[]),
];
/// Programs that start a desktop entry.
const ENTRY_LAUNCHERS: &[(&str, &str, &str)] =
    &[("KDE", "kioclient", "exec"), ("GNOME", "gio", "launch")];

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
    // Programs of the current desktop come first.
    let other_desktop = |name: &str| !current_desktop.split(':').any(|desktop| desktop == name);
    let entry = UPDATE_APP_ENTRIES.iter().find_map(|name| {
        let mut paths = entry_folders.iter().map(|folder| folder.join(name));
        paths.find(|path| path.is_file())
    });
    if let Some(entry) = entry {
        let mut launchers = ENTRY_LAUNCHERS.to_vec();
        launchers.sort_by_key(|(desktop, ..)| other_desktop(desktop));
        return launchers
            .into_iter()
            .find_map(|(_, program, verb)| Some(vec![find(program)?, verb.into(), entry.clone()]));
    }
    if only_entries {
        return None;
    }
    let mut apps = UPDATE_APPS.to_vec();
    apps.sort_by_key(|(desktop, ..)| other_desktop(desktop));
    apps.into_iter().find_map(|(_, program, args)| {
        let mut command = vec![find(program)?];
        command.extend(args.iter().map(PathBuf::from));
        Some(command)
    })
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
    fn update_app_of_the_current_desktop_comes_first() {
        let both = ["plasma-discover", "gnome-software"];
        assert_eq!(
            choose("KDE", &[], false, &both),
            "plasma-discover --mode update"
        );
        assert_eq!(
            choose("ubuntu:GNOME", &[], false, &both),
            "gnome-software --mode=updates"
        );
        let ubuntu = ["plasma-discover", "update-manager"];
        assert_eq!(
            choose("ubuntu:GNOME", &[], false, &ubuntu),
            "update-manager"
        );
        assert_eq!(
            choose("XFCE", &[], false, &["update-manager"]),
            "update-manager"
        );
        assert_eq!(choose("KDE", &[], false, &[]), "");
        assert_eq!(choose("KDE", &[], true, &both), "");
    }

    #[test]
    fn update_app_of_the_distribution_starts_from_its_desktop_entry() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("arch-update.desktop"), "").unwrap();
        let folders = [folder.path().to_owned()];
        let programs = ["plasma-discover", "gio", "kioclient"];
        assert_eq!(
            choose("KDE", &folders, true, &programs),
            "kioclient exec arch-update.desktop"
        );
        assert_eq!(
            choose("sway", &folders, true, &["gio"]),
            "gio launch arch-update.desktop"
        );
        assert_eq!(choose("KDE", &folders, true, &["plasma-discover"]), "");
    }
}
