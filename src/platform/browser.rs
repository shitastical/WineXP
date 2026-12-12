//! Real WebKitGTK pages rendered inside egui, with every piece of XP chrome
//! kept in Rust.
//!
//! The page itself is rendered by a helper process (`browser_helper.py`,
//! launched through the system Python with PyGObject). Talking to it over a
//! pair of pipes keeps the unsafe WebKit bindings out of this crate entirely,
//! which is what lets the crate keep `#![forbid(unsafe_code)]`.
//!
//! The protocol is line-delimited JSON:
//!
//! * this side writes commands — `navigate`, `resize`, `motion`, `press`,
//!   `release`, `scroll`, `key`, `back`, `forward`, `reload`, `quit`;
//! * the helper writes state events — `ready`, `uri`, `title`, `loading`,
//!   `progress`, `back`, `forward`, `error`, `download`, `frame`.
//!
//! A `frame` event names a PNG on disk; the file is uploaded as a texture and
//! deleted. If the helper is missing or dies, [`Browser::error`] carries a
//! message naming the packages to install and the rest of the shell keeps
//! running — browsing degrades, the desktop does not.

use egui::{Color32, Rect, Sense, TextureHandle, TextureOptions, Ui};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, SyncSender};

/// Default page shown when Internet Explorer has no saved home page.
const HOME_PAGE: &str = "https://www.google.com/";

/// How many page refreshes may queue before the UI is told to wait.
///
/// The channel is bounded on purpose: a WebKit page can produce frames faster
/// than egui consumes them, and an unbounded queue would grow until the
/// process was killed.
const FRAME_QUEUE: usize = 8;

/// How many outgoing commands may queue before the action is refused.
const COMMAND_QUEUE: usize = 64;

/// One file the page asked the user to save.
///
/// Progress and completion arrive as separate events, so the record is created
/// on the first event and updated in place afterwards.
#[derive(Clone)]
pub struct Download {
    /// Absolute path the helper is writing to.
    pub path: String,
    /// Completion fraction in `0.0..=1.0`.
    pub progress: f64,
    /// True once the helper reported the transfer complete.
    pub finished: bool,
    /// True once the helper reported a failed transfer.
    pub failed: bool,
}

/// The live WebKit page behind an Internet Explorer window.
///
/// # Invariants
///
/// * `child` and `input` are either both present (helper running) or both absent
///   (never started, or exited). [`Browser::send`] relies on this pairing.
/// * `events` is always a valid receiver; it is replaced, never emptied, when
///   the helper restarts.
/// * `size` is the last viewport sent to the helper, so resizes are not resent
///   every frame.
pub struct Browser {
    /// The helper process, while it is running.
    child: Option<Child>,
    /// Command channel into the helper's stdin writer thread.
    input: Option<SyncSender<Value>>,
    /// Reports a broken stdin pipe from the writer thread.
    writer_error: Receiver<String>,
    /// Page state events produced by the helper.
    events: Receiver<Value>,
    /// Most recent uploaded page frame.
    texture: Option<TextureHandle>,
    /// Viewport size last sent to the helper, in physical pixels.
    size: [u32; 2],
    /// Address currently shown in the XP address bar.
    pub uri: String,
    /// Document title reported by the page.
    pub title: String,
    /// Whether a navigation is in flight.
    pub loading: bool,
    /// Load progress in `0.0..=1.0`, as reported by WebKit.
    pub progress: f64,
    /// Whether the page reported a usable back entry.
    pub can_back: bool,
    /// Whether the page reported a usable forward entry.
    pub can_forward: bool,
    /// User-facing failure text; empty while healthy.
    pub error: String,
    /// True once the helper signalled that it is able to render.
    pub ready: bool,
    /// Downloads observed in this session.
    pub downloads: Vec<Download>,
    /// Whether the page currently receives keyboard input.
    keyboard_focus: bool,
    /// Whether starting the helper has been attempted, so it is tried once.
    started: bool,
    /// The private WebKit profile the helper runs with.
    profile: Option<Profile>,
}

impl Default for Browser {
    /// Creates a browser that has not started its helper yet.
    ///
    /// Starting is deferred to the first [`Browser::poll`] so constructing an
    /// Internet Explorer window is cheap and never spawns a process on a
    /// machine where the page is never opened.
    fn default() -> Self {
        let (_sender, receiver) = mpsc::sync_channel(FRAME_QUEUE);
        let (_, writer_error) = mpsc::channel();
        Self {
            child: None,
            input: None,
            writer_error,
            events: receiver,
            texture: None,
            size: [0; 2],
            uri: HOME_PAGE.to_owned(),
            title: "Internet Explorer".to_owned(),
            loading: false,
            progress: 0.0,
            can_back: false,
            can_forward: false,
            error: String::new(),
            ready: false,
            downloads: Vec::new(),
            keyboard_focus: false,
            started: false,
            profile: None,
        }
    }
}

impl Browser {
    /// Starts the helper process once, on first use.
    ///
    /// Failures are recorded in [`Browser::error`] rather than propagated: a
    /// missing PyGObject install must leave the rest of the desktop usable.
    fn start(&mut self) {
        if self.started {
            return;
        }
        self.started = true;

        let (sender, receiver) = mpsc::sync_channel(FRAME_QUEUE);
        self.events = receiver;

        let profile = Profile::create();
        let spawned = match &profile {
            Some(profile) => spawn_helper(profile),
            None => spawn_helper_without_profile(),
        };
        match spawned {
            Ok(child) => {
                self.profile = profile;
                self.attach_child(child, sender);
            }
            Err(error) => self.error = helper_missing_message(&error),
        }
    }

    /// Wires the pipes of a freshly spawned helper to the worker threads.
    ///
    /// # Arguments
    ///
    /// * `child` - the helper process, with `stdin`/`stdout` still piped.
    /// * `sender` - the frame channel the reader thread forwards events into.
    fn attach_child(&mut self, mut child: Child, sender: SyncSender<Value>) {
        if let Some(stdin) = child.stdin.take() {
            self.start_writer(stdin);
        }
        if let Some(stdout) = child.stdout.take() {
            spawn_reader_thread(stdout, sender);
        }
        self.child = Some(child);
    }

    /// Creates the command channel and the thread that writes it to the helper.
    ///
    /// The writer is a separate thread because a blocked pipe write must never
    /// stall a frame; overflow is handled by [`Browser::send`] instead.
    fn start_writer(&mut self, stdin: std::process::ChildStdin) {
        let (commands, receiver) = mpsc::sync_channel::<Value>(COMMAND_QUEUE);
        let (errors, error_receiver) = mpsc::channel();
        self.input = Some(commands);
        self.writer_error = error_receiver;
        spawn_writer_thread(stdin, receiver, errors);
    }
}

impl Drop for Browser {
    /// Asks the helper to quit, then reaps it in the background.
    ///
    /// The kill happens on a detached thread so closing a window never blocks
    /// the shell while a page is still shutting down.
    fn drop(&mut self) {
        self.send(json!({ "action": "quit" }));
        self.input.take();
        let Some(mut child) = self.child.take() else {
            return;
        };
        std::thread::spawn(move || reap_helper(&mut child));
    }
}

impl Browser {
    /// Whether a live helper process is attached.
    pub fn available(&self) -> bool {
        self.child.is_some()
    }

    /// Queues one command for the helper without ever blocking the frame.
    ///
    /// A full queue means the page is behind; pointer motion is dropped
    /// silently because losing one sample is invisible, while any other action
    /// reports that it did not happen rather than pretending it did.
    pub fn send(&mut self, message: Value) {
        let Some(input) = &self.input else {
            return;
        };
        match input.try_send(message) {
            Ok(()) => {}
            Err(mpsc::TrySendError::Full(message)) => self.report_busy(message),
            Err(mpsc::TrySendError::Disconnected(_)) => self.report_closed(),
        }
    }

    /// Reports a dropped command, unless the command was expendable motion.
    fn report_busy(&mut self, message: Value) {
        if message.get("action").and_then(Value::as_str) == Some("motion") {
            return;
        }
        self.error = "The browser is busy. Please retry your action.".to_owned();
    }

    /// Marks the helper as gone after its command pipe disconnected.
    fn report_closed(&mut self) {
        self.error = "The browser connection was closed.".to_owned();
        self.input = None;
    }

    /// Sends a command that carries no arguments.
    pub fn action(&mut self, action: &str) {
        self.send(json!({ "action": action }));
    }

    /// Navigates to `uri`, resolving bare host names to a search or a URL.
    ///
    /// An input that normalises to nothing (blank or whitespace only) is
    /// ignored, so pressing Go on an empty address bar does not reload.
    pub fn navigate(&mut self, uri: &str) {
        let Some(uri) = normalize_uri(uri) else {
            return;
        };
        self.error.clear();
        self.loading = true;
        self.uri = uri.clone();
        self.send(json!({ "action": "navigate", "uri": uri }));
    }

    /// Advances the page by one frame: starts, reads events, decodes frames.
    ///
    /// Called once per shell frame while an Internet Explorer window is open.
    pub fn poll(&mut self, ctx: &egui::Context) {
        self.start();
        self.report_writer_errors();
        self.drain_events(ctx);
        self.detect_helper_exit();
    }

    /// Surfaces a broken stdin pipe reported by the writer thread.
    fn report_writer_errors(&mut self) {
        let Ok(error) = self.writer_error.try_recv() else {
            return;
        };
        self.error = format!("Browser connection lost: {error}");
        self.input = None;
    }

    /// Applies every queued page event without waiting for the next one.
    fn drain_events(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.events.try_recv() {
            self.apply_event(&event, ctx);
        }
    }

    /// Applies one page event: navigation state, downloads, then the frame.
    fn apply_event(&mut self, event: &Value, ctx: &egui::Context) {
        self.apply_navigation_state(event);
        self.apply_download(event);
        self.apply_frame(event, ctx);
    }

    /// Copies the navigation fields present in `event` onto the browser.
    ///
    /// Every field is optional because the helper reports only what changed,
    /// so each one is applied independently.
    fn apply_navigation_state(&mut self, event: &Value) {
        if flag(event, "ready") == Some(true) {
            self.ready = true;
        }
        if let Some(uri) = text(event, "uri") {
            self.uri = uri.to_owned();
        }
        if let Some(title) = text(event, "title") {
            self.title = title.to_owned();
        }
        if let Some(loading) = flag(event, "loading") {
            self.loading = loading;
        }
        if let Some(progress) = number(event, "progress") {
            self.progress = progress;
        }
        if let Some(back) = flag(event, "back") {
            self.can_back = back;
        }
        if let Some(forward) = flag(event, "forward") {
            self.can_forward = forward;
        }
        if let Some(error) = text(event, "error") {
            self.error = error.to_owned();
        }
    }

    /// Creates or updates the download described by `event`.
    fn apply_download(&mut self, event: &Value) {
        let Some(path) = text(event, "download").filter(|path| !path.is_empty()) else {
            return;
        };
        let state = text(event, "download_state").unwrap_or("");
        self.remember_download(path);
        self.update_download(path, event, state);
    }

    /// Adds an unseen download to the session list.
    fn remember_download(&mut self, path: &str) {
        if self.downloads.iter().any(|download| download.path == path) {
            return;
        }
        self.downloads.push(Download {
            path: path.to_owned(),
            progress: 0.0,
            finished: false,
            failed: false,
        });
    }

    /// Applies progress and terminal state to a known download.
    fn update_download(&mut self, path: &str, event: &Value, state: &str) {
        let Some(download) = self.downloads.iter_mut().find(|item| item.path == path) else {
            return;
        };
        download.progress = number(event, "download_progress").unwrap_or(download.progress);
        download.finished |= state == "finished";
        download.failed |= state == "failed";
    }

    /// Uploads the PNG named by a `frame` event and deletes the file.
    ///
    /// The helper writes frames to a temporary file because the two processes
    /// share no other channel large enough for a screenshot.
    fn apply_frame(&mut self, event: &Value, ctx: &egui::Context) {
        let Some(path) = text(event, "frame") else {
            return;
        };
        if let Ok(image) = image::open(path) {
            self.upload_frame(ctx, image.to_rgba8());
        }
        let _ = std::fs::remove_file(path);
    }

    /// Pushes decoded pixels into the page texture, creating it once.
    fn upload_frame(&mut self, ctx: &egui::Context, image: image::RgbaImage) {
        let pixels = egui::ColorImage::from_rgba_unmultiplied(
            [image.width() as usize, image.height() as usize],
            image.as_raw(),
        );
        match &mut self.texture {
            Some(texture) => texture.set(pixels, TextureOptions::LINEAR),
            None => {
                self.texture = Some(ctx.load_texture("webkit-page", pixels, TextureOptions::LINEAR))
            }
        }
    }

    /// Detects a helper that exited on its own and explains why it mattered.
    fn detect_helper_exit(&mut self) {
        let Some(child) = &mut self.child else {
            return;
        };
        let Ok(Some(status)) = child.try_wait() else {
            return;
        };
        if self.error.is_empty() {
            self.error = helper_exit_message(status);
        }
        self.child = None;
        self.input = None;
    }
}

/// The page surface one input event is routed against.
///
/// Every `forward_*` helper needs the same three facts — where the page sits,
/// whether the pointer is over it, and which modifier bits are held — so they
/// travel together instead of being repeated in each signature.
#[derive(Clone, Copy)]
struct Widget<'a> {
    /// The page's painted rectangle, in screen coordinates.
    rect: Rect,
    /// This frame's interaction response for `rect`.
    response: &'a egui::Response,
    /// Bit mask of the modifier keys held during this event.
    mask: u32,
}

impl Browser {
    /// Draws the page into `rect` and forwards this frame's input to it.
    ///
    /// # Arguments
    ///
    /// * `rect` - screen rectangle the page occupies, below the XP chrome.
    /// * `focused` - whether the owning window has focus; keyboard input is
    ///   only forwarded while it does.
    ///
    /// # Side effects
    ///
    /// Sends resize, pointer and key commands, and requests a repaint every
    /// 100 ms so page animation stays smooth without a busy loop.
    pub fn ui(&mut self, ui: &mut Ui, rect: Rect, focused: bool) {
        self.sync_viewport_size(rect);
        self.paint(ui, rect);

        let response = ui.interact(
            rect,
            egui::Id::new(("webkit-page", rect.left() as i32, rect.top() as i32)),
            Sense::click_and_drag(),
        );
        if !focused {
            self.keyboard_focus = false;
        }
        self.forward_input(ui, rect, &response, focused);

        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100));
    }

    /// Tells the helper the viewport size, but only when it changed.
    fn sync_viewport_size(&mut self, rect: Rect) {
        let size = [rect.width().max(1.0) as u32, rect.height().max(1.0) as u32];
        if size == self.size {
            return;
        }
        self.size = size;
        self.send(json!({
            "action": "resize",
            "width": size[0],
            "height": size[1],
        }));
    }

    /// Paints the last page frame, or the status text while there is none.
    fn paint(&self, ui: &mut Ui, rect: Rect) {
        ui.painter().rect_filled(rect, 0.0, Color32::WHITE);
        if let Some(texture) = &self.texture {
            ui.painter().image(
                texture.id(),
                rect,
                Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
            return;
        }
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            self.status_text(),
            egui::FontId::proportional(13.0),
            Color32::BLACK,
        );
    }

    /// The placeholder shown before the first frame arrives.
    fn status_text(&self) -> &str {
        if self.error.is_empty() {
            "Starting WebKit browser…"
        } else {
            &self.error
        }
    }

    /// Routes this frame's egui events to the page.
    fn forward_input(&mut self, ui: &Ui, rect: Rect, response: &egui::Response, focused: bool) {
        let events = ui.input(|input| input.events.clone());
        let modifiers = ui.input(|input| input.modifiers);
        let widget = Widget {
            rect,
            response,
            mask: modifier_mask(modifiers),
        };
        for event in events {
            self.forward_event(ui, widget, focused, modifiers, &event);
        }
    }

    /// Routes one egui event, if it belongs to the page.
    fn forward_event(
        &mut self,
        ui: &Ui,
        widget: Widget<'_>,
        focused: bool,
        modifiers: egui::Modifiers,
        event: &egui::Event,
    ) {
        match event {
            egui::Event::PointerMoved(position) => self.forward_pointer_move(widget, *position),
            egui::Event::PointerButton {
                pos,
                button,
                pressed,
                ..
            } => self.forward_pointer_button(widget, *pos, *button, *pressed),
            egui::Event::MouseWheel { delta, .. } => {
                self.forward_wheel(ui, widget.rect, widget.response, *delta)
            }
            egui::Event::Paste(text) => self.forward_text(focused, text, 0),
            egui::Event::Text(text) => self.forward_text(focused, text, widget.mask),
            egui::Event::Key {
                key, pressed: true, ..
            } => self.forward_key(focused, *key, modifiers, widget.mask),
            _ => {}
        }
    }

    /// Sends pointer motion when the pointer is over the page.
    fn forward_pointer_move(&mut self, widget: Widget<'_>, position: egui::Pos2) {
        if !widget.rect.contains(position) || !widget.response.hovered() {
            return;
        }
        self.send(json!({
            "action": "motion",
            "x": position.x - widget.rect.left(),
            "y": position.y - widget.rect.top(),
            "modifiers": widget.mask,
        }));
    }

    /// Sends a mouse press or release, after claiming keyboard focus on press.
    fn forward_pointer_button(
        &mut self,
        widget: Widget<'_>,
        position: egui::Pos2,
        button: egui::PointerButton,
        pressed: bool,
    ) {
        if pressed {
            self.keyboard_focus = widget.rect.contains(position) && widget.response.hovered();
        }
        if !self.keyboard_focus {
            return;
        }
        self.send(json!({
            "action": if pressed { "press" } else { "release" },
            "x": position.x - widget.rect.left(),
            "y": position.y - widget.rect.top(),
            "button": dom_button(button),
            "modifiers": widget.mask,
        }));
    }

    /// Sends a wheel scroll scaled to XP's three-line convention.
    fn forward_wheel(&mut self, ui: &Ui, rect: Rect, response: &egui::Response, delta: egui::Vec2) {
        if !response.hovered() {
            return;
        }
        let position = ui
            .input(|input| input.pointer.hover_pos())
            .unwrap_or(rect.min);
        self.send(json!({
            "action": "scroll",
            "x": position.x - rect.left(),
            "y": position.y - rect.top(),
            "dx": -delta.x / 40.0,
            "dy": -delta.y / 40.0,
        }));
    }

    /// Sends pasted or typed text to the focused page.
    fn forward_text(&mut self, focused: bool, text: &str, mask: u32) {
        if !focused || !self.keyboard_focus {
            return;
        }
        self.send(json!({ "action": "key", "text": text, "modifiers": mask }));
    }

    /// Sends a navigation or editing key with its X11 keysym.
    fn forward_key(
        &mut self,
        focused: bool,
        key: egui::Key,
        modifiers: egui::Modifiers,
        mask: u32,
    ) {
        if !focused || !self.keyboard_focus {
            return;
        }
        let Some(keyval) = keyval_for(key, modifiers) else {
            return;
        };
        self.send(json!({ "action": "key", "keyval": keyval, "modifiers": mask }));
    }
}

/// Spawns the Python helper that renders the page.
///
/// The helper runs with its own WebKit profile, so the environment it is
/// started with points the XDG directories at that profile.
///
/// The environment has to be set *here*, before the helper process exists:
/// GLib reads the environment once, when it initialises, and WebKit's web and
/// network processes are started from that snapshot. A helper that changed its
/// own variables after starting would leave its subprocesses writing to the
/// user's home — which is exactly where they cannot write when the disk is
/// full, and where the browser then shows nothing at all.
///
/// # Returns
///
/// The running child, or the spawn error so the caller can name the missing
/// packages in the UI.
fn spawn_helper(profile: &Profile) -> std::io::Result<Child> {
    let mut command = Command::new(browser_python());
    command
        .args(["-u", "-c", include_str!("browser_helper.py")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    profile.apply(&mut command);
    command.spawn()
}

/// Spawns the helper without a private profile.
///
/// Used when the profile folder could not be created: the browser then runs
/// with the user's own WebKit directories, which is what it did before the
/// profile existed.
fn spawn_helper_without_profile() -> std::io::Result<Child> {
    let mut command = Command::new(browser_python());
    command
        .args(["-u", "-c", include_str!("browser_helper.py")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env("WEBKIT_DISABLE_COMPOSITING_MODE", "1")
        .spawn()
}

/// The private WebKit profile one browser session uses.
///
/// WebKit keeps its cache, cookie jar and HSTS database in the user's XDG
/// directories, and its web process needs a runtime directory it alone may
/// write to. Pointing those at a folder inside the system temporary
/// directory keeps the profile out of the user's home and gives it somewhere
/// to live even when the home directory cannot be written — a full disk, a
/// read-only home, or a session with no home at all. Without it the browser
/// silently renders nothing.
struct Profile {
    /// The profile's root folder.
    root: PathBuf,
}

impl Profile {
    /// Creates a profile folder, or returns `None` when the temporary
    /// directory is not usable.
    ///
    /// The helper still runs when the profile could not be created; it then
    /// uses the user's own directories, which is what it did before.
    fn create() -> Option<Self> {
        // Each browser window gets its own folder: two WebKit processes
        // sharing one profile would fight over the cookie jar and the cache.
        static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let index = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("winxp-profile-{}-{index}", std::process::id()));
        for name in ["cache", "config", "data", "run"] {
            std::fs::create_dir_all(root.join(name)).ok()?;
        }
        // The runtime directory must not be readable by anyone else: GIO
        // refuses a shared one, and the WebKit subprocesses use it for the
        // sockets that connect them to the browser.
        set_private_permissions(&root.join("run"));
        Some(Self { root })
    }

    /// Points a command at this profile.
    fn apply(&self, command: &mut Command) {
        command.env("XDG_CACHE_HOME", self.root.join("cache"));
        command.env("XDG_CONFIG_HOME", self.root.join("config"));
        command.env("XDG_DATA_HOME", self.root.join("data"));
        command.env("XDG_RUNTIME_DIR", self.root.join("run"));
        command.env("WEBKIT_DISABLE_COMPOSITING_MODE", "1");
        command.env("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
}

impl Drop for Profile {
    /// Removes the profile folder when the browser closes.
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Restricts a folder to its owner.
fn set_private_permissions(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// The Python interpreter used for the helper, overridable for testing.
fn browser_python() -> String {
    std::env::var("WINXP_BROWSER_PYTHON").unwrap_or_else(|_| "/usr/bin/python3".to_owned())
}

/// Writes queued commands into the helper's stdin.
///
/// Runs on its own thread so a slow page cannot stall the frame that sent the
/// command. A write error ends the thread and is reported to the browser, which
/// then treats the helper as gone.
fn spawn_writer_thread(
    mut stdin: std::process::ChildStdin,
    receiver: Receiver<Value>,
    errors: mpsc::Sender<String>,
) {
    std::thread::spawn(move || {
        while let Ok(command) = receiver.recv() {
            if let Err(error) = writeln!(stdin, "{command}") {
                let _ = errors.send(error.to_string());
                break;
            }
        }
    });
}

/// Reads JSON events from the helper's stdout into the frame channel.
fn spawn_reader_thread(output: std::process::ChildStdout, sender: SyncSender<Value>) {
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines() {
            let Ok(line) = line else { break };
            let Ok(event) = serde_json::from_str(&line) else {
                continue;
            };
            if sender.send(event).is_err() {
                break;
            }
        }
    });
}

/// Waits briefly for the helper to exit, then kills it.
///
/// Called on a detached thread when a browser window closes. The grace period
/// lets an in-flight page teardown finish instead of losing state mid-write.
fn reap_helper(child: &mut Child) {
    for _ in 0..20 {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// The error shown when the helper cannot be started.
fn helper_missing_message(error: &std::io::Error) -> String {
    format!(
        "Cannot start WebKit: {error}. Install python3-gi, python3-gi-cairo and gir1.2-webkit2-4.1."
    )
}

/// The error shown when the helper exits unexpectedly.
fn helper_exit_message(status: std::process::ExitStatus) -> String {
    format!(
        "WebKit exited ({status}). Required packages: python3-gi, python3-gi-cairo, gir1.2-webkit2-4.1."
    )
}

/// The modifier bit mask the helper expects.
///
/// Bit 0 is Shift, bit 2 Control and bit 3 Alt; this mirrors the X11-style mask
/// the page's key handler tests against.
fn modifier_mask(modifiers: egui::Modifiers) -> u32 {
    u32::from(modifiers.shift) | (u32::from(modifiers.ctrl) << 2) | (u32::from(modifiers.alt) << 3)
}

/// Maps an egui pointer button to the DOM numbering WebKit reports.
fn dom_button(button: egui::PointerButton) -> u8 {
    match button {
        egui::PointerButton::Primary => 1,
        egui::PointerButton::Middle => 2,
        egui::PointerButton::Secondary => 3,
        _ => 1,
    }
}

/// Maps a navigation key to its X11 keysym, or `None` when unhandled.
///
/// Only the keys a page actually consumes are translated; anything else is
/// left to the shell so global shortcuts keep working.
fn keyval_for(key: egui::Key, modifiers: egui::Modifiers) -> Option<u32> {
    let keysym = match key {
        egui::Key::Enter => 0xff0d,
        egui::Key::Backspace => 0xff08,
        egui::Key::Tab => 0xff09,
        egui::Key::Escape => 0xff1b,
        egui::Key::Delete => 0xffff,
        egui::Key::ArrowLeft => 0xff51,
        egui::Key::ArrowUp => 0xff52,
        egui::Key::ArrowRight => 0xff53,
        egui::Key::ArrowDown => 0xff54,
        egui::Key::Home => 0xff50,
        egui::Key::End => 0xff57,
        egui::Key::PageUp => 0xff55,
        egui::Key::PageDown => 0xff56,
        egui::Key::A if modifiers.ctrl => u32::from('a'),
        egui::Key::C if modifiers.ctrl => u32::from('c'),
        egui::Key::V if modifiers.ctrl => u32::from('v'),
        egui::Key::X if modifiers.ctrl => u32::from('x'),
        _ => return None,
    };
    Some(keysym)
}

/// Reads an optional boolean field out of a page event.
fn flag(event: &Value, key: &str) -> Option<bool> {
    event.get(key).and_then(Value::as_bool)
}

/// Reads an optional string field out of a page event.
fn text<'a>(event: &'a Value, key: &str) -> Option<&'a str> {
    event.get(key).and_then(Value::as_str)
}

/// Reads an optional number field out of a page event.
fn number(event: &Value, key: &str) -> Option<f64> {
    event.get(key).and_then(Value::as_f64)
}

/// Turns address-bar text into a URL, a search, or `None` for blank input.
///
/// The order of tests matters: an explicit scheme is honoured, a value with
/// spaces is a search, a loopback host gets `http` (the browser cannot serve
/// `https` locally), and everything else is assumed to be `https`.
fn normalize_uri(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    if has_explicit_scheme(value) {
        return Some(value.to_owned());
    }
    if value.chars().any(char::is_whitespace) {
        return Some(search_url(value));
    }
    if is_loopback_host(value) {
        return Some(format!("http://{value}"));
    }
    Some(format!("https://{value}"))
}

/// Whether the address already carries a scheme the helper can load.
fn has_explicit_scheme(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    value.contains("://") || lower.starts_with("about:") || lower.starts_with("data:")
}

/// Whether the address points at the local machine.
///
/// Local servers are reached over plain HTTP because a self-signed HTTPS
/// certificate would show a security warning the page cannot dismiss.
fn is_loopback_host(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    lower.starts_with("localhost:")
        || lower.starts_with("127.0.0.1:")
        || lower.starts_with("[::1]:")
}

/// Builds a Google search URL for address-bar text.
fn search_url(value: &str) -> String {
    format!("https://www.google.com/search?q={}", encode(value))
}

/// Percent-encodes text for use as a query value.
pub fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
                (byte as char).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Address-bar input is normalised to something WebKit can load.
    #[test]
    fn normalize_browser_addresses() {
        assert_eq!(normalize_uri("  "), None);
        assert_eq!(
            normalize_uri("example.com"),
            Some("https://example.com".to_owned())
        );
        assert_eq!(
            normalize_uri("localhost:8000/page"),
            Some("http://localhost:8000/page".to_owned())
        );
        assert_eq!(normalize_uri("about:blank"), Some("about:blank".to_owned()));
        assert_eq!(
            normalize_uri("data:text/html,hello"),
            Some("data:text/html,hello".to_owned())
        );
        assert_eq!(
            normalize_uri("rust café"),
            Some("https://www.google.com/search?q=rust%20caf%C3%A9".to_owned())
        );
    }

    /// A full command queue drops motion silently but reports real actions.
    #[test]
    fn backpressure_does_not_block_ui() {
        let mut browser = Browser::default();
        let (sender, _receiver) = mpsc::sync_channel(1);
        browser.input = Some(sender);
        browser.action("reload");
        browser.send(json!({ "action": "motion" }));
        assert!(browser.error.is_empty());
        browser.action("back");
        assert!(browser.error.contains("busy"));
    }
}
