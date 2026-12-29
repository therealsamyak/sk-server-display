//! Runs the installed T3 Code interface without a window.
//!
//! T3 Code serves its full interface from its local server, and it installs a
//! headless Chrome for its own browser tabs. This module opens the interface in
//! that Chrome, streams its frames, and sends it input. Chrome listens on a
//! private pipe and not on a port, so no other program can use the session.

use std::{
    io::{BufRead as _, BufReader, ErrorKind, Write as _},
    path::{Path, PathBuf},
    process::{ChildStdout, Command, Stdio},
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use base64::{Engine as _, prelude::BASE64_STANDARD};
use gpui::{CursorStyle, RenderImage};
use image::{Frame, ImageFormat};
use serde_json::{Value, json};

/// Page function that reports to [`T3Screen`]. See `t3_code_page.js`.
const PAGE_BINDING: &str = "tellStatusDisplay";
const PAGE_SCRIPT: &str = include_str!("t3_code_page.js");
const SERVER_TIMEOUT: Duration = Duration::from_secs(3);
/// High enough to keep small text sharp.
const FRAME_JPEG_QUALITY: u32 = 92;

pub(crate) enum T3ScreenEvent {
    /// The interface loaded, for the first time or again. It sends frames after
    /// [`T3Screen::resize`].
    Opened,
    /// [`T3Screen::take_frame`] has a new frame.
    FrameReady,
    CursorChanged(CursorStyle),
    TextCopied(String),
    LinkOpened(String),
    /// The interface could not open or stopped, with the reason for the user.
    Stopped(String),
}

type FrameSlot = Arc<Mutex<Option<Arc<RenderImage>>>>;

/// The T3 Code interface in a headless Chrome. Dropping it closes Chrome.
pub(crate) struct T3Screen {
    commands: mpsc::Sender<Value>,
    page: Arc<OnceLock<String>>,
    frame: FrameSlot,
    scale: f32,
}

impl T3Screen {
    /// Opens the interface on another thread, which reports through the receiver.
    /// Its frames have `scale` pixels for each window pixel.
    pub(crate) fn open(scale: f32) -> (Self, async_channel::Receiver<T3ScreenEvent>) {
        let (events, receiver) = async_channel::unbounded();
        let (commands, queued) = mpsc::channel();
        let screen = Self {
            commands: commands.clone(),
            page: Arc::default(),
            frame: FrameSlot::default(),
            scale,
        };
        let page = screen.page.clone();
        let frame = screen.frame.clone();
        std::thread::spawn(move || {
            let reason = match run_t3_screen(scale, commands, queued, page, frame, &events) {
                Ok(()) => "T3 Code stopped.".to_owned(),
                Err(error) => format!("{error:#}"),
            };
            // The window may be closed already.
            events.try_send(T3ScreenEvent::Stopped(reason)).ok();
        });
        (screen, receiver)
    }

    /// The newest frame, unless it was taken before.
    pub(crate) fn take_frame(&self) -> Option<Arc<RenderImage>> {
        lock_frame(&self.frame).take()
    }

    /// Sends a Chrome DevTools command to the page, without waiting for a reply.
    pub(crate) fn send(&self, method: &str, params: Value) {
        if let Some(page) = self.page.get() {
            self.commands.send(page_command(page, method, params)).ok();
        }
    }

    pub(crate) fn scale(&self) -> f32 {
        self.scale
    }

    /// Sets the size in window pixels, and streams frames of that size.
    pub(crate) fn resize(&self, width: u32, height: u32) {
        let scale = self.scale;
        self.send(
            "Emulation.setDeviceMetricsOverride",
            json!({"width": width, "height": height, "deviceScaleFactor": 0, "mobile": false}),
        );
        // Chrome declines a new frame size while it streams.
        self.send("Page.stopScreencast", json!({}));
        self.send(
            "Page.startScreencast",
            json!({
                "format": "jpeg",
                "quality": FRAME_JPEG_QUALITY,
                "maxWidth": (width as f32 * scale).ceil() as u32,
                "maxHeight": (height as f32 * scale).ceil() as u32,
            }),
        );
    }

    /// Pastes text or an image as if the user pasted it in the page.
    pub(crate) fn paste(&self, text: Option<String>, image: Option<(&str, &[u8])>) {
        let image =
            image.map(|(kind, bytes)| json!({"kind": kind, "data": BASE64_STANDARD.encode(bytes)}));
        let content = json!({"text": text, "image": image});
        self.send(
            "Runtime.evaluate",
            json!({"expression": format!("pasteFromStatusDisplay({content})")}),
        );
    }
}

impl Drop for T3Screen {
    fn drop(&mut self) {
        // A normal exit saves the sign-in for the next start.
        self.commands
            .send(json!({"id": next_command_id(), "method": "Browser.close"}))
            .ok();
    }
}

fn lock_frame(frame: &FrameSlot) -> std::sync::MutexGuard<'_, Option<Arc<RenderImage>>> {
    frame.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Chrome declines a command with the ID of one that still runs.
fn next_command_id() -> u64 {
    static LAST_ID: AtomicU64 = AtomicU64::new(0);
    LAST_ID.fetch_add(1, Ordering::Relaxed) + 1
}

/// A command whose reply nothing waits for. An error is only logged.
fn page_command(page: &str, method: &str, params: Value) -> Value {
    json!({"id": next_command_id(), "sessionId": page, "method": method, "params": params})
}

fn run_t3_screen(
    scale: f32,
    commands: mpsc::Sender<Value>,
    queued: mpsc::Receiver<Value>,
    page: Arc<OnceLock<String>>,
    frame: FrameSlot,
    events: &async_channel::Sender<T3ScreenEvent>,
) -> Result<()> {
    let t3_home = std::env::var_os("T3CODE_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(dirs::home_dir()?.join(".t3")))
        .context("no home folder")?;
    let origin = running_t3_server(&t3_home)?;
    let chrome = find_headless_chrome(&t3_home).context(
        "T3 Code has not installed its browser yet. Open a browser tab in T3 Code once, then try again.",
    )?;
    let profile = private_chrome_profile()?;
    // Chrome reads commands from file descriptor 3 and writes replies to 4.
    let mut child = Command::new("sh")
        .args(["-c", r#"exec "$0" "$@" 3<&0 4>&1 </dev/null >/dev/null"#])
        .arg(chrome)
        .args(["--remote-debugging-pipe", "--no-first-run"])
        .arg(format!("--user-data-dir={}", profile.display()))
        // Frames ignore the scale of an emulated display.
        .arg(format!("--force-device-scale-factor={scale}"))
        .arg("about:blank")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("could not start the browser of T3 Code")?;
    let mut stdin = child.stdin.take().context("no browser input")?;
    let stdout = child.stdout.take().context("no browser output")?;
    // A full pipe must not block the dashboard, so another thread writes to it.
    std::thread::spawn(move || {
        for command in queued {
            let mut message = command.to_string().into_bytes();
            message.push(0);
            if stdin.write_all(&message).is_err() {
                return;
            }
        }
    });
    let mut chrome = ChromePipe {
        commands,
        replies: BufReader::new(stdout),
        page: None,
        frame,
        events: events.clone(),
    };
    let result = chrome.open_t3_page(&origin).and_then(|session| {
        page.set(session).ok();
        while let Some(message) = chrome.read_message()? {
            // A page that is still loading cannot stream frames.
            if message["method"] == "Page.domContentEventFired" {
                events.try_send(T3ScreenEvent::Opened).ok();
            }
            chrome.handle_page_event(&message)?;
        }
        Ok(())
    });
    if result.is_err() {
        // Chrome may still run, for example after its page crashed.
        child.kill().ok();
    }
    child.wait().ok();
    result
}

/// Origin of the running T3 Code server, from the state file that it keeps.
fn running_t3_server(t3_home: &Path) -> Result<String> {
    const NOT_RUNNING: &str = "T3 Code is not running. Start it, then try again.";
    let state = std::fs::read(t3_home.join("userdata/server-runtime.json"))
        .map_err(|_| anyhow!(NOT_RUNNING))?;
    let origin = serde_json::from_slice::<Value>(&state)?["origin"]
        .as_str()
        .context("T3 Code did not report its address")?
        .to_owned();
    ureq::get(format!("{origin}/api/auth/session"))
        .config()
        .timeout_global(Some(SERVER_TIMEOUT))
        .build()
        .call()
        .map_err(|_| anyhow!(NOT_RUNNING))?;
    Ok(origin)
}

/// The newest headless Chrome that T3 Code installed.
fn find_headless_chrome(t3_home: &Path) -> Option<PathBuf> {
    let list = |folder: &Path| {
        std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
    };
    list(&t3_home.join("tools/chrome-headless-shell"))
        .flat_map(|platform| list(&platform).collect::<Vec<_>>())
        .filter(|version| version.join("chrome-headless-shell").is_file())
        .max_by_key(|version| {
            let name = version.file_name().unwrap_or_default().to_string_lossy();
            name.split('.')
                .map(|part| part.parse::<u32>().unwrap_or(0))
                .collect::<Vec<_>>()
        })
        .map(|version| version.join("chrome-headless-shell"))
}

/// Browser profile that keeps the T3 Code sign-in. Only the user can read it.
fn private_chrome_profile() -> Result<PathBuf> {
    let profile = dirs::data_local_dir()
        .context("no local data folder")?
        .join("server-status-display/t3-code-browser");
    std::fs::create_dir_all(&profile).context("could not create the T3 Code profile folder")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(0o700))
            .context("could not protect the T3 Code profile folder")?;
    }
    Ok(profile)
}

/// One-time link that signs this display in, from the installed `t3` command.
fn t3_pairing_url(origin: &str) -> Result<String> {
    let home = dirs::home_dir().unwrap_or_default();
    // A desktop launcher may start the display with a short PATH.
    for t3 in [
        PathBuf::from("t3"),
        home.join(".local/bin/t3"),
        home.join(".t3/bin/t3"),
    ] {
        let output = match Command::new(t3)
            .args(["auth", "pairing", "create", "--json", "--ttl", "5m"])
            .args(["--label", "Server Status Display", "--base-url", origin])
            .stdin(Stdio::null())
            .output()
        {
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            output => output.context("could not run the `t3` command")?,
        };
        // The output holds a credential, so errors never include it.
        ensure!(
            output.status.success(),
            "T3 Code did not let this display sign in"
        );
        return serde_json::from_slice::<Value>(&output.stdout)
            .ok()
            .and_then(|pairing| Some(pairing["pairUrl"].as_str()?.to_owned()))
            .context("T3 Code did not return a sign-in link");
    }
    bail!("The `t3` command is not installed")
}

struct ChromePipe {
    commands: mpsc::Sender<Value>,
    replies: BufReader<ChildStdout>,
    page: Option<String>,
    frame: FrameSlot,
    events: async_channel::Sender<T3ScreenEvent>,
}

impl ChromePipe {
    /// Opens the interface and returns the session ID of its page.
    fn open_t3_page(&mut self, origin: &str) -> Result<String> {
        let target = self.call("Target.createTarget", json!({"url": "about:blank"}))?;
        let attached = self.call(
            "Target.attachToTarget",
            json!({"targetId": target["targetId"], "flatten": true}),
        )?;
        let page = attached["sessionId"]
            .as_str()
            .context("the browser did not open a page")?
            .to_owned();
        self.page = Some(page.clone());
        self.call("Page.enable", json!({}))?;
        self.call("Runtime.enable", json!({}))?;
        self.call("Runtime.addBinding", json!({"name": PAGE_BINDING}))?;
        self.call(
            "Page.addScriptToEvaluateOnNewDocument",
            json!({"source": PAGE_SCRIPT}),
        )?;
        self.call(
            "Emulation.setFocusEmulationEnabled",
            json!({"enabled": true}),
        )?;
        // The dashboard is dark, so T3 Code follows it when its theme is System.
        self.call(
            "Emulation.setEmulatedMedia",
            json!({"features": [{"name": "prefers-color-scheme", "value": "dark"}]}),
        )?;
        // Ask for the session before the interface opens. Without a sign-in it
        // moves to its pairing page, and then ignores the token of a new link.
        self.call(
            "Page.navigate",
            json!({"url": format!("{origin}/api/auth/session")}),
        )?;
        let session = self.call(
            "Runtime.evaluate",
            json!({
                "expression": "fetch(location.href).then(reply => reply.json()).then(session => session.authenticated)",
                "awaitPromise": true,
                "returnByValue": true,
            }),
        )?;
        let url = if session["result"]["value"] == true {
            origin.to_owned()
        } else {
            t3_pairing_url(origin)?
        };
        self.call("Page.navigate", json!({"url": url}))?;
        Ok(page)
    }

    /// Sends a command and waits for its result.
    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = next_command_id();
        let mut command = json!({"id": id, "method": method, "params": params});
        if let Some(page) = &self.page {
            command["sessionId"] = json!(page);
        }
        self.commands.send(command).ok();
        while let Some(mut message) = self.read_message()? {
            if message["id"] != id {
                self.handle_page_event(&message)?;
            } else if let Some(error) = message["error"]["message"].as_str() {
                bail!("The browser of T3 Code failed at {method}: {error}");
            } else {
                return Ok(message["result"].take());
            }
        }
        bail!("The browser of T3 Code stopped at {method}")
    }

    /// The next message, or `None` after Chrome closed.
    fn read_message(&mut self) -> Result<Option<Value>> {
        let mut message = Vec::new();
        self.replies.read_until(0, &mut message)?;
        if message.pop() != Some(0) {
            return Ok(None);
        }
        Ok(Some(serde_json::from_slice(&message)?))
    }

    fn tell_page(&self, method: &str, params: Value) {
        if let Some(page) = &self.page {
            self.commands.send(page_command(page, method, params)).ok();
        }
    }

    fn handle_page_event(&mut self, message: &Value) -> Result<()> {
        let params = &message["params"];
        match message["method"].as_str() {
            Some("Page.screencastFrame") => {
                let frame = params["data"].as_str().context("empty frame")?;
                let frame = decode_t3_frame(&BASE64_STANDARD.decode(frame)?)?;
                // Without room for a second frame, a slow dashboard skips frames.
                if lock_frame(&self.frame).replace(frame).is_none() {
                    self.events.try_send(T3ScreenEvent::FrameReady).ok();
                }
                self.tell_page(
                    "Page.screencastFrameAck",
                    json!({"sessionId": params["sessionId"]}),
                );
            }
            // An open dialog stops the page. Decline a question that nobody can see.
            Some("Page.javascriptDialogOpening") => self.tell_page(
                "Page.handleJavaScriptDialog",
                json!({"accept": params["type"] != "confirm" && params["type"] != "prompt"}),
            ),
            Some("Runtime.bindingCalled") if params["name"] == PAGE_BINDING => {
                let report = params["payload"].as_str().unwrap_or_default();
                if let Some(event) = page_report_event(report) {
                    self.events.try_send(event).ok();
                }
            }
            Some("Inspector.targetCrashed") => bail!("T3 Code stopped working."),
            _ => {
                if let Some(error) = message["error"]["message"].as_str() {
                    log::warn!("the browser of T3 Code declined a command: {error}");
                }
            }
        }
        Ok(())
    }
}

/// Converts a JPEG frame to a GPUI image. GPUI images are BGRA.
fn decode_t3_frame(jpeg: &[u8]) -> Result<Arc<RenderImage>> {
    let mut pixels = image::load_from_memory_with_format(jpeg, ImageFormat::Jpeg)?.into_rgba8();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Ok(Arc::new(RenderImage::new(vec![Frame::new(pixels)])))
}

fn page_report_event(report: &str) -> Option<T3ScreenEvent> {
    let report = serde_json::from_str::<Value>(report).ok()?;
    let value = report["value"].as_str()?;
    match report["kind"].as_str()? {
        "cursor" => Some(T3ScreenEvent::CursorChanged(css_cursor_style(value))),
        "copy" => Some(T3ScreenEvent::TextCopied(value.to_owned())),
        "open" => {
            let link = url::Url::parse(value).ok()?;
            matches!(link.scheme(), "http" | "https" | "mailto")
                .then(|| T3ScreenEvent::LinkOpened(link.into()))
        }
        _ => None,
    }
}

fn css_cursor_style(cursor: &str) -> CursorStyle {
    match cursor {
        "text" => CursorStyle::IBeam,
        "pointer" => CursorStyle::PointingHand,
        "grab" => CursorStyle::OpenHand,
        "grabbing" | "move" => CursorStyle::ClosedHand,
        "crosshair" => CursorStyle::Crosshair,
        "not-allowed" => CursorStyle::OperationNotAllowed,
        "ew-resize" | "e-resize" | "w-resize" => CursorStyle::ResizeLeftRight,
        "ns-resize" | "n-resize" | "s-resize" => CursorStyle::ResizeUpDown,
        "col-resize" => CursorStyle::ResizeColumn,
        "row-resize" => CursorStyle::ResizeRow,
        _ => CursorStyle::Arrow,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newest_installed_chrome_wins_by_number() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(find_headless_chrome(home.path()), None);
        let versions = home.path().join("tools/chrome-headless-shell/linux64");
        for version in ["99.0.1.2", "158.0.10.3", "158.0.9.200"] {
            std::fs::create_dir_all(versions.join(version)).unwrap();
            std::fs::write(versions.join(version).join("chrome-headless-shell"), "").unwrap();
        }
        // An interrupted download has no program.
        std::fs::create_dir_all(versions.join("160.0.0.0")).unwrap();
        assert_eq!(
            find_headless_chrome(home.path()),
            Some(versions.join("158.0.10.3/chrome-headless-shell"))
        );
    }

    #[test]
    fn missing_or_stopped_server_asks_to_start_t3_code() {
        let home = tempfile::tempdir().unwrap();
        let error = running_t3_server(home.path()).unwrap_err();
        assert!(error.to_string().contains("not running"));
        std::fs::create_dir(home.path().join("userdata")).unwrap();
        std::fs::write(
            home.path().join("userdata/server-runtime.json"),
            r#"{"origin":"http://127.0.0.1:1"}"#,
        )
        .unwrap();
        let error = running_t3_server(home.path()).unwrap_err();
        assert!(error.to_string().contains("not running"));
    }

    #[test]
    fn page_opens_only_web_and_mail_links() {
        let opens = |link: &str| {
            let report = json!({"kind": "open", "value": link}).to_string();
            matches!(
                page_report_event(&report),
                Some(T3ScreenEvent::LinkOpened(_))
            )
        };
        assert!(opens("https://example.com/"));
        assert!(opens("mailto:someone@example.com"));
        assert!(!opens("file:///etc/passwd"));
        assert!(!opens("not a link"));
    }

    #[test]
    fn frames_are_bgra() {
        let mut jpeg = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(8, 8, image::Rgb([255, 0, 0]))
            .write_to(&mut jpeg, ImageFormat::Jpeg)
            .unwrap();
        let image = decode_t3_frame(jpeg.get_ref()).unwrap();
        let pixel = &image.as_bytes(0).unwrap()[..4];
        assert!(pixel[0] < 10 && pixel[2] > 245 && pixel[3] == 255);
    }
}
