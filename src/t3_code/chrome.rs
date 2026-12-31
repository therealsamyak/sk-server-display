//! Finds and starts the headless Chrome that draws the T3 Code interface.
//!
//! T3 Code installs one for the browser tabs of its server. Its desktop app
//! needs none, so an installed browser of the user can take its place. Windows
//! always has Microsoft Edge.

use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

use anyhow::{Context as _, Result};

const SHELL_PROGRAM: &str = if cfg!(windows) {
    "chrome-headless-shell.exe"
} else {
    "chrome-headless-shell"
};

pub(super) struct ChromeProcess {
    pub(super) child: Child,
    /// Takes DevTools commands. Chrome exits when this closes.
    pub(super) commands: Box<dyn Write + Send>,
    pub(super) replies: Box<dyn Read + Send>,
}

/// The newest headless Chrome that T3 Code installed, or else a browser of the user.
pub(super) fn find_headless_chrome(t3_home: &Path) -> Option<PathBuf> {
    find_t3_chrome(t3_home).or_else(|| {
        user_browser_paths()
            .into_iter()
            .find(|browser| browser.is_file())
    })
}

fn find_t3_chrome(t3_home: &Path) -> Option<PathBuf> {
    let list = |folder: &Path| {
        std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
    };
    list(&t3_home.join("tools/chrome-headless-shell"))
        .flat_map(|platform| list(&platform).collect::<Vec<_>>())
        .filter(|version| version.join(SHELL_PROGRAM).is_file())
        .max_by_key(|version| {
            let name = version.file_name().unwrap_or_default().to_string_lossy();
            name.split('.')
                .map(|part| part.parse::<u32>().unwrap_or(0))
                .collect::<Vec<_>>()
        })
        .map(|version| version.join(SHELL_PROGRAM))
}

#[cfg(windows)]
fn user_browser_paths() -> Vec<PathBuf> {
    const PROGRAMS: [&str; 2] = [
        r"Microsoft\Edge\Application\msedge.exe",
        r"Google\Chrome\Application\chrome.exe",
    ];
    let folders = ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from);
    folders
        .flat_map(|folder| PROGRAMS.map(|program| folder.join(program)))
        .collect()
}

#[cfg(target_os = "macos")]
fn user_browser_paths() -> Vec<PathBuf> {
    [
        "Google Chrome",
        "Microsoft Edge",
        "Chromium",
        "Brave Browser",
    ]
    .map(|name| PathBuf::from(format!("/Applications/{name}.app/Contents/MacOS/{name}")))
    .into()
}

#[cfg(not(any(windows, target_os = "macos")))]
fn user_browser_paths() -> Vec<PathBuf> {
    const PROGRAMS: [&str; 6] = [
        "google-chrome-stable",
        "google-chrome",
        "chromium",
        "chromium-browser",
        "microsoft-edge-stable",
        "brave",
    ];
    PROGRAMS
        .into_iter()
        .filter_map(|program| super::desktop_app::find_program(program, &[]))
        .collect()
}

/// Starts Chrome without a window. Its frames have `scale` pixels for each
/// window pixel, because they ignore the scale of an emulated display.
pub(super) fn start_headless_chrome(
    chrome: &Path,
    profile: &Path,
    scale: f32,
) -> Result<ChromeProcess> {
    let mut arguments: Vec<String> = [
        "--headless",
        "--remote-debugging-pipe",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-extensions",
        "--disable-sync",
    ]
    .map(str::to_owned)
    .into();
    arguments.push(format!("--user-data-dir={}", profile.display()));
    arguments.push(format!("--force-device-scale-factor={scale}"));
    spawn_with_devtools_pipe(chrome, arguments)
        .context("could not start the browser engine for T3 Code")
}

/// Chrome reads commands from file descriptor 3 and writes replies to 4.
#[cfg(unix)]
fn spawn_with_devtools_pipe(chrome: &Path, arguments: Vec<String>) -> Result<ChromeProcess> {
    let mut child = Command::new("sh")
        .args(["-c", r#"exec "$0" "$@" 3<&0 4>&1 </dev/null >/dev/null"#])
        .arg(chrome)
        .args(arguments)
        .arg("about:blank")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let commands = child.stdin.take().context("no browser input")?;
    let replies = child.stdout.take().context("no browser output")?;
    Ok(ChromeProcess {
        child,
        commands: Box::new(commands),
        replies: Box::new(replies),
    })
}

/// Chrome inherits the handles of both pipes and gets their numbers.
#[cfg(windows)]
#[expect(unsafe_code, reason = "std pipes have no option for inheritance")]
fn spawn_with_devtools_pipe(chrome: &Path, arguments: Vec<String>) -> Result<ChromeProcess> {
    use std::os::windows::io::{AsRawHandle as _, RawHandle};
    use windows::Win32::Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation};

    let inherit = |handle: RawHandle| {
        // SAFETY: the caller owns the open handle, and the call only sets a flag.
        unsafe { SetHandleInformation(HANDLE(handle), HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }
    };
    let (chrome_reads, commands) = std::io::pipe()?;
    let (replies, chrome_writes) = std::io::pipe()?;
    inherit(chrome_reads.as_raw_handle())?;
    inherit(chrome_writes.as_raw_handle())?;
    let mut command = Command::new(chrome);
    super::hide_console(&mut command);
    let child = command
        .args(arguments)
        .arg(format!(
            "--remote-debugging-io-pipes={},{}",
            chrome_reads.as_raw_handle() as usize,
            chrome_writes.as_raw_handle() as usize
        ))
        .arg("about:blank")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    // The ends of Chrome close here, so a closed Chrome ends the replies.
    Ok(ChromeProcess {
        child,
        commands: Box::new(commands),
        replies: Box::new(replies),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newest_installed_chrome_wins_by_number() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(find_t3_chrome(home.path()), None);
        let versions = home.path().join("tools/chrome-headless-shell/linux64");
        for version in ["99.0.1.2", "158.0.10.3", "158.0.9.200"] {
            std::fs::create_dir_all(versions.join(version)).unwrap();
            std::fs::write(versions.join(version).join(SHELL_PROGRAM), "").unwrap();
        }
        // An interrupted download has no program.
        std::fs::create_dir_all(versions.join("160.0.0.0")).unwrap();
        assert_eq!(
            find_t3_chrome(home.path()),
            Some(versions.join("158.0.10.3").join(SHELL_PROGRAM))
        );
    }

    /// Starts the browser of this computer, so a computer without one skips it.
    #[test]
    fn installed_browser_replies_on_its_pipe() {
        let home = dirs::home_dir().unwrap_or_default().join(".t3");
        let Some(chrome) = find_headless_chrome(&home) else {
            return;
        };
        let profile = tempfile::tempdir().unwrap();
        let mut process = start_headless_chrome(&chrome, profile.path(), 1.).unwrap();
        process
            .commands
            .write_all(b"{\"id\":1,\"method\":\"Browser.getVersion\"}\0")
            .unwrap();
        let mut reply = Vec::new();
        std::io::BufRead::read_until(&mut std::io::BufReader::new(process.replies), 0, &mut reply)
            .unwrap();
        assert!(String::from_utf8_lossy(&reply).contains("protocolVersion"));
        // A crashed dashboard also closes the pipe.
        drop(process.commands);
        process.child.wait().unwrap();
    }
}
