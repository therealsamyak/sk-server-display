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
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, bail, ensure};
use base64::{Engine as _, prelude::BASE64_STANDARD};
use gpui::{CursorStyle, RenderImage};
use serde_json::{Value, json};

use chrome::{ChromeProcess, find_headless_chrome, start_headless_chrome};
#[cfg(target_os = "linux")]
pub(crate) use desktop_app::find_program;
use desktop_app::{find_t3_command, open_t3_server, running_t3_server};

/// Page function that reports to [`T3Screen`]. See `t3_code_page.js`.
const PAGE_BINDING: &str = "tellStatusDisplay";
const PAGE_SCRIPT: &str = include_str!("t3_code_page.js");
/// High enough to keep small text sharp.
const FRAME_JPEG_QUALITY: u32 = 92;
/// Longest wait for the browser of an earlier screen to save its profile.
const PROFILE_WAIT: Duration = Duration::from_secs(3);

pub(crate) enum T3ScreenEvent {
    /// T3 Code did not run, so its desktop app starts now.
    AppStarting,
    /// The interface loads, for the first time or again. It has no frames until
    /// the user can use it.
    Loading,
    /// [`T3Screen::take_frame`] has a new frame of the usable interface.
    FrameReady,
    /// The server of a kept interface stopped or moved, so open the interface again.
    ServerGone,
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

/// The T3 Code interface in a headless Chrome. Dropping it closes Chrome.
pub(crate) struct T3Screen {
    page: PageLink,
    events: async_channel::Sender<T3ScreenEvent>,
}

impl T3Screen {
    /// Opens the interface on another thread, which reports through the receiver.
    /// Its frames have `scale` pixels for each window pixel. It sends them after
    /// [`Self::resize`].
    pub(crate) fn open(scale: f32) -> (Self, async_channel::Receiver<T3ScreenEvent>) {
        let (events, receiver) = async_channel::unbounded();
        let (commands, queued) = mpsc::channel();
        let page = PageLink {
            commands,
            state: Arc::default(),
            scale,
        };
        let screen = Self {
            page: page.clone(),
            events: events.clone(),
        };
        std::thread::spawn(move || {
            let reason = match run_t3_screen(page, queued, &events) {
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
        self.page.state().frame.take()
    }

    /// Sends a Chrome DevTools command to the page, without waiting for a reply.
    pub(crate) fn send(&self, method: &str, params: Value) {
        self.page.send(method, params);
    }

    pub(crate) fn scale(&self) -> f32 {
        self.page.scale
    }

    /// Sets the size in window pixels.
    pub(crate) fn resize(&self, width: u32, height: u32) {
        self.page.state().size = Some((width, height));
        self.page.send_size();
        self.page.restart_frames();
    }

    /// Stops the frames. The page keeps its state, but it no longer has the focus.
    pub(crate) fn hide(&self) {
        self.page.state().hidden = true;
        self.page.restart_frames();
        self.page.send_focus();
    }

    /// Pause the hidden tab's timers and rendering, never the T3 server.
    /// A page still opening must be able to finish its sign-in.
    pub(crate) fn pause_hidden_page(&self) {
        let mut state = self.page.state();
        if state.hidden && state.usable && !state.frozen {
            state.frozen = self
                .page
                .send_command(
                    &state,
                    "Page.setWebLifecycleState",
                    json!({"state": "frozen"}),
                )
                .is_some();
        }
    }

    /// Sends frames again after [`Self::hide`], if the server still runs.
    pub(crate) fn show(&self) {
        let origin = {
            let mut state = self.page.state();
            state.hidden = false;
            if std::mem::take(&mut state.frozen) {
                self.page.send_command(
                    &state,
                    "Page.setWebLifecycleState",
                    json!({"state": "active"}),
                );
                // An active tab can still be hidden and throttle its timers.
                self.page
                    .send_command(&state, "Page.bringToFront", json!({}));
            }
            state.origin.clone()
        };
        self.page.send_focus();
        self.page.restart_frames();
        // Without an origin, the interface still opens.
        let Some(origin) = origin else { return };
        let events = self.events.clone();
        std::thread::spawn(move || {
            let server = t3_home_folder().and_then(|home| running_t3_server(&home));
            if server != Some(origin) {
                events.try_send(T3ScreenEvent::ServerGone).ok();
            }
        });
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
        self.page
            .commands
            .send(json!({"id": next_command_id(), "method": "Browser.close"}))
            .ok();
    }
}

/// The page in Chrome, as the window and the thread that reads from Chrome share it.
#[derive(Clone)]
struct PageLink {
    commands: mpsc::Sender<Value>,
    state: Arc<Mutex<PageState>>,
    scale: f32,
}

#[derive(Default)]
struct PageState {
    /// DevTools session of the page, once Chrome has one.
    session: Option<String>,
    /// Origin of the T3 Code server, once the page shows its interface.
    origin: Option<String>,
    /// Size in window pixels.
    size: Option<(u32, u32)>,
    /// The user can use the page, so it streams frames. Until then it has only a
    /// splash or less.
    usable: bool,
    /// The user closed the window, and the page waits for the next opening.
    hidden: bool,
    frozen: bool,
    frame: Option<Arc<RenderImage>>,
}

impl PageLink {
    fn state(&self) -> MutexGuard<'_, PageState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn send(&self, method: &str, params: Value) {
        self.send_command(&self.state(), method, params);
    }

    /// Returns the ID of the command, unless the page is not open yet.
    fn send_command(&self, state: &PageState, method: &str, params: Value) -> Option<u64> {
        let session = state.session.as_ref()?;
        let id = next_command_id();
        self.commands
            .send(json!({"id": id, "sessionId": session, "method": method, "params": params}))
            .ok()?;
        Some(id)
    }

    fn send_size(&self) {
        let state = self.state();
        if let Some((width, height)) = state.size {
            self.send_command(
                &state,
                "Emulation.setDeviceMetricsOverride",
                json!({"width": width, "height": height, "deviceScaleFactor": 0, "mobile": false}),
            );
        }
    }

    /// A page with the focus tells T3 Code that the user looks at it.
    fn send_focus(&self) {
        let state = self.state();
        self.send_command(
            &state,
            "Emulation.setFocusEmulationEnabled",
            json!({"enabled": !state.hidden}),
        );
    }

    /// Streams frames of the current size while the page is usable and shown.
    fn restart_frames(&self) {
        // Both threads can restart, so the lock keeps each stop next to its start.
        let state = self.state();
        // Chrome declines a new frame size while it streams.
        self.send_command(&state, "Page.stopScreencast", json!({}));
        if let Some((width, height)) = state.size.filter(|_| state.usable && !state.hidden) {
            self.send_command(
                &state,
                "Page.startScreencast",
                json!({
                    "format": "jpeg",
                    "quality": FRAME_JPEG_QUALITY,
                    "maxWidth": (width as f32 * self.scale).ceil() as u32,
                    "maxHeight": (height as f32 * self.scale).ceil() as u32,
                }),
            );
        }
    }
}

/// Chrome declines a command with the ID of one that still runs.
fn next_command_id() -> u64 {
    static LAST_ID: AtomicU64 = AtomicU64::new(0);
    LAST_ID.fetch_add(1, Ordering::Relaxed) + 1
}

fn t3_home_folder() -> Option<PathBuf> {
    std::env::var_os("T3CODE_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(dirs::home_dir()?.join(".t3")))
}

/// Whether this computer can open T3 Code. This call blocks; run it on a
/// background thread.
pub(crate) fn t3_code_usable() -> bool {
    t3_home_folder().is_some_and(|home| desktop_app::t3_code_usable(&home))
}

fn run_t3_screen(
    page: PageLink,
    queued: mpsc::Receiver<Value>,
    events: &async_channel::Sender<T3ScreenEvent>,
) -> Result<()> {
    let started = Instant::now();
    let t3_home = t3_home_folder().context("no home folder")?;
    let chrome = find_headless_chrome(&t3_home).context(
        "No browser engine found. Open a browser tab in T3 Code once, or install Google Chrome, then try again.",
    )?;
    let profile = private_chrome_profile()?;
    let _profile_use = wait_for_profile();
    // Chrome starts while the server replies or starts.
    let ChromeProcess {
        mut child,
        commands: mut stdin,
        replies,
    } = start_headless_chrome(&chrome, &profile, page.scale)?;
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
        page,
        replies: BufReader::with_capacity(64 * 1024, replies),
        events: events.clone(),
        opening: Some(started),
        signed_in: false,
        page_usable: false,
        first_frame: None,
        last_jpeg: String::new(),
        page_loads: 0,
        top_frame: String::new(),
        top_context: None,
    };
    // Prepare the blank tab while the desktop app starts or answers its probe.
    // Navigation still waits for both the browser setup and the server.
    let result = std::thread::scope(|scope| {
        let server = scope.spawn(|| {
            open_t3_server(&t3_home, || {
                events.try_send(T3ScreenEvent::AppStarting).ok();
            })
        });
        chrome.prepare_tab()?;
        server
            .join()
            .map_err(|_| anyhow::anyhow!("T3 server startup failed"))?
    })
    .and_then(|origin| {
        chrome.log_opening("server found");
        chrome.open_t3_page(&origin)?;
        while let Some(message) = chrome.read_message()? {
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

/// Waits until the browser of an earlier screen closed, because a second Edge
/// or Chrome hands its work to the first one of the same profile and exits.
fn wait_for_profile() -> Option<MutexGuard<'static, ()>> {
    static PROFILE: Mutex<()> = Mutex::new(());
    let deadline = Instant::now() + PROFILE_WAIT;
    loop {
        match PROFILE.try_lock() {
            Ok(guard) => return Some(guard),
            Err(std::sync::TryLockError::Poisoned(error)) => return Some(error.into_inner()),
            Err(_) if Instant::now() > deadline => return None,
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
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
/// Its fragment holds the token.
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
    page: PageLink,
    replies: BufReader<Box<dyn Read + Send>>,
    events: async_channel::Sender<T3ScreenEvent>,
    /// Time of the click, until the first frame.
    opening: Option<Instant>,
    /// The opening finished its sign-in, so the page may show.
    signed_in: bool,
    /// The current document reported that the user can use it.
    page_usable: bool,
    /// Command that takes the first picture of the usable interface.
    first_frame: Option<u64>,
    // Suppress identical consecutive frames within one document.
    last_jpeg: String,
    /// Number of documents that the page loaded.
    page_loads: u32,
    /// ID of the frame that holds the interface.
    top_frame: String,
    /// JavaScript context of that frame. Pages that T3 Code embeds have others.
    top_context: Option<i64>,
}

fn launch_tab(targets: &Value) -> Option<&str> {
    let mut pages = targets["targetInfos"]
        .as_array()?
        .iter()
        .filter(|info| info["type"] == "page");
    let first = pages.next()?;
    if pages.next().is_some()
        || first["url"] != "about:blank"
        || first["attached"] != false
        || !first["openerId"].is_null()
    {
        return None;
    }
    first["targetId"].as_str().filter(|id| !id.is_empty())
}

impl ChromePipe {
    /// Logs the time from the click to a step of the opening.
    fn log_opening(&self, step: &str) {
        if let Some(started) = self.opening {
            log::debug!("T3 Code {step} after {} ms", started.elapsed().as_millis());
        }
    }

    fn prepare_tab(&mut self) -> Result<()> {
        // Both launchers pass about:blank. Reuse that tab only when unambiguous.
        let targets = self.call("Target.getTargets", json!({}))?;
        let target = match launch_tab(&targets) {
            Some(id) => json!({"targetId": id}),
            None => self.call("Target.createTarget", json!({"url": "about:blank"}))?,
        };
        // The top frame of a page has the ID of its target.
        self.top_frame = target["targetId"].as_str().unwrap_or_default().to_owned();
        let attached = self.call(
            "Target.attachToTarget",
            json!({"targetId": target["targetId"], "flatten": true}),
        )?;
        let session = attached["sessionId"]
            .as_str()
            .context("the browser did not open a page")?
            .to_owned();
        self.page.state().session = Some(session);
        self.log_opening("browser started");
        // The page gets its size before it loads, so it lays out once.
        self.page.send_size();
        self.page.send_focus();
        self.call_all(&[
            ("Page.enable", json!({})),
            ("Runtime.enable", json!({})),
            ("Runtime.addBinding", json!({"name": PAGE_BINDING})),
            (
                "Page.addScriptToEvaluateOnNewDocument",
                json!({"source": PAGE_SCRIPT}),
            ),
            (
                "Page.setInterceptFileChooserDialog",
                json!({"enabled": true}),
            ),
            // The dashboard is dark, so T3 Code follows it when its theme is System.
            (
                "Emulation.setEmulatedMedia",
                json!({"features": [{"name": "prefers-color-scheme", "value": "dark"}]}),
            ),
        ])?;
        Ok(())
    }

    /// Opens the interface, and signs in if T3 Code asks for it.
    fn open_t3_page(&mut self, origin: &str) -> Result<()> {
        // The interface loads while the page asks for the session, because this
        // display is already signed in on every start but the first.
        self.navigate(origin)?;
        self.log_opening("page loads");
        let signed_in = self.evaluate(&format!(
            "fetch('{origin}/api/auth/session').then(reply => reply.json()).then(session => session.authenticated)"
        ))?;
        if signed_in != true {
            self.sign_in(origin)?;
        }
        self.log_opening("signed in");
        self.page.state().origin = Some(origin.to_owned());
        self.signed_in = true;
        self.show_usable_page();
        Ok(())
    }

    /// Signs in with a new one-time link and loads the interface again.
    fn sign_in(&mut self, origin: &str) -> Result<()> {
        let link = t3_pairing_url(origin)?;
        self.log_opening("sign-in link created");
        // The pairing page of T3 Code sends the token in the same way, but
        // it loads the whole interface for that.
        let token = url::Url::parse(&link).ok().and_then(|link| {
            let mut values = url::form_urlencoded::parse(link.fragment()?.as_bytes());
            Some(values.find(|(name, _)| name == "token")?.1.into_owned())
        });
        if let Some(token) = token {
            let body = json!({"credential": token}).to_string();
            let accepted = self.evaluate(&format!(
                "fetch('{origin}/api/auth/browser-session', {{method: 'POST', headers: {{'content-type': 'application/json'}}, body: {}}}).then(reply => reply.ok)",
                json!(body)
            ))?;
            if accepted == true {
                return self.navigate(origin);
            }
        }
        // Another version of T3 Code can need its own page. An open pairing page
        // ignores the token of a new link, so leave it first.
        self.navigate("about:blank")?;
        self.navigate(&link)
    }

    /// Loads a page, and returns when it replaced the last one.
    fn navigate(&mut self, url: &str) -> Result<()> {
        let loads = self.page_loads;
        let reply = self.call("Page.navigate", json!({"url": url}))?;
        // The URL can hold a token, so errors never include it.
        ensure!(reply["errorText"].is_null(), "T3 Code did not reply.");
        while self.page_loads == loads {
            let message = self
                .read_message()?
                .context("The browser of T3 Code stopped")?;
            self.handle_page_event(&message)?;
        }
        Ok(())
    }

    /// Value of a JavaScript promise in the page. A failed one has none.
    fn evaluate(&mut self, expression: &str) -> Result<Value> {
        let mut reply = self.call(
            "Runtime.evaluate",
            json!({"expression": expression, "awaitPromise": true, "returnByValue": true}),
        )?;
        Ok(reply["result"]["value"].take())
    }

    /// Sends a command and waits for its result.
    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        Ok(self.call_all(&[(method, params)])?.remove(0))
    }

    /// Sends commands together and waits for their results.
    fn call_all(&mut self, calls: &[(&str, Value)]) -> Result<Vec<Value>> {
        let session = self.page.state().session.clone();
        let ids: Vec<_> = calls
            .iter()
            .map(|(method, params)| {
                let id = next_command_id();
                let mut command = json!({"id": id, "method": method, "params": params});
                if let Some(session) = &session {
                    command["sessionId"] = json!(session);
                }
                self.page.commands.send(command).ok();
                id
            })
            .collect();
        let mut results = vec![Value::Null; calls.len()];
        let mut missing = calls.len();
        while missing > 0 {
            let Some(mut message) = self.read_message()? else {
                bail!("The browser of T3 Code stopped at {}", calls[0].0);
            };
            let Some(index) = ids.iter().position(|id| message["id"] == *id) else {
                self.handle_page_event(&message)?;
                continue;
            };
            if let Some(error) = message["error"]["message"].as_str() {
                bail!(
                    "The browser of T3 Code failed at {}: {error}",
                    calls[index].0
                );
            }
            results[index] = message["result"].take();
            missing -= 1;
        }
        Ok(results)
    }

    /// Shows the interface once it is signed in and usable. The first frames of a
    /// stream can still have the splash, but a screenshot draws the page again.
    fn show_usable_page(&mut self) {
        if self.signed_in && self.page_usable {
            self.log_opening("usable");
            self.first_frame = self.page.send_command(
                &self.page.state(),
                "Page.captureScreenshot",
                json!({"format": "jpeg", "quality": FRAME_JPEG_QUALITY}),
            );
        }
    }

    /// Gives a base64 JPEG to the window.
    fn show_frame(&mut self, jpeg: &Value) -> Result<()> {
        if self.page.state().hidden {
            return Ok(());
        }
        let jpeg = jpeg
            .as_str()
            .filter(|data| !data.is_empty())
            .context("empty frame")?;
        if self.last_jpeg == jpeg {
            return Ok(());
        }
        let frame = decode_t3_frame(&BASE64_STANDARD.decode(jpeg)?)?;
        jpeg.clone_into(&mut self.last_jpeg);
        // Without room for a second frame, a slow dashboard skips frames.
        if self.page.state().frame.replace(frame).is_none() {
            self.events.try_send(T3ScreenEvent::FrameReady).ok();
        }
        Ok(())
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

    fn handle_page_event(&mut self, message: &Value) -> Result<()> {
        if self.first_frame.is_some() && message["id"].as_u64() == self.first_frame {
            self.first_frame = None;
            self.page.state().usable = true;
            // Without a screenshot, the stream has the first frame.
            if message["error"].is_null() {
                self.show_frame(&message["result"]["data"])?;
            }
            self.log_opening("first frame");
            self.opening = None;
            self.page.restart_frames();
            return Ok(());
        }
        let params = &message["params"];
        match message["method"].as_str() {
            Some("Page.screencastFrame") => {
                // A last frame can arrive after the page loads again.
                if self.page.state().usable {
                    self.show_frame(&params["data"])?;
                }
                self.page.send(
                    "Page.screencastFrameAck",
                    json!({"sessionId": params["sessionId"]}),
                );
            }
            // The page has a new document. Frames inside it have a parent.
            Some("Page.frameNavigated") if params["frame"]["parentId"].is_null() => {
                ensure!(
                    params["frame"]["unreachableUrl"].is_null(),
                    "T3 Code did not reply."
                );
                self.page_loads += 1;
                self.last_jpeg.clear();
                self.page_usable = false;
                self.first_frame = None;
                {
                    let mut state = self.page.state();
                    state.usable = false;
                    state.frame = None;
                }
                self.page.restart_frames();
                self.events.try_send(T3ScreenEvent::Loading).ok();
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
            Some("Page.javascriptDialogOpening") => self.page.send(
                "Page.handleJavaScriptDialog",
                json!({"accept": params["type"] != "confirm" && params["type"] != "prompt"}),
            ),
            Some("Runtime.executionContextCreated") => {
                let context = &params["context"];
                let place = &context["auxData"];
                if place["frameId"] == self.top_frame && place["isDefault"] == true {
                    self.top_context = context["id"].as_i64();
                }
            }
            Some("Runtime.bindingCalled") if params["name"] == PAGE_BINDING => {
                let context = params["executionContextId"].as_i64();
                let from_top = context.is_some() && context == self.top_context;
                let report = params["payload"].as_str().unwrap_or_default();
                if from_top
                    && serde_json::from_str::<Value>(report).is_ok_and(|it| it["kind"] == "usable")
                {
                    self.page_usable = true;
                    self.show_usable_page();
                } else if let Some(event) = page_report_event(report)
                    && (from_top || embedded_page_may_report(&event))
                {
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
    let image = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg)?;
    Ok(crate::render_image::from_image(image))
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

/// T3 Code can embed pages that it does not trust. Those must not open links or
/// change the clipboard of the user.
fn embedded_page_may_report(event: &T3ScreenEvent) -> bool {
    matches!(event, T3ScreenEvent::CursorChanged(_))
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
    fn only_reuses_a_single_unattached_blank_page() {
        let mut page =
            json!({"type":"page", "attached":false, "url":"about:blank", "targetId":"first"});
        assert_eq!(launch_tab(&json!({"targetInfos":[page]})), Some("first"));
        assert_eq!(launch_tab(&json!({"targetInfos":[page, page]})), None);
        page["attached"] = json!(true);
        assert_eq!(launch_tab(&json!({"targetInfos":[page]})), None);
        page["attached"] = json!(false);
        page["url"] = json!("https://example.com");
        assert_eq!(launch_tab(&json!({"targetInfos":[page]})), None);
    }

    fn test_pipe() -> (
        ChromePipe,
        async_channel::Receiver<T3ScreenEvent>,
        mpsc::Receiver<Value>,
    ) {
        let (commands, sent) = mpsc::channel();
        let (events, received) = async_channel::unbounded();
        let chrome = ChromePipe {
            page: PageLink {
                commands,
                state: Arc::default(),
                scale: 1.,
            },
            replies: BufReader::new(Box::new(std::io::empty())),
            events,
            opening: None,
            signed_in: false,
            page_usable: false,
            first_frame: None,
            last_jpeg: String::new(),
            page_loads: 0,
            top_frame: "top".to_owned(),
            top_context: None,
        };
        (chrome, received, sent)
    }

    #[test]
    fn repeated_and_hidden_frames_are_acknowledged_without_redrawing() {
        let (mut chrome, events, sent) = test_pipe();
        chrome.page.state().session = Some("page".into());
        chrome.page.state().usable = true;
        let data =
            BASE64_STANDARD.encode(include_bytes!("platform/presence/fixtures/empty-room.jpg"));
        let frame = json!({"method":"Page.screencastFrame","params":{"sessionId":2,"data":data}});
        chrome.handle_page_event(&frame).unwrap();
        assert!(matches!(events.try_recv(), Ok(T3ScreenEvent::FrameReady)));
        assert!(chrome.page.state().frame.take().is_some());
        chrome.handle_page_event(&frame).unwrap();
        chrome.page.state().hidden = true;
        let mut hidden = frame.clone();
        hidden["params"]["data"] = json!("not a jpeg");
        chrome.handle_page_event(&hidden).unwrap();
        assert!(chrome.page.state().frame.is_none());
        assert!(events.is_empty());
        assert_eq!(
            sent.try_iter()
                .filter(|m| m["method"] == "Page.screencastFrameAck")
                .count(),
            3
        );
        chrome
            .handle_page_event(&json!({"method":"Page.frameNavigated","params":{"frame":{}}}))
            .unwrap();
        assert!(chrome.last_jpeg.is_empty());
    }

    #[test]
    fn embedded_pages_cannot_open_links_or_change_the_clipboard() {
        let (mut chrome, received, _sent) = test_pipe();
        for (id, frame, default) in [(7, "top", true), (8, "top", false), (9, "embedded", true)] {
            let context = json!({"id": id, "auxData": {"frameId": frame, "isDefault": default}});
            chrome
                .handle_page_event(&json!({
                    "method": "Runtime.executionContextCreated", "params": {"context": context},
                }))
                .unwrap();
        }
        let mut report = |context: i64, kind: &str, value: &str| {
            let payload = json!({"kind": kind, "value": value}).to_string();
            chrome
                .handle_page_event(&json!({
                    "method": "Runtime.bindingCalled",
                    "params": {
                        "name": PAGE_BINDING, "executionContextId": context, "payload": payload,
                    },
                }))
                .unwrap();
            (received.try_recv().is_ok(), chrome.page_usable)
        };
        for (kind, value) in [("open", "https://example.com/"), ("copy", "text")] {
            assert_eq!(report(9, kind, value), (false, false), "{kind}");
            assert_eq!(report(7, kind, value), (true, false), "{kind}");
        }
        assert_eq!(report(9, "cursor", "pointer"), (true, false));
        assert_eq!(report(9, "usable", ""), (false, false));
        assert_eq!(report(7, "usable", ""), (false, true));
    }

    #[test]
    fn hidden_tab_pauses_only_when_ready_and_resumes_before_streaming() {
        let (chrome, _events, sent) = test_pipe();
        let screen = T3Screen {
            page: chrome.page,
            events: chrome.events,
        };
        screen.page.state().session = Some("page".into());
        screen.page.state().size = Some((640, 480));
        screen.hide();
        sent.try_iter().for_each(drop);
        screen.pause_hidden_page();
        assert!(sent.try_recv().is_err(), "do not pause sign-in");
        screen.page.state().usable = true;
        screen.pause_hidden_page();
        screen.pause_hidden_page();
        screen.show();
        screen.pause_hidden_page();
        let commands: Vec<_> = sent.try_iter().collect();
        let methods: Vec<_> = commands
            .iter()
            .map(|cmd| cmd["method"].as_str().unwrap())
            .collect();
        assert_eq!(
            methods,
            [
                "Page.setWebLifecycleState",
                "Page.setWebLifecycleState",
                "Page.bringToFront",
                "Emulation.setFocusEmulationEnabled",
                "Page.stopScreencast",
                "Page.startScreencast"
            ]
        );
        assert_eq!(commands[0]["params"]["state"], "frozen");
        assert_eq!(commands[1]["params"]["state"], "active");
    }

    #[test]
    fn page_streams_only_while_usable_and_shown() {
        let (commands, sent) = mpsc::channel();
        let page = PageLink {
            commands,
            state: Arc::default(),
            scale: 1.5,
        };
        let started = || {
            page.restart_frames();
            let commands: Vec<Value> = sent.try_iter().collect();
            let start = commands
                .into_iter()
                .find(|command| command["method"] == "Page.startScreencast")?;
            Some(start["params"]["maxWidth"].clone())
        };
        page.state().size = Some((801, 600));
        page.state().usable = true;
        assert_eq!(started(), None, "Chrome has no page yet");
        page.state().session = Some("page".to_owned());
        assert_eq!(started(), Some(json!(1202)));
        page.state().hidden = true;
        assert_eq!(started(), None);
        page.state().hidden = false;
        page.state().usable = false;
        assert_eq!(started(), None);
    }

    #[test]
    fn frames_are_bgra() {
        let mut jpeg = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(8, 8, image::Rgb([255, 0, 0]))
            .write_to(&mut jpeg, image::ImageFormat::Jpeg)
            .unwrap();
        let image = decode_t3_frame(jpeg.get_ref()).unwrap();
        let pixel = &image.as_bytes(0).unwrap()[..4];
        assert!(pixel[0] < 10 && pixel[2] > 245 && pixel[3] == 255);
    }
}
