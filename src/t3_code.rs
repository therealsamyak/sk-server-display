//! Runs the installed T3 Code interface without a window.
//!
//! T3 Code serves its full interface from its local server, and it installs a
//! headless Chrome for its own browser tabs. This module opens the interface in
//! that Chrome, streams its frames, and sends it input. Chrome listens on a
//! private pipe and not on a port, so no other program can use the session.

mod chrome;
mod desktop_app;

use std::{
    io::{BufRead as _, BufReader, Read, Write as _},
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
};

use anyhow::{Context as _, Result, bail, ensure};
use base64::{Engine as _, prelude::BASE64_STANDARD};
use gpui::{CursorStyle, RenderImage};
use image::{Frame, ImageFormat};
use serde_json::{Value, json};

use chrome::{ChromeProcess, find_headless_chrome, start_headless_chrome};
use desktop_app::{find_t3_command, open_t3_server};

/// Page function that reports to [`T3Screen`]. See `t3_code_page.js`.
const PAGE_BINDING: &str = "tellStatusDisplay";
const PAGE_SCRIPT: &str = include_str!("t3_code_page.js");
/// High enough to keep small text sharp.
const FRAME_JPEG_QUALITY: u32 = 92;

pub(crate) enum T3ScreenEvent {
    /// T3 Code did not run, so its desktop app starts now.
    AppStarting,
    /// The interface loaded, for the first time or again. It sends frames after
    /// [`T3Screen::resize`].
    Opened,
    /// [`T3Screen::take_frame`] has a new frame.
    FrameReady,
    CursorChanged(CursorStyle),
    TextCopied(String),
    LinkOpened(String),
    /// The page asks for files. Answer with [`T3Screen::attach_files`].
    FilesRequested(FileRequest),
    /// The interface could not open or stopped, with the reason for the user.
    Stopped(String),
}

/// A file input of the page that waits for files.
#[derive(Clone, Copy)]
pub(crate) struct FileRequest {
    pub(crate) multiple: bool,
    input: i64,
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

    /// Gives the chosen files to a file input of the page.
    pub(crate) fn attach_files(&self, request: FileRequest, files: &[PathBuf]) {
        self.send(
            "DOM.setFileInputFiles",
            json!({"files": files, "backendNodeId": request.input}),
        );
    }

    /// Drops files on the page at a position in window pixels.
    pub(crate) fn drop_files(&self, x: f32, y: f32, files: &[PathBuf]) {
        for kind in ["dragEnter", "dragOver", "drop"] {
            self.send(
                "Input.dispatchDragEvent",
                json!({
                    "type": kind,
                    "x": x,
                    "y": y,
                    // 1 allows a copy.
                    "data": {"items": [], "files": files, "dragOperationsMask": 1},
                }),
            );
        }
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
    let chrome = find_headless_chrome(&t3_home).context(
        "No browser engine found. Open a browser tab in T3 Code once, or install Google Chrome, then try again.",
    )?;
    let origin = open_t3_server(&t3_home, || {
        events.try_send(T3ScreenEvent::AppStarting).ok();
    })?;
    let profile = private_chrome_profile()?;
    let ChromeProcess {
        mut child,
        commands: mut stdin,
        replies,
    } = start_headless_chrome(&chrome, &profile, scale)?;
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
        replies: BufReader::new(replies),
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

/// Keeps Windows from opening a console window for a command.
fn hide_console(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(not(windows))]
    let _ = command;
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
    let mut command = Command::new(find_t3_command()?);
    hide_console(&mut command);
    let output = command
        .args(["auth", "pairing", "create", "--json", "--ttl", "5m"])
        .args(["--label", "Server Status Display", "--base-url", origin])
        .stdin(Stdio::null())
        .output()
        .context("could not run the `t3` command")?;
    // The output holds a credential, so errors never include it.
    ensure!(
        output.status.success(),
        "T3 Code did not let this display sign in"
    );
    serde_json::from_slice::<Value>(&output.stdout)
        .ok()
        .and_then(|pairing| Some(pairing["pairUrl"].as_str()?.to_owned()))
        .context("T3 Code did not return a sign-in link")
}

struct ChromePipe {
    commands: mpsc::Sender<Value>,
    replies: BufReader<Box<dyn Read + Send>>,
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
            "Page.setInterceptFileChooserDialog",
            json!({"enabled": true}),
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
            Some("Page.fileChooserOpened") => {
                if let Some(input) = params["backendNodeId"].as_i64() {
                    let request = FileRequest {
                        multiple: params["mode"] == "selectMultiple",
                        input,
                    };
                    self.events
                        .try_send(T3ScreenEvent::FilesRequested(request))
                        .ok();
                }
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
