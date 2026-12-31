//! Runs the app on the current desktop. Windows and macOS have no nested
//! compositor, so the app uses the primary display.

use std::{
    ffi::OsStr,
    fs,
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

use anyhow::{Context as _, Result, ensure};

use super::process::Process;

pub(super) struct Session;

impl Session {
    pub(super) fn start(width: Option<u32>, height: Option<u32>) -> Result<Self> {
        ensure!(
            width.is_none() && height.is_none(),
            "--width and --height set the size of the nested Linux display. \
             This platform uses the primary display."
        );
        Ok(Self)
    }

    #[expect(
        clippy::unused_self,
        reason = "the Linux session adds its Wayland environment"
    )]
    pub(super) fn command(&self, program: impl AsRef<OsStr>) -> Command {
        let mut command = Command::new(program);
        command.stdout(Stdio::null()).stderr(Stdio::null());
        command
    }

    pub(super) fn screenshot(&self, out: &Path, key: &str) -> Result<()> {
        let staging = tempfile::tempdir_in(out)?;
        let image = staging.path().join("screenshot.png");
        let mut process = Process::spawn(&mut capture_command(self, &image))?;
        let status = process
            .wait_for(Duration::from_secs(30))?
            .context("the screen capture timed out")?;
        ensure!(status.success(), "the screen capture failed with {status}");
        fs::rename(image, out.join(format!("{key}-steady.png")))
            .context("could not publish the benchmark screenshot")
    }
}

#[cfg(target_os = "macos")]
fn capture_command(session: &Session, image: &Path) -> Command {
    let mut command = session.command("screencapture");
    command.arg("-x").arg(image);
    command
}

#[cfg(target_os = "windows")]
fn capture_command(session: &Session, image: &Path) -> Command {
    // Without DPI awareness, Windows reports a scaled size for the display.
    const SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type -Namespace Bench -Name Display -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();'
[void][Bench.Display]::SetProcessDPIAware()
$bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$bitmap = New-Object System.Drawing.Bitmap $bounds.Width, $bounds.Height
$graphics = [System.Drawing.Graphics]::FromImage($bitmap)
$graphics.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
$bitmap.Save($env:STATUS_BENCH_SCREENSHOT)
"#;
    let mut command = session.command("powershell.exe");
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .env("STATUS_BENCH_SCREENSHOT", image);
    command
}
