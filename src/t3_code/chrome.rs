//! Finds and starts the headless Chrome that draws the T3 Code interface.
//!
//! T3 Code installs one for the browser tabs of its server. Its desktop app
//! needs none, so an installed browser of the user can take its place. Windows
//! always has Microsoft Edge.

use std::{
    io::{PipeReader, PipeWriter},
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
    pub(super) commands: PipeWriter,
    pub(super) replies: PipeReader,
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
    let arguments = [
        "--headless",
        "--remote-debugging-pipe",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-extensions",
        "--disable-sync",
        &format!("--user-data-dir={}", profile.display()),
        &format!("--force-device-scale-factor={scale}"),
        "about:blank",
    ];
    let (chrome_reads, commands) = std::io::pipe()?;
    let (replies, chrome_writes) = std::io::pipe()?;
    // The ends of Chrome close here after the start, so a closed Chrome ends the replies.
    let child = spawn_with_devtools_pipes(chrome, &arguments, chrome_reads, chrome_writes)
        .context("could not start the browser engine for T3 Code")?;
    Ok(ChromeProcess {
        child,
        commands,
        replies,
    })
}

/// Chrome reads commands from file descriptor 3 and writes replies to 4.
#[cfg(unix)]
fn spawn_with_devtools_pipes(
    chrome: &Path,
    arguments: &[&str],
    chrome_reads: PipeReader,
    chrome_writes: PipeWriter,
) -> Result<Child> {
    let child = Command::new("sh")
        .args(["-c", r#"exec "$0" "$@" 3<&0 4>&1 </dev/null >/dev/null"#])
        .arg(chrome)
        .args(arguments)
        .stdin(chrome_reads)
        .stdout(chrome_writes)
        .stderr(Stdio::null())
        .spawn()?;
    Ok(child)
}

/// Chrome inherits the handles of both pipes and gets their numbers.
#[cfg(windows)]
#[expect(unsafe_code, reason = "std pipes have no option for inheritance")]
#[expect(
    clippy::needless_pass_by_value,
    reason = "the pipe ends must close after the start"
)]
fn spawn_with_devtools_pipes(
    chrome: &Path,
    arguments: &[&str],
    chrome_reads: PipeReader,
    chrome_writes: PipeWriter,
) -> Result<Child> {
    use std::os::windows::io::AsRawHandle as _;
    use windows::Win32::Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation};

    let handles = [chrome_reads.as_raw_handle(), chrome_writes.as_raw_handle()];
    for handle in handles {
        // SAFETY: the open pipe ends own the handles, and the call only sets a flag.
        unsafe {
            SetHandleInformation(HANDLE(handle), HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT)
        }?;
    }
    let [reads, writes] = handles.map(|handle| handle as usize);
    let mut command = Command::new(chrome);
    super::hide_console(&mut command);
    let child = command
        .arg(format!("--remote-debugging-io-pipes={reads},{writes}"))
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(child)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead as _, BufReader, Write as _};

    #[test]
    fn newest_installed_chrome_wins_by_number() {
        let home = tempfile::tempdir().unwrap();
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
        let command = b"{\"id\":1,\"method\":\"Browser.getVersion\"}\0";
        process.commands.write_all(command).unwrap();
        let mut reply = Vec::new();
        let mut replies = BufReader::new(process.replies);
        replies.read_until(0, &mut reply).unwrap();
        assert!(String::from_utf8_lossy(&reply).contains("protocolVersion"));
        // A crashed dashboard also closes the pipe.
        drop(process.commands);
        process.child.wait().unwrap();
    }
}
