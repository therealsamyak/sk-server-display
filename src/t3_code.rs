//! Runs the installed T3 Code interface without a window.
//!
//! T3 Code serves its full interface from its local server, and it installs a
//! headless Chrome for its own browser tabs. This module opens the interface in
//! that Chrome, streams its frames, and sends it input. Chrome listens on a
//! private pipe and not on a port, so no other program can use the session.

mod chrome;
mod desktop_app;
mod devtools;
#[cfg(test)]
mod tests;

use std::{
    io::{BufRead as _, BufReader, PipeReader, Write as _},
    path::PathBuf,
    process::{Command as Process, Stdio},
    sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, bail, ensure};
use base64::{Engine as _, prelude::BASE64_STANDARD};
use gpui::{CursorStyle, RenderImage};
use serde::{
    Deserialize,
    de::{DeserializeOwned, IgnoredAny},
};
use serde_json::json;
use url::form_urlencoded;

#[cfg(target_os = "linux")]
pub(crate) use desktop_app::find_program;
use devtools::{
    AttachedTab, CreatedTarget, DialogType, DragData, Evaluated, Event, FileChooserMode, Lifecycle,
    MediaFeature, Navigated, PageReport, Reply, Request, Screenshot, Targets,
};
pub(crate) use devtools::{
    Command, KeyInput, KeyInputType, MouseInput, MouseInputButton, MouseInputType,
};

/// High enough to keep small text sharp.
const FRAME_JPEG_QUALITY: u32 = 92;

pub(crate) enum T3ScreenEvent {
    Changed(T3ScreenState),
    /// The server of a kept interface stopped or moved, so open the interface again.
    ServerGone,
    CursorChanged(CursorStyle),
    TextCopied(String),
    LinkOpened(String),
    /// The page asks for files. Answer with [`T3Screen::attach_files`].
    FilesRequested(FileRequest),
}

pub(crate) enum T3ScreenState {
    /// T3 Code did not run, so its desktop app starts now.
    StartingApp,
    /// The interface loads, for the first time or again.
    Loading,
    /// The user can use the interface. This is its newest frame.
    Live(Arc<RenderImage>),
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
    page: Arc<Mutex<Page>>,
    events: async_channel::Sender<T3ScreenEvent>,
}

impl T3Screen {
    /// Opens the interface on another thread, which reports through the receiver.
    /// Its frames have `scale` pixels for each window pixel.
    pub(crate) fn open(scale: f32) -> (Self, async_channel::Receiver<T3ScreenEvent>) {
        // A slow dashboard keeps the reader waiting, and Chrome then skips frames.
        let (events, receiver) = async_channel::bounded(1);
        let (commands, queued) = mpsc::channel();
        let screen = Self {
            page: Arc::new(Mutex::new(Page::new(commands, scale))),
            events: events.clone(),
        };
        let page = screen.page.clone();
        thread::spawn(move || {
            let reason = match run_t3_screen(page, queued, scale, &events) {
                Ok(()) => "T3 Code stopped.".to_owned(),
                Err(error) => format!("{error:#}"),
            };
            // The window may be closed already.
            let stopped = T3ScreenEvent::Changed(T3ScreenState::Stopped(reason));
            events.send_blocking(stopped).ok();
        });
        (screen, receiver)
    }

    /// Sends input or another command to the page, without waiting for a reply.
    pub(crate) fn send(&self, command: Command) {
        lock_page(&self.page).send_to_tab(command);
    }

    pub(crate) fn scale(&self) -> f32 {
        lock_page(&self.page).scale
    }

    /// Sets the size in window pixels.
    pub(crate) fn resize(&self, size: (u32, u32)) {
        let mut page = lock_page(&self.page);
        if page.size != size {
            page.size = size;
            page.send_size();
            page.restart_frames();
        }
    }

    /// Stops the frames. The page keeps its state, but it no longer has the focus.
    pub(crate) fn hide(&self) {
        lock_page(&self.page).set_visibility(Visibility::Hidden);
    }

    /// Pauses the timers and rendering of the hidden tab, never the T3 server.
    /// A page that still opens must be able to finish its sign-in.
    pub(crate) fn pause_hidden_page(&self) {
        let mut page = lock_page(&self.page);
        if page.visibility == Visibility::Hidden && matches!(page.tab, Tab::Live { .. }) {
            page.visibility = Visibility::Paused;
            page.send_to_tab(Command::SetLifecycle {
                state: Lifecycle::Frozen,
            });
        }
    }

    /// Sends frames again after [`Self::hide`], if the server still runs.
    pub(crate) fn show(&self) {
        let mut page = lock_page(&self.page);
        if page.visibility == Visibility::Paused {
            page.send_to_tab(Command::SetLifecycle {
                state: Lifecycle::Active,
            });
            // An active tab can still be hidden and throttle its timers.
            page.send_to_tab(Command::BringToFront);
        }
        page.set_visibility(Visibility::Shown);
        // The opening of an interface that is not live finds its server itself.
        let Tab::Live { origin, .. } = &page.tab else {
            return;
        };
        let (origin, events) = (origin.clone(), self.events.clone());
        thread::spawn(move || {
            let server = t3_home_folder().and_then(|home| desktop_app::running_t3_server(&home));
            if server != Some(origin) {
                events.send_blocking(T3ScreenEvent::ServerGone).ok();
            }
        });
    }

    /// Gives the chosen files to a file input of the page.
    pub(crate) fn attach_files(&self, request: FileRequest, files: Vec<PathBuf>) {
        self.send(Command::SetInputFiles {
            files,
            backend_node_id: request.input,
        });
    }

    /// Drops files on the page at a position in window pixels.
    pub(crate) fn drop_files(&self, x: f32, y: f32, files: &[PathBuf]) {
        let data = DragData {
            items: [],
            files: files.to_vec(),
            drag_operations_mask: 1, // Copy
        };
        for r#type in ["dragEnter", "dragOver", "drop"] {
            let data = data.clone();
            self.send(Command::Drag { r#type, x, y, data });
        }
    }

    /// Pastes text or an image as if the user pasted it in the page.
    pub(crate) fn paste(&self, text: Option<&str>, image: Option<(&str, &[u8])>) {
        let image =
            image.map(|(kind, bytes)| json!({"kind": kind, "data": BASE64_STANDARD.encode(bytes)}));
        let content = json!({"text": text, "image": image});
        self.send(evaluate(format!("pasteFromStatusDisplay({content})")));
    }
}

impl Drop for T3Screen {
    fn drop(&mut self) {
        let mut page = lock_page(&self.page);
        // The command is for the browser and not for its tab.
        page.tab = Tab::Starting;
        // A normal exit saves the sign-in for the next start.
        page.send(Command::CloseBrowser);
    }
}

/// The page in Chrome, which the window and the thread that reads from Chrome share.
struct Page {
    commands: mpsc::Sender<Vec<u8>>,
    last_id: u64,
    scale: f32,
    /// Size in window pixels. Chrome uses a size of its own for 0.
    size: (u32, u32),
    visibility: Visibility,
    tab: Tab,
}

#[derive(Clone, Copy, PartialEq)]
enum Visibility {
    Shown,
    /// The user closed the window, and the page waits for the next opening.
    Hidden,
    /// Chrome also paused the hidden tab.
    Paused,
}

enum Tab {
    Starting,
    /// The interface loads. Until the user can use it, it streams no frames.
    Loading {
        session: String,
    },
    Live {
        session: String,
        /// Address of the T3 Code server.
        origin: String,
    },
}

fn lock_page(page: &Mutex<Page>) -> MutexGuard<'_, Page> {
    page.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Page {
    fn new(commands: mpsc::Sender<Vec<u8>>, scale: f32) -> Self {
        Self {
            commands,
            last_id: 0,
            scale,
            size: (0, 0),
            visibility: Visibility::Shown,
            tab: Tab::Starting,
        }
    }

    /// Sends a command to the tab, or to the browser before it has one.
    /// Returns the ID of the reply.
    fn send(&mut self, command: Command) -> u64 {
        self.last_id += 1;
        let request = Request {
            id: self.last_id,
            session_id: match &self.tab {
                Tab::Starting => None,
                Tab::Loading { session } | Tab::Live { session, .. } => Some(session),
            },
            command,
        };
        match serde_json::to_vec(&request) {
            Ok(message) => {
                // Without a receiver, Chrome closed and its reader reports that.
                self.commands.send(message).ok();
            }
            Err(error) => log::warn!("could not write a browser command: {error}"),
        }
        self.last_id
    }

    fn send_to_tab(&mut self, command: Command) {
        if !matches!(self.tab, Tab::Starting) {
            self.send(command);
        }
    }

    fn send_size(&mut self) {
        let (width, height) = self.size;
        self.send_to_tab(Command::SetSize {
            width,
            height,
            device_scale_factor: 0,
            mobile: false,
        });
    }

    fn set_visibility(&mut self, visibility: Visibility) {
        self.visibility = visibility;
        // A page with the focus tells T3 Code that the user looks at it.
        self.send_to_tab(Command::SetFocus {
            enabled: visibility == Visibility::Shown,
        });
        self.restart_frames();
    }

    /// Streams frames of the current size while the page is live and shown.
    fn restart_frames(&mut self) {
        // Chrome declines a new frame size while it streams.
        self.send_to_tab(Command::StopScreencast);
        if self.visibility == Visibility::Shown && matches!(self.tab, Tab::Live { .. }) {
            let pixels = |length: u32| (length as f32 * self.scale).ceil() as u32;
            self.send_to_tab(Command::StartScreencast {
                format: "jpeg",
                quality: FRAME_JPEG_QUALITY,
                max_width: pixels(self.size.0),
                max_height: pixels(self.size.1),
            });
        }
    }

    /// Follows the tab from one document to the next. `origin` is that of a usable one.
    fn change_document(&mut self, origin: Option<&str>) {
        if let Tab::Loading { session } | Tab::Live { session, .. } = &mut self.tab {
            let session = std::mem::take(session);
            self.tab = match origin.map(str::to_owned) {
                Some(origin) => Tab::Live { session, origin },
                None => Tab::Loading { session },
            };
            self.restart_frames();
        }
    }
}

fn evaluate(expression: String) -> Command {
    Command::Evaluate {
        expression,
        await_promise: true,
        return_by_value: true,
    }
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
    page: Arc<Mutex<Page>>,
    queued: mpsc::Receiver<Vec<u8>>,
    scale: f32,
    events: &async_channel::Sender<T3ScreenEvent>,
) -> Result<()> {
    let started = Instant::now();
    let t3_home = t3_home_folder().context("no home folder")?;
    let chrome = chrome::find_headless_chrome(&t3_home).context(
        "No browser engine found. Open a browser tab in T3 Code once, or install Google Chrome, then try again.",
    )?;
    let profile = private_chrome_profile()?;
    let _profile_use = wait_for_profile();
    // Chrome starts while the server replies or starts.
    let mut chrome = chrome::start_headless_chrome(&chrome, &profile, scale)?;
    // A full pipe must not block the dashboard, so another thread writes to it.
    thread::spawn(move || {
        for mut message in queued {
            message.push(0);
            if chrome.commands.write_all(&message).is_err() {
                return;
            }
        }
    });
    let mut browser = Browser {
        page,
        replies: BufReader::with_capacity(64 * 1024, chrome.replies),
        events: events.clone(),
        started,
        tab_id: String::new(),
        top_context: None,
        document: Document::Requested,
    };
    let result = desktop_app::open_t3_server(&t3_home, || {
        browser.report(T3ScreenEvent::Changed(T3ScreenState::StartingApp));
    })
    .and_then(|origin| browser.follow_t3_page(&origin));
    if result.is_err() {
        // Chrome may still run, for example after its page crashed.
        chrome.child.kill().ok();
    }
    chrome.child.wait().ok();
    result
}

/// Waits up to 3 seconds until the browser of an earlier screen closed, because a
/// second Edge or Chrome hands its work to the first one of the same profile and exits.
fn wait_for_profile() -> Option<MutexGuard<'static, ()>> {
    static PROFILE: Mutex<()> = Mutex::new(());
    for _ in 0..300 {
        if let Ok(guard) = PROFILE.try_lock() {
            return Some(guard);
        }
        thread::sleep(Duration::from_millis(10));
    }
    None
}

/// Keeps Windows from opening a console window for a command.
fn hide_console(command: &mut Process) {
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
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Pairing {
        pair_url: String,
    }

    let mut command = Process::new(desktop_app::find_t3_command()?);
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
    serde_json::from_slice::<Pairing>(&output.stdout)
        .map(|pairing| pairing.pair_url)
        .ok()
        .context("T3 Code did not return a sign-in link")
}

/// The thread's end of the pipe to Chrome.
struct Browser {
    page: Arc<Mutex<Page>>,
    replies: BufReader<PipeReader>,
    events: async_channel::Sender<T3ScreenEvent>,
    /// Time of the click.
    started: Instant,
    /// ID of the tab, and also of its top frame.
    tab_id: String,
    /// JavaScript context of the top frame. Pages that T3 Code embeds have others.
    top_context: Option<i64>,
    document: Document,
}

enum Document {
    /// Chrome still has the last document.
    Requested,
    Loading,
    /// The page reported that the user can use it.
    Usable,
    /// The window shows this frame, as base64. An identical one draws nothing.
    Shown(String),
}

enum Message {
    Event(Event),
    Reply(Reply),
}

impl Browser {
    fn report(&self, event: T3ScreenEvent) {
        // The window may be closed already.
        self.events.send_blocking(event).ok();
    }

    fn log_step(&self, step: &str) {
        let time = self.started.elapsed().as_millis();
        log::debug!("T3 Code {step} after {time} ms");
    }

    /// Opens the interface, and then follows it until Chrome closes.
    fn follow_t3_page(&mut self, origin: &str) -> Result<()> {
        self.log_step("server found");
        self.prepare_tab()?;
        self.log_step("browser started");
        // The interface loads while the page asks for the session, because this
        // display is already signed in on every start but the first.
        self.navigate(origin.to_owned())?;
        self.log_step("page loads");
        let session: Evaluated = self.call(evaluate(format!(
            "fetch('{origin}/api/auth/session').then(reply => reply.json()).then(session => session.authenticated)"
        )))?;
        if session.result.value != true {
            self.sign_in(origin)?;
        }
        self.log_step("signed in");
        loop {
            if matches!(self.document, Document::Usable) {
                self.show_usable_page(origin)?;
            }
            match self.read_message()? {
                Some(message) => self.handle_message(message)?,
                None => return Ok(()),
            }
        }
    }

    /// Signs in with a new one-time link and loads the interface again.
    fn sign_in(&mut self, origin: &str) -> Result<()> {
        let link = t3_pairing_url(origin)?;
        // The pairing page of T3 Code sends the token in the same way, but it loads
        // the whole interface for that.
        let token = link.split_once('#').and_then(|(_, values)| {
            form_urlencoded::parse(values.as_bytes()).find(|(name, _)| name == "token")
        });
        if let Some((_, token)) = token {
            let body = json!(json!({"credential": token}).to_string());
            let accepted: Evaluated = self.call(evaluate(format!(
                "fetch('{origin}/api/auth/browser-session', {{method: 'POST', headers: {{'content-type': 'application/json'}}, body: {body}}}).then(reply => reply.ok)"
            )))?;
            if accepted.result.value == true {
                return self.navigate(origin.to_owned());
            }
        }
        // Another version of T3 Code can need its own page. An open pairing page
        // ignores the token of a new link, so leave it first.
        self.navigate("about:blank".to_owned())?;
        self.navigate(link)
    }

    fn prepare_tab(&mut self) -> Result<()> {
        // Chrome starts with a blank tab.
        let targets: Targets = self.call(Command::GetTargets)?;
        let blank = targets
            .target_infos
            .into_iter()
            .find(|target| target.r#type == "page" && target.url == "about:blank");
        self.tab_id = if let Some(target) = blank {
            target.target_id
        } else {
            let url = "about:blank";
            let created: CreatedTarget = self.call(Command::CreateTarget { url })?;
            created.target_id
        };
        let tab: AttachedTab = self.call(Command::AttachToTarget {
            target_id: self.tab_id.clone(),
            flatten: true,
        })?;
        {
            let mut page = lock_page(&self.page);
            page.tab = Tab::Loading {
                session: tab.session_id,
            };
            // The page gets its size before it loads, so it lays out once.
            page.send_size();
            let visibility = page.visibility;
            page.set_visibility(visibility);
        }
        // The dashboard is dark, so T3 Code follows it when its theme is System.
        let dark = MediaFeature {
            name: "prefers-color-scheme",
            value: "dark",
        };
        for command in [
            Command::EnablePage,
            Command::EnableRuntime,
            Command::AddBinding {
                name: "tellStatusDisplay",
            },
            Command::AddPageScript {
                source: include_str!("t3_code_page.js"),
            },
            Command::InterceptFileChooser { enabled: true },
            Command::EmulateMedia { features: [dark] },
        ] {
            self.call::<IgnoredAny>(command)?;
        }
        Ok(())
    }

    /// Loads a page, and returns when it replaced the last one.
    fn navigate(&mut self, url: String) -> Result<()> {
        self.document = Document::Requested;
        let reply: Navigated = self.call(Command::Navigate { url })?;
        // The URL can hold a token, so errors never include it.
        ensure!(reply.error_text.is_none(), "T3 Code did not reply.");
        while matches!(self.document, Document::Requested) {
            let message = self.read_message()?;
            self.handle_message(message.context("The browser of T3 Code stopped")?)?;
        }
        Ok(())
    }

    /// Shows the interface. The first frames of a stream can still have the
    /// splash, but a screenshot draws the page again.
    fn show_usable_page(&mut self, origin: &str) -> Result<()> {
        self.log_step("usable");
        let screenshot = self.call::<Screenshot>(Command::CaptureScreenshot {
            format: "jpeg",
            quality: FRAME_JPEG_QUALITY,
        });
        if !matches!(self.document, Document::Usable) {
            // The page loads again.
            return Ok(());
        }
        self.document = Document::Shown(String::new());
        lock_page(&self.page).change_document(Some(origin));
        match screenshot {
            Ok(screenshot) => self.show_frame(screenshot.data)?,
            // The stream has the first frame then.
            Err(error) => log::debug!("{error:#}"),
        }
        self.log_step("first frame");
        Ok(())
    }

    /// Gives a base64 JPEG to the window.
    fn show_frame(&mut self, jpeg: String) -> Result<()> {
        // A last frame can arrive after the page loads again.
        if let Document::Shown(last) = &mut self.document
            && *last != jpeg
        {
            let frame = decode_t3_frame(&BASE64_STANDARD.decode(&jpeg)?)?;
            *last = jpeg;
            self.report(T3ScreenEvent::Changed(T3ScreenState::Live(frame)));
        }
        Ok(())
    }

    /// Sends a command and waits for its result.
    fn call<T: DeserializeOwned>(&mut self, command: Command) -> Result<T> {
        let id = lock_page(&self.page).send(command);
        loop {
            let message = self.read_message()?;
            let message = message.context("The browser of T3 Code stopped")?;
            if let Message::Reply(reply) = &message
                && reply.id == id
            {
                if let Some(error) = &reply.error {
                    bail!("The browser of T3 Code failed: {}", error.message);
                }
                return Ok(T::deserialize(&reply.result)?);
            }
            self.handle_message(message)?;
        }
    }

    /// The next message that this module knows, or `None` after Chrome closed.
    fn read_message(&mut self) -> Result<Option<Message>> {
        loop {
            let mut message = Vec::new();
            self.replies.read_until(0, &mut message)?;
            if message.pop() != Some(0) {
                return Ok(None);
            }
            if let Ok(event) = serde_json::from_slice(&message) {
                return Ok(Some(Message::Event(event)));
            }
            if let Ok(reply) = serde_json::from_slice(&message) {
                return Ok(Some(Message::Reply(reply)));
            }
        }
    }

    fn handle_message(&mut self, message: Message) -> Result<()> {
        match message {
            Message::Event(event) => self.handle_event(event)?,
            Message::Reply(reply) => {
                if let Some(error) = reply.error {
                    let reason = error.message;
                    log::warn!("the browser of T3 Code declined a command: {reason}");
                }
            }
        }
        Ok(())
    }

    fn handle_event(&mut self, event: Event) -> Result<()> {
        match event {
            Event::Frame { data, session_id } => {
                self.show_frame(data)?;
                lock_page(&self.page).send_to_tab(Command::AcknowledgeFrame { session_id });
            }
            Event::Navigated { frame } => {
                if frame.parent_id.is_none() {
                    ensure!(frame.unreachable_url.is_none(), "T3 Code did not reply.");
                    self.document = Document::Loading;
                    lock_page(&self.page).change_document(None);
                    self.report(T3ScreenEvent::Changed(T3ScreenState::Loading));
                }
            }
            Event::FileChooser {
                mode,
                backend_node_id,
            } => self.report(T3ScreenEvent::FilesRequested(FileRequest {
                multiple: mode == FileChooserMode::SelectMultiple,
                input: backend_node_id,
            })),
            Event::Dialog { r#type } => {
                // An open dialog stops the page. Decline a question that nobody can see.
                let accept = matches!(r#type, DialogType::Alert | DialogType::Beforeunload);
                lock_page(&self.page).send_to_tab(Command::AnswerDialog { accept });
            }
            Event::ContextCreated { context } => {
                if context.aux_data.is_default && context.aux_data.frame_id == self.tab_id {
                    self.top_context = Some(context.id);
                }
            }
            Event::PageReport {
                payload,
                execution_context_id,
            } => {
                if let Ok(report) = serde_json::from_str(&payload) {
                    let from_top = self.top_context == Some(execution_context_id);
                    self.handle_page_report(report, from_top);
                }
            }
            Event::Crashed {} => bail!("T3 Code stopped working."),
        }
        Ok(())
    }

    /// T3 Code can embed pages that it does not trust. Those must not open links
    /// or change the clipboard of the user.
    fn handle_page_report(&mut self, report: PageReport, from_top: bool) {
        if !from_top && !matches!(report, PageReport::Cursor(_)) {
            return;
        }
        match report {
            PageReport::Cursor(css) => {
                self.report(T3ScreenEvent::CursorChanged(css_cursor_style(&css)));
            }
            PageReport::Usable => {
                if matches!(self.document, Document::Loading) {
                    self.document = Document::Usable;
                }
            }
            PageReport::Copy(text) => self.report(T3ScreenEvent::TextCopied(text)),
            PageReport::Open(link) => {
                if let Some(link) = web_link(&link) {
                    self.report(T3ScreenEvent::LinkOpened(link));
                }
            }
        }
    }
}

/// Converts a JPEG frame to a GPUI image. GPUI images are BGRA.
fn decode_t3_frame(jpeg: &[u8]) -> Result<Arc<RenderImage>> {
    let image = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg)?;
    Ok(crate::render_image::from_image(image))
}

/// A link that is safe to open in another app.
fn web_link(link: &str) -> Option<String> {
    let link = url::Url::parse(link).ok()?;
    matches!(link.scheme(), "http" | "https" | "mailto").then(|| link.into())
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
