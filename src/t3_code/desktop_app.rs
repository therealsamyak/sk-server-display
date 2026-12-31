//! Finds the server of the T3 Code desktop app, and opens the app if it does
//! not run. The app owns the server, so it stays open after the dashboard quits.

use std::{
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

#[cfg(windows)]
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context as _, Result, anyhow, bail};
use serde_json::Value;

const T3_COMMAND: &str = if cfg!(windows) { "t3.cmd" } else { "t3" };
const REPLY_TIMEOUT: Duration = Duration::from_secs(3);
/// T3 Code can need more than a minute to open a large database.
const START_TIMEOUT: Duration = Duration::from_secs(120);
const START_POLL_INTERVAL: Duration = Duration::from_millis(200);
#[cfg(target_os = "macos")]
const MACOS_APP_ID: &str = "com.t3tools.t3code";

/// Settings of a T3 Code terminal that the app must not get from the dashboard.
const REMOVED_ENVIRONMENT: [&str; 8] = [
    "ELECTRON_RUN_AS_NODE",
    "T3CODE_BOOTSTRAP_FD",
    "T3CODE_HOST",
    "T3CODE_LAN",
    "T3CODE_PORT",
    "T3_BOOT_SERVICE_UNIT",
    "T3_SERVICE_LAUNCHER_CONTEXT",
    "VITE_DEV_SERVER_URL",
];

/// Origin of the T3 Code server. Opens the desktop app if there is none, and
/// calls `on_start` first.
pub(super) fn open_t3_server(t3_home: &Path, on_start: impl FnOnce()) -> Result<String> {
    // A window that opens while the app starts waits for that start.
    static STARTING: Mutex<()> = Mutex::new(());
    let _starting = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(origin) = running_t3_server(t3_home) {
        return Ok(origin);
    }
    on_start();
    #[cfg(windows)]
    let focused = focused_window();
    let mut app = open_t3_desktop_app()?;
    #[cfg(windows)]
    let exited = {
        let app = app.id();
        let exited = std::sync::Arc::new(AtomicBool::new(false));
        let app_exited = exited.clone();
        std::thread::spawn(move || minimize_first_window(app, focused, &app_exited));
        exited
    };
    let origin = wait_for_t3_server(&mut app, t3_home, START_TIMEOUT);
    // The app outlives this start. Collect its exit status when it closes.
    std::thread::spawn(move || {
        app.wait().ok();
        #[cfg(windows)]
        exited.store(true, Ordering::Relaxed);
    });
    origin
}

/// Whether a T3 Code server runs, or the desktop app and the `t3` command are installed.
pub(super) fn t3_code_usable(t3_home: &Path) -> bool {
    running_t3_server(t3_home).is_some() || find_t3_command().is_ok() && t3_desktop_app_installed()
}

#[cfg(not(target_os = "macos"))]
fn t3_desktop_app_installed() -> bool {
    t3_desktop_app_command().is_ok()
}

/// `open` finds the app only when it runs, so this looks in the folders for apps.
#[cfg(target_os = "macos")]
fn t3_desktop_app_installed() -> bool {
    let user_apps = dirs::home_dir().map(|home| home.join("Applications"));
    std::iter::once(PathBuf::from("/Applications"))
        .chain(user_apps)
        .any(|folder| has_macos_app(&folder, MACOS_APP_ID))
}

/// Whether a folder has an app with this bundle identifier.
#[cfg(any(target_os = "macos", test))]
fn has_macos_app(folder: &Path, app_id: &str) -> bool {
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|app| std::fs::read(app.path().join("Contents/Info.plist")).ok())
        // Text and binary property lists both hold the identifier as plain bytes.
        .any(|info| {
            info.windows(app_id.len())
                .any(|part| part == app_id.as_bytes())
        })
}

/// Origin from the state file that the server keeps, if the server replies.
pub(super) fn running_t3_server(t3_home: &Path) -> Option<String> {
    let state = std::fs::read(t3_home.join("userdata/server-runtime.json")).ok()?;
    let state = serde_json::from_slice::<Value>(&state).ok()?;
    let origin = state["origin"].as_str()?;
    ureq::get(format!("{origin}/api/auth/session"))
        .config()
        .timeout_global(Some(REPLY_TIMEOUT))
        .build()
        .call()
        .ok()?;
    Some(origin.to_owned())
}

fn wait_for_t3_server(app: &mut Child, t3_home: &Path, timeout: Duration) -> Result<String> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(origin) = running_t3_server(t3_home) {
            return Ok(origin);
        }
        // A launcher can exit successfully before its app is ready.
        if app.try_wait()?.is_some_and(|status| !status.success()) {
            bail!("T3 Code could not start. Open it yourself, then try again.");
        }
        if Instant::now() > deadline {
            bail!("T3 Code took too long to start. Open it yourself, then try again.");
        }
        std::thread::sleep(START_POLL_INTERVAL);
    }
}

fn open_t3_desktop_app() -> Result<Child> {
    let mut command = t3_desktop_app_command()?;
    for name in REMOVED_ENVIRONMENT {
        command.env_remove(name);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        // Ctrl+C in the terminal of the dashboard must not close the app.
        command.process_group(0);
    }
    command
        .current_dir(dirs::home_dir().context("no home folder")?)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("could not open T3 Code")
}

/// Window that the user works in, which is the dashboard after its button.
#[cfg(windows)]
#[expect(unsafe_code, reason = "std has no windows")]
fn focused_window() -> isize {
    // SAFETY: the call takes no arguments and returns null without a window.
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }.0 as isize
}

/// Minimizes the window of the app once, when it appears, and gives the focus
/// back. The app has no option to start in the background, and it ignores the
/// one of Windows. After `exited`, another app can get its process ID.
#[cfg(windows)]
#[expect(unsafe_code, reason = "std has no windows of other processes")]
fn minimize_first_window(app: u32, focused: isize, exited: &AtomicBool) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GetWindowThreadProcessId, IsWindowVisible, SW_SHOWMINNOACTIVE,
        SetForegroundWindow, ShowWindowAsync,
    };

    let deadline = Instant::now() + START_TIMEOUT;
    while Instant::now() < deadline && !exited.load(Ordering::Relaxed) {
        let mut previous = None;
        // SAFETY: without names, the call takes no pointers. A closed window is an error.
        while let Ok(window) = unsafe { FindWindowExW(None, previous, None, None) } {
            let mut owner = 0;
            // SAFETY: `owner` outlives the call, which leaves it at 0 for a closed window.
            unsafe { GetWindowThreadProcessId(window, Some(&mut owner)) };
            // SAFETY: the call takes no pointers and returns false for a closed window.
            if owner == app && unsafe { IsWindowVisible(window) }.as_bool() {
                // SAFETY: the call takes no pointers and does nothing for a closed window.
                let _ = unsafe { ShowWindowAsync(window, SW_SHOWMINNOACTIVE) };
                // The app takes the focus while it shows its window.
                std::thread::sleep(Duration::from_millis(150));
                // SAFETY: the call takes no pointers and does nothing for a closed window.
                let _ = unsafe { SetForegroundWindow(HWND(focused as *mut _)) };
                return;
            }
            previous = Some(window);
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// Opens the app hidden and behind other windows.
#[cfg(target_os = "macos")]
fn t3_desktop_app_command() -> Result<Command> {
    let mut command = Command::new("/usr/bin/open");
    command.args(["-g", "-j", "-b", MACOS_APP_ID]);
    Ok(command)
}

/// Runs the program that T3 Code registers for its links, without a link.
#[cfg(windows)]
fn t3_desktop_app_command() -> Result<Command> {
    windows_registry::CURRENT_USER
        .open(r"Software\Classes\t3code\shell\open\command")
        .and_then(|key| key.get_string(""))
        .ok()
        .and_then(|command| Some(PathBuf::from(command.strip_prefix('"')?.split('"').next()?)))
        .filter(|program| program.is_file())
        .map(Command::new)
        .context("The T3 Code desktop app is not installed. Get it from https://t3.codes.")
}

/// Runs the menu entry of the app.
#[cfg(not(any(windows, target_os = "macos")))]
fn t3_desktop_app_command() -> Result<Command> {
    let folders =
        std::env::var_os("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let folders: Vec<_> = dirs::data_dir()
        .into_iter()
        .chain(std::env::split_paths(&folders))
        .map(|folder| folder.join("applications"))
        .collect();
    let exec = find_t3_menu_entry(&folders)
        .context("The T3 Code desktop app is not installed. Get it from https://t3.codes.")?;
    let mut command = Command::new("sh");
    command.args(["-c", &format!("exec {exec}")]);
    Ok(command)
}

/// Command of the T3 Code entry in the first of `folders` that has one.
/// T3 Code also adds a hidden entry for its links, whose program can be gone.
#[cfg(not(any(windows, target_os = "macos")))]
fn find_t3_menu_entry(folders: &[PathBuf]) -> Option<String> {
    let mut entries: Vec<_> = folders
        .iter()
        .flat_map(|folder| std::fs::read_dir(folder).into_iter().flatten().flatten())
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "desktop")
        })
        .filter_map(|path| t3_menu_entry_command(&std::fs::read_to_string(path).ok()?))
        .collect();
    // The sort keeps the folder order of entries that are equally visible.
    entries.sort_by_key(|(hidden, _)| *hidden);
    entries.into_iter().next().map(|(_, exec)| exec)
}

/// Whether a T3 Code desktop entry is hidden, and its command for `sh`.
#[cfg(not(any(windows, target_os = "macos")))]
fn t3_menu_entry_command(entry: &str) -> Option<(bool, String)> {
    let main = entry.split("\n[").next()?;
    let value = |key: &str| {
        main.lines()
            .find_map(|line| line.strip_prefix(key)?.trim_start().strip_prefix('='))
            .map(str::trim)
    };
    let opens_t3 = value("StartupWMClass") == Some("com.t3tools.T3Code")
        || value("MimeType")?
            .split(';')
            .any(|kind| kind == "x-scheme-handler/t3code");
    if !opens_t3 || value("Hidden") == Some("true") {
        return None;
    }
    // Field codes stand for links and files to open, and there are none.
    let exec = value("Exec")?
        .split(' ')
        .filter(|word| !(word.len() == 2 && word.starts_with('%') && *word != "%%"))
        .collect::<Vec<_>>()
        .join(" ")
        .replace("%%", "%")
        .replace(r"\\", r"\");
    let program = match exec.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next()?,
        None => exec.split(' ').next()?,
    };
    let installed = if program.contains('/') {
        Path::new(program).is_file()
    } else {
        find_program(program, &[]).is_some()
    };
    installed.then(|| (value("NoDisplay") == Some("true"), exec))
}

/// The installed `t3` command. A desktop launcher may start the dashboard with
/// a short PATH, so this also looks in the folders that T3 Code installs to.
pub(super) fn find_t3_command() -> Result<PathBuf> {
    let home = dirs::home_dir().unwrap_or_default();
    find_program(T3_COMMAND, &[home.join(".local/bin"), home.join(".t3/bin")]).ok_or_else(|| {
        anyhow!("The `t3` command is not installed. Install it in the settings of T3 Code.")
    })
}

/// Finds a program in PATH, and then in `folders`.
pub(crate) fn find_program(name: &str, folders: &[PathBuf]) -> Option<PathBuf> {
    std::env::var_os("PATH")
        .iter()
        .flat_map(std::env::split_paths)
        .chain(folders.iter().cloned())
        // A relative folder would run a program from the current folder.
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(name))
        .find(|program| program.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stopped_server_is_not_running() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(running_t3_server(home.path()), None);
        std::fs::create_dir(home.path().join("userdata")).unwrap();
        // The file stays after a crash.
        std::fs::write(
            home.path().join("userdata/server-runtime.json"),
            r#"{"origin":"http://127.0.0.1:1"}"#,
        )
        .unwrap();
        assert_eq!(running_t3_server(home.path()), None);
    }

    #[test]
    fn macos_app_is_found_by_its_identifier() {
        let folder = tempfile::tempdir().unwrap();
        let id = "com.example.app";
        assert!(!has_macos_app(folder.path(), id));
        assert!(!has_macos_app(&folder.path().join("missing"), id));
        let contents = folder.path().join("Example (Alpha).app/Contents");
        std::fs::create_dir_all(&contents).unwrap();
        std::fs::write(
            contents.join("Info.plist"),
            b"bplist00\x5fcom.example.app\x08",
        )
        .unwrap();
        assert!(has_macos_app(folder.path(), id));
        assert!(!has_macos_app(folder.path(), "com.example.other"));
    }

    #[test]
    fn launcher_that_fails_ends_the_wait() {
        let home = tempfile::tempdir().unwrap();
        let (shell, option) = if cfg!(windows) {
            ("cmd", "/c")
        } else {
            ("sh", "-c")
        };
        let wait = |script: &str| {
            let mut app = Command::new(shell).args([option, script]).spawn().unwrap();
            wait_for_t3_server(&mut app, home.path(), Duration::from_millis(600))
                .unwrap_err()
                .to_string()
        };
        assert!(wait("exit 1").contains("could not start"));
        // Another copy of the app exits, and the first one may still start.
        assert!(wait("exit 0").contains("too long"));
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn menu_entry_wins_over_the_link_handler() {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("t3 app");
        let program = program.to_str().unwrap();
        let write = |name: &str, text: String| {
            std::fs::write(folder.path().join(name), text).unwrap();
        };
        let find = || find_t3_menu_entry(&[folder.path().to_owned()]);
        let links = "MimeType=x-scheme-handler/t3code;";
        write(
            "handler.desktop",
            format!("[Desktop Entry]\nExec=\"{program}\" --links %U\nNoDisplay=true\n{links}\n"),
        );
        // The handler of an app that moved has no program.
        assert_eq!(find(), None);
        std::fs::write(program, "").unwrap();
        assert_eq!(find(), Some(format!("\"{program}\" --links")));
        write(
            "menu.desktop",
            format!(
                "[Desktop Entry]\nExec=\"{program}\" %U\n{links}\n[Desktop Action a]\nExec=x\n"
            ),
        );
        write(
            "other.desktop",
            format!("[Desktop Entry]\nExec=\"{program}\" --other\nMimeType=text/html;\n"),
        );
        assert_eq!(find(), Some(format!("\"{program}\"")));
    }
}
