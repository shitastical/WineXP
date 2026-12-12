//! Windows Explorer (`explorer.exe`).
//!
//! Explorer-style window (menu bar, toolbar, address bar, task pane, file view,
//! status bar) laid out to match Windows XP, backed by the **real Wine `C:\`**
//! through [`crate::platform::vfs`]. Folders navigate on double-click; Windows
//! executables launch as real Wine processes through [`crate::platform::wine`].
//!
//! The window is drawn as a fixed stack of horizontal bands. [`Layout`] computes
//! those bands once per frame so that each drawing step only has to paint its own
//! rectangle, and every user-visible outcome (navigate, launch, file operation)
//! is collected into [`FileOutcome`] before being applied, which keeps the
//! drawing code free of state transitions mid-frame.

use egui::{Align2, Color32, FontId, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};

use crate::apps::{AppCtx, XpApp};
use crate::core::settings::{FolderOptions, Settings};
use crate::platform::sound::{self, Sound};
use crate::platform::vfs;
use crate::platform::wine;
use crate::ui::assets::Assets;
use crate::ui::fonts;
use crate::ui::theme;

/// Shell-wide file clipboard shared by every Explorer window.
///
/// The tuple is `(path, moving)`; `moving` distinguishes Cut from Copy. It is
/// global because XP's clipboard is per-session, not per-window.
static FILE_CLIPBOARD: std::sync::Mutex<Option<(String, bool)>> = std::sync::Mutex::new(None);

/// Height of the menu bar band.
const MENU_H: f32 = 22.0;

/// Height of the toolbar band.
const TOOLBAR_H: f32 = 24.0;

/// Height of the address bar band.
const ADDRESS_H: f32 = 22.0;

/// Width of the task pane when it is shown.
const LEFT_W: f32 = 180.0;

/// Height of the status bar.
const STATUS_H: f32 = 20.0;

/// Width of one icon cell in the file view.
const CELL_W: f32 = 96.0;

/// Height of one icon cell in the file view.
const CELL_H: f32 = 76.0;

/// How often the folder options are re-read from disk.
///
/// The Folder Options applet runs in another window and writes the settings
/// file; polling once a second keeps this window in step without a shared
/// in-memory handle.
const OPTIONS_REFRESH: std::time::Duration = std::time::Duration::from_secs(1);

/// File extensions hidden by "Hide extensions for known file types".
const HIDDEN_EXTENSIONS: [&str; 12] = [
    "exe", "com", "bat", "txt", "ini", "log", "cfg", "png", "jpg", "jpeg", "bmp", "gif",
];

/// The horizontal bands of one Explorer frame, in screen coordinates.
struct Layout {
    /// Menu bar.
    menu: Rect,
    /// Toolbar with the navigation buttons.
    toolbar: Rect,
    /// Address bar.
    address: Rect,
    /// Status bar along the bottom edge.
    status: Rect,
    /// Task pane on the left; zero-width when tasks are hidden.
    left: Rect,
    /// File view on the right.
    right: Rect,
}

impl Layout {
    /// Splits `area` into the Explorer bands.
    ///
    /// # Arguments
    ///
    /// * `area` - the window's content rectangle.
    /// * `show_tasks` - whether the XP task pane occupies the left side.
    fn of(area: Rect, show_tasks: bool) -> Self {
        let menu = Rect::from_min_size(area.min, Vec2::new(area.width(), MENU_H));
        let toolbar = Rect::from_min_size(
            Pos2::new(area.left(), menu.bottom()),
            Vec2::new(area.width(), TOOLBAR_H),
        );
        let address = Rect::from_min_size(
            Pos2::new(area.left(), toolbar.bottom()),
            Vec2::new(area.width(), ADDRESS_H),
        );
        let status = Rect::from_min_size(
            Pos2::new(area.left(), area.bottom() - STATUS_H),
            Vec2::new(area.width(), STATUS_H),
        );
        let body = Rect::from_min_max(
            Pos2::new(area.left(), address.bottom()),
            Pos2::new(area.right(), status.top()),
        );
        let left_width = if show_tasks { LEFT_W } else { 0.0 };
        let left = Rect::from_min_size(body.min, Vec2::new(left_width, body.height()));
        let right = Rect::from_min_max(Pos2::new(left.right(), body.top()), body.max);
        Self {
            menu,
            toolbar,
            address,
            status,
            left,
            right,
        }
    }
}

/// What the file view asked the shell to do this frame.
///
/// Drawing never mutates navigation state directly: the view records the
/// request here and [`Explorer::apply_file_outcome`] performs it once the
/// borrow of the entry list has ended.
#[derive(Default)]
struct FileOutcome {
    /// Folder to open.
    navigate_to: Option<String>,
    /// File or executable to hand to Wine.
    launch: Option<std::path::PathBuf>,
    /// Context-menu command to run.
    pending_action: Option<String>,
}

/// The Explorer window state.
pub struct Explorer {
    /// Current folder in XP form, e.g. `C:/Windows`.
    path: String,
    /// Visited folders, oldest first.
    history: Vec<String>,
    /// Index into `history` of the folder on screen.
    index: usize,
    /// `id` of the selected entry, not its display name.
    selected: Option<String>,
    /// Editable address-bar text.
    address: String,
    /// Last user-facing error, shown in its own window until dismissed.
    error: String,
    /// Folder options last read from disk.
    options: FolderOptions,
    /// When `options` was read, so it can be refreshed on a timer.
    options_loaded: std::time::Instant,
    /// Name of the file operation dialog awaiting confirmation.
    operation: Option<String>,
    /// Text typed into the operation dialog's name field.
    operation_name: String,
    /// Whether the selection's properties window is open.
    properties: bool,
    /// Clipboard command waiting to be applied after the view is drawn.
    pending_action: Option<String>,
    /// Background copy/move in flight, if any.
    transfer: Option<std::sync::mpsc::Receiver<Result<(String, bool), String>>>,
}

impl Default for Explorer {
    /// Opens a window at the `C:` drive root, which is where XP starts.
    fn default() -> Self {
        Self::new("C:/")
    }
}

impl Explorer {
    /// Opens an Explorer window at `start`, normalised to XP path form.
    pub fn new(start: &str) -> Self {
        let path = vfs::normalize_path(start);
        Self {
            address: path.replace('/', "\\"),
            options: Settings::load().folders,
            options_loaded: std::time::Instant::now(),
            error: String::new(),
            operation: None,
            operation_name: String::new(),
            properties: false,
            pending_action: None,
            transfer: None,
            history: vec![path.clone()],
            path,
            index: 0,
            selected: None,
        }
    }

    /// Re-reads the folder options when the polling interval has elapsed.
    ///
    /// Keeps this window in agreement with the Folder Options applet, which
    /// writes the same settings file from a different window.
    fn refresh_options(&mut self) {
        if self.options_loaded.elapsed() < OPTIONS_REFRESH {
            return;
        }
        self.options = Settings::load().folders;
        self.options_loaded = std::time::Instant::now();
    }

    /// Navigates to `to`, replacing the forward history like XP does.
    fn navigate(&mut self, to: String) {
        if to == self.path {
            return;
        }
        self.history.truncate(self.index + 1);
        self.history.push(to.clone());
        self.index = self.history.len() - 1;
        self.path = to;
        self.address = self.path.replace('/', "\\");
        self.error.clear();
        self.selected = None;
    }

    /// Moves one step back in the history, if possible.
    fn back(&mut self) {
        if self.index == 0 {
            return;
        }
        self.index -= 1;
        self.show_history_entry();
    }

    /// Moves one step forward in the history, if possible.
    fn forward(&mut self) {
        if self.index + 1 >= self.history.len() {
            return;
        }
        self.index += 1;
        self.show_history_entry();
    }

    /// Loads the folder at the current history index into the window.
    fn show_history_entry(&mut self) {
        self.path = self.history[self.index].clone();
        self.address = self.path.replace('/', "\\");
        self.selected = None;
    }

    /// Reports whether the Back button is enabled.
    fn can_go_back(&self) -> bool {
        self.index > 0
    }

    /// Reports whether the Forward button is enabled.
    fn can_go_forward(&self) -> bool {
        self.index + 1 < self.history.len()
    }

    /// Collects the result of a background copy or move.
    ///
    /// A running transfer keeps asking for repaints so its completion is
    /// noticed promptly; a lost worker is reported instead of hanging forever.
    fn poll_transfer(&mut self, ui: &egui::Ui) {
        let Some(receiver) = &self.transfer else {
            return;
        };
        match receiver.try_recv() {
            Ok(result) => {
                self.transfer = None;
                self.finish_transfer(result);
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(100));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.transfer = None;
                self.error = "The file operation stopped unexpectedly.".to_owned();
            }
        }
    }

    /// Clears the clipboard when a cut finished, or reports a failed transfer.
    fn finish_transfer(&mut self, result: Result<(String, bool), String>) {
        match result {
            Ok((source, moving)) => self.clear_clipboard_after_move(&source, moving),
            Err(error) => {
                self.error = format!("Windows could not complete the file operation. {error}");
            }
        }
    }

    /// Drops the clipboard entry when its cut has been completed.
    fn clear_clipboard_after_move(&self, source: &str, moving: bool) {
        if !moving {
            return;
        }
        let mut clipboard = match FILE_CLIPBOARD.lock() {
            Ok(clipboard) => clipboard,
            Err(_) => return,
        };
        if clipboard.as_ref() == Some(&(source.to_owned(), true)) {
            *clipboard = None;
        }
    }

    /// Runs the menu bar and applies the item the user chose.
    fn draw_menu_bar(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx, rect: Rect) {
        crate::apps::place(ui, rect, |ui| {
            ui.horizontal(|ui| {
                ui.menu_button("File", |ui| self.file_menu(ui, ctx));
                ui.menu_button("Edit", |ui| self.edit_menu(ui));
                ui.menu_button("View", |ui| self.view_menu(ui));
                ui.menu_button("Tools", |ui| self.tools_menu(ui, ctx));
                ui.menu_button("Help", |ui| self.help_menu(ui, ctx));
            });
        });
    }

    /// Fills the View menu: refresh the listing.
    fn view_menu(&mut self, ui: &mut egui::Ui) {
        if !ui.button("Refresh").clicked() {
            return;
        }
        self.error.clear();
        ui.close();
    }

    /// Fills the Tools menu: the Folder Options applet.
    fn tools_menu(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        if !ui.button("Folder Options...").clicked() {
            return;
        }
        ctx.launch.push("Folder Options".to_owned());
        ui.close();
    }

    /// Fills the Help menu: the About box.
    fn help_menu(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        if !ui.button("About Windows").clicked() {
            return;
        }
        ctx.launch.push("About Windows".to_owned());
        ui.close();
    }

    /// Fills the File menu, which differs inside the Recycle Bin.
    fn file_menu(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        if self.path == vfs::TRASH_XP {
            self.trash_file_menu(ui, ctx);
        } else {
            self.folder_file_menu(ui);
        }
        ui.separator();
        if ui.button("Close").clicked() {
            ctx.request_close();
            ui.close();
        }
    }

    /// File menu for the Recycle Bin: restore, empty, delete.
    fn trash_file_menu(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        let bin_has_items = ctx.vfs.list_trash().is_ok_and(|items| !items.is_empty());
        let has_selection = self.selected.is_some();
        if ui
            .add_enabled(has_selection, egui::Button::new("Restore"))
            .clicked()
        {
            self.operation = Some("Restore".to_owned());
            ui.close();
        }
        if ui
            .add_enabled(bin_has_items, egui::Button::new("Empty Recycle Bin"))
            .clicked()
        {
            self.operation = Some("Empty Recycle Bin".to_owned());
            ui.close();
        }
        if ui
            .add_enabled(has_selection, egui::Button::new("Delete"))
            .clicked()
        {
            self.operation = Some("Delete".to_owned());
            ui.close();
        }
    }

    /// File menu for an ordinary folder.
    fn folder_file_menu(&mut self, ui: &mut egui::Ui) {
        let has_selection = self.selected.is_some();
        if ui.button("New Folder").clicked() {
            self.operation = Some("New Folder".to_owned());
            self.operation_name = "New Folder".to_owned();
            ui.close();
        }
        if ui
            .add_enabled(has_selection, egui::Button::new("Rename"))
            .clicked()
        {
            self.operation = Some("Rename".to_owned());
            self.operation_name.clear();
            ui.close();
        }
        if ui
            .add_enabled(has_selection, egui::Button::new("Delete"))
            .clicked()
        {
            self.operation = Some("Move to Recycle Bin".to_owned());
            ui.close();
        }
        if ui
            .add_enabled(has_selection, egui::Button::new("Properties"))
            .clicked()
        {
            self.properties = true;
            ui.close();
        }
    }

    /// Fills the Edit menu with the clipboard commands.
    fn edit_menu(&mut self, ui: &mut egui::Ui) {
        let has_selection = self.selected.is_some();
        for label in ["Cut", "Copy"] {
            if ui
                .add_enabled(has_selection, egui::Button::new(label))
                .clicked()
            {
                self.pending_action = Some(label.to_owned());
                ui.close();
            }
        }
        if ui
            .add_enabled(self.transfer.is_none(), egui::Button::new("Paste"))
            .clicked()
        {
            self.pending_action = Some("Paste".to_owned());
            ui.close();
        }
    }

    /// Applies the address the user committed, if they committed one.
    ///
    /// Accepts an absolute XP path, a path relative to the current folder, or a
    /// file. Only the Wine `C:` drive is reachable from this window.
    fn commit_address(&mut self, submitted: bool, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        if !submitted {
            return;
        }
        let target = if vfs::is_absolute(&self.address) {
            vfs::normalize_path(&self.address)
        } else {
            vfs::join(&self.path, &self.address)
        };
        if !target.starts_with("C:") {
            self.error = "Only the Wine C: drive is available in this Explorer.".to_owned();
            return;
        }
        if ctx.vfs.is_dir(&target) {
            self.navigate(target);
            return;
        }
        if ctx.vfs.is_file(&target) {
            self.open_file(ctx, &target);
            return;
        }
        self.error = format!("Windows cannot find '{}'.", self.address);
        let _ = ui;
    }

    /// Opens one file with the shell's association rules.
    fn open_file(&mut self, ctx: &AppCtx, target: &str) {
        let host = ctx.vfs.resolve(target);
        if let Err(error) = wine::open(&host) {
            self.error = error.to_string();
        }
    }

    /// Handles the navigation shortcuts this window owns.
    ///
    /// Alt+Left/Right mirror the toolbar buttons; F5 is a refresh, which only
    /// clears the last error because the listing is re-read every frame.
    fn handle_navigation_keys(&mut self, ui: &egui::Ui, ctx: &AppCtx) {
        if !ctx.focused {
            return;
        }
        let input = ui.input(|i| {
            (
                i.key_pressed(egui::Key::F5),
                i.modifiers.alt && i.key_pressed(egui::Key::ArrowLeft),
                i.modifiers.alt && i.key_pressed(egui::Key::ArrowRight),
            )
        });
        let (refresh, back, forward) = input;
        if refresh {
            self.error.clear();
        }
        if back {
            self.back();
        }
        if forward {
            self.forward();
        }
    }

    /// Handles the file shortcuts this window owns: rename and delete.
    fn handle_file_keys(&mut self, ui: &egui::Ui, ctx: &AppCtx) {
        if !ctx.focused || self.selected.is_none() {
            return;
        }
        if ui.input(|i| i.key_pressed(egui::Key::F2)) {
            self.operation = Some("Rename".to_owned());
            self.operation_name.clear();
        }
        if ui.input(|i| i.key_pressed(egui::Key::Delete)) {
            self.operation = Some("Move to Recycle Bin".to_owned());
        }
    }

    /// Handles Ctrl+C, Ctrl+X and Ctrl+V while no text field has focus.
    fn handle_clipboard_keys(&mut self, ui: &egui::Ui, ctx: &AppCtx) {
        if !ctx.focused || ui.ctx().egui_wants_keyboard_input() {
            return;
        }
        for (key, action) in [
            (egui::Key::C, "Copy"),
            (egui::Key::X, "Cut"),
            (egui::Key::V, "Paste"),
        ] {
            if ui.input(|i| i.modifiers.ctrl && i.key_pressed(key)) {
                self.pending_action = Some(action.to_owned());
            }
        }
    }

    /// Reads the entries to show, translating the Recycle Bin's own listing.
    ///
    /// Failures are reported in the error window and produce an empty listing,
    /// so a vanished folder does not take the window down with it.
    fn load_entries(&mut self, ctx: &AppCtx) -> Vec<vfs::Entry> {
        if self.path == vfs::TRASH_XP {
            return self.load_trash(ctx);
        }
        let mut listed = match ctx.vfs.list(&self.path) {
            Ok(entries) => entries,
            Err(error) => {
                self.error = error.to_string();
                return Vec::new();
            }
        };
        if !self.options.show_hidden {
            listed.retain(|entry| !entry.name.starts_with('.'));
        }
        listed
    }

    /// Reads the Recycle Bin as ordinary entries, keeping original names.
    fn load_trash(&mut self, ctx: &AppCtx) -> Vec<vfs::Entry> {
        let items = match ctx.vfs.list_trash() {
            Ok(items) => items,
            Err(error) => {
                self.error = error.to_string();
                return Vec::new();
            }
        };
        items
            .into_iter()
            .map(|item| vfs::Entry {
                name: item.name,
                id: item.id,
                is_dir: item.is_dir,
                size: item.size,
                modified: None,
            })
            .collect()
    }

    /// Applies the navigation or launch the file view requested.
    fn apply_file_outcome(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx, outcome: FileOutcome) {
        if let Some(to) = outcome.navigate_to {
            self.navigate(to);
        }
        if let Some(file) = outcome.launch {
            self.launch_path(ctx, &file);
        }
        if let Some(action) = outcome.pending_action {
            self.pending_action = Some(action);
        }
        let _ = ui;
    }

    /// Hands one path to Wine, launching executables and opening documents.
    fn launch_path(&mut self, ctx: &AppCtx, file: &std::path::Path) {
        let shown = file.to_string_lossy();
        let host = ctx.vfs.resolve(&shown);
        let result = if is_executable(&shown) {
            wine::launch(&host)
        } else {
            wine::open(&host)
        };
        if let Err(error) = result {
            self.error = format!("Could not open file: {error}");
        }
    }

    /// Executes the clipboard command stored in `pending_action`, if any.
    fn apply_pending_action(&mut self, ctx: &mut AppCtx, entries: &[vfs::Entry]) {
        let Some(action) = self.pending_action.take() else {
            return;
        };
        let in_trash = self.path == vfs::TRASH_XP;
        match action.as_str() {
            "Copy" | "Cut" => self.copy_to_clipboard(entries, &action),
            "Paste" => self.paste_from_clipboard(ctx),
            "Rename" => {
                self.operation = Some(action);
                self.operation_name.clear();
            }
            "Delete" if in_trash => self.operation = Some("Delete".to_owned()),
            "Delete" => self.operation = Some("Move to Recycle Bin".to_owned()),
            "Properties" => self.properties = true,
            "Restore" | "Empty Recycle Bin" => self.operation = Some(action),
            _ => {}
        }
    }

    /// Stores the selected entry on the shell clipboard.
    fn copy_to_clipboard(&self, entries: &[vfs::Entry], action: &str) {
        let Some(entry) = selected_entry(&self.selected, entries) else {
            return;
        };
        let Ok(mut clipboard) = FILE_CLIPBOARD.lock() else {
            return;
        };
        *clipboard = Some((vfs::join(&self.path, &entry.name), action == "Cut"));
    }

    /// Starts a background copy or move from the clipboard into this folder.
    ///
    /// The transfer runs on its own thread because a large folder would
    /// otherwise freeze the shell; the receiver reports completion.
    fn paste_from_clipboard(&mut self, ctx: &AppCtx) {
        if self.transfer.is_some() {
            return;
        }
        let contents = FILE_CLIPBOARD
            .lock()
            .ok()
            .and_then(|clipboard| clipboard.clone());
        let Some((source, moving)) = contents else {
            return;
        };
        let vfs = ctx.vfs.clone();
        let destination = self.path.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        self.transfer = Some(receiver);
        std::thread::spawn(move || {
            let result = vfs
                .transfer(&source, &destination, moving)
                .map(|()| (source, moving))
                .map_err(|error| error.to_string());
            let _ = sender.send(result);
        });
    }

    /// Shows the confirmation dialog for the pending file operation.
    fn draw_operation_dialog(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &mut AppCtx,
        entries: &[vfs::Entry],
    ) {
        let Some(operation) = self.operation.clone() else {
            return;
        };
        let mut confirmed = false;
        let mut cancelled = false;
        egui::Window::new(&operation)
            .id(Id::new("explorer-file-operation"))
            .collapsible(false)
            .resizable(false)
            .show(ui.ctx(), |ui| {
                self.operation_prompt(ui, &operation, entries);
                ui.horizontal(|ui| {
                    confirmed = ui.button("OK").clicked();
                    cancelled = ui.button("Cancel").clicked();
                });
            });
        if cancelled {
            self.operation = None;
        }
        if confirmed {
            self.perform_operation(ctx, &operation, entries);
        }
    }

    /// Draws the prompt body for one file operation.
    fn operation_prompt(&mut self, ui: &mut egui::Ui, operation: &str, entries: &[vfs::Entry]) {
        let selected_name = selected_entry(&self.selected, entries).map(|e| e.name.clone());
        match operation {
            "New Folder" | "Rename" => {
                if self.operation_name.is_empty() {
                    self.operation_name = selected_name.unwrap_or_default();
                }
                ui.label("Name:");
                ui.text_edit_singleline(&mut self.operation_name);
            }
            "Empty Recycle Bin" => {
                ui.label(format!(
                    "Are you sure you want to permanently delete these {} item(s)?",
                    entries.len()
                ));
                ui.label("They will not be moved to the Recycle Bin.");
            }
            "Delete" => {
                ui.label(format!(
                    "Are you sure you want to permanently delete '{}'?",
                    selected_name.as_deref().unwrap_or("")
                ));
            }
            _ => {
                ui.label(format!(
                    "{} '{}' ?",
                    operation,
                    selected_name.as_deref().unwrap_or("")
                ));
            }
        }
    }

    /// Runs the confirmed operation and reports its result.
    fn perform_operation(&mut self, ctx: &AppCtx, operation: &str, entries: &[vfs::Entry]) {
        let result = run_file_operation(
            ctx,
            operation,
            &self.path,
            &self.operation_name,
            &self.selected,
            entries,
        );
        match result {
            Ok(()) => {
                self.play_operation_sound(operation);
                self.selected = None;
                self.operation = None;
            }
            Err(error) => {
                sound::play(Sound::Error);
                self.error = error.to_string();
            }
        }
    }

    /// Plays XP's cue for a completed file operation.
    fn play_operation_sound(&self, operation: &str) {
        match operation {
            "Move to Recycle Bin" => sound::play(Sound::Recycle),
            "Restore" | "Delete" | "Empty Recycle Bin" => sound::play(Sound::Ding),
            _ => {}
        }
    }

    /// Shows the selection's properties window, which differs in the bin.
    fn draw_properties_dialog(&mut self, ui: &mut egui::Ui, ctx: &AppCtx, entries: &[vfs::Entry]) {
        if !self.properties {
            return;
        }
        let Some(entry) = selected_entry(&self.selected, entries) else {
            return;
        };
        let entry = entry.clone();
        let in_trash = self.path == vfs::TRASH_XP;
        let entry_type = if entry.is_dir { "File Folder" } else { "File" };
        egui::Window::new(format!("{} Properties", entry.name))
            .id(Id::new("explorer-properties"))
            .open(&mut self.properties)
            .collapsible(false)
            .show(ui.ctx(), |ui| {
                ui.heading(&entry.name);
                ui.label(format!("Type: {entry_type}"));
                if in_trash {
                    draw_trash_properties(ui, ctx, &entry);
                } else {
                    draw_file_properties(ui, ctx, &self.path, &entry);
                }
            });
    }

    /// Shows the last error in its own window until the user dismisses it.
    fn draw_error_dialog(&mut self, ui: &mut egui::Ui) {
        if self.error.is_empty() {
            return;
        }
        egui::Window::new("Windows Explorer")
            .id(Id::new("explorer-error"))
            .collapsible(false)
            .show(ui.ctx(), |ui| {
                ui.label(&self.error);
                if ui.button("OK").clicked() {
                    self.error.clear();
                }
            });
    }

    /// Draws the status bar with the item count or transfer caption.
    fn draw_status_bar(&self, ui: &egui::Ui, status: Rect, count: usize) {
        ui.painter().rect_filled(status, 0.0, theme::rgb(0xece9d8));
        ui.painter().line_segment(
            [status.left_top(), status.right_top()],
            Stroke::new(1.0, theme::rgba(0xffffff, 178)),
        );
        ui.painter().text(
            Pos2::new(status.left() + 8.0, status.center().y),
            Align2::LEFT_CENTER,
            status_caption(self.transfer.is_some(), count),
            FontId::proportional(11.0),
            Color32::BLACK,
        );
    }

    /// Paints the two-pane body and returns what the user asked for.
    ///
    /// The task pane and file view are drawn together because the view's
    /// geometry depends on whether the pane is shown this frame.
    fn draw_body(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &mut AppCtx,
        layout: &Layout,
        entries: &[vfs::Entry],
    ) -> FileOutcome {
        theme::vgrad(
            ui.painter(),
            layout.left,
            theme::rgb(0x748aff),
            theme::rgb(0x4057d3),
        );
        if self.options.show_tasks {
            draw_task_pane(ui, ctx.assets, layout.left, &self.path);
        }
        ui.painter().rect_filled(layout.right, 0.0, Color32::WHITE);
        ui.painter().rect_stroke(
            layout.right,
            0.0,
            Stroke::new(1.0, theme::rgba(0x000000, 102)),
            StrokeKind::Inside,
        );

        let mut outcome = FileOutcome::default();
        draw_files(
            ui,
            ctx.assets,
            layout.right,
            &self.path,
            entries,
            &self.options,
            &mut self.selected,
            &mut outcome,
        );
        outcome
    }
}

impl XpApp for Explorer {
    /// The window caption: the full path, or just the folder name.
    ///
    /// XP shows the full path at a drive root and the leaf name elsewhere
    /// unless "Display the full path in the title bar" is enabled.
    fn title(&self) -> Option<String> {
        if self.options.full_path_title || self.path == "C:/" {
            return Some(self.path.replace('/', "\\"));
        }
        Some(vfs::basename(&self.path))
    }

    /// Draws one complete Explorer frame.
    ///
    /// The order is deliberate: state arrives first (options, transfer), then
    /// chrome, then the listing, then the dialogs that may act on it. Anything
    /// the file view requested is applied only after it has finished drawing.
    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        self.refresh_options();
        self.poll_transfer(ui);

        let area = ctx.content_rect;
        theme::hgrad(
            ui.painter(),
            area,
            theme::rgb(0xedede5),
            theme::rgb(0xede8cd),
        );

        let layout = Layout::of(area, self.options.show_tasks);
        self.draw_menu_bar(ui, ctx, layout.menu);

        let mut requests = ToolbarRequests::default();
        draw_toolbar(
            ui,
            ctx.assets,
            layout.toolbar,
            self.can_go_back(),
            self.can_go_forward(),
            &mut requests,
        );
        let submitted = draw_address(ui, ctx.assets, layout.address, &mut self.address);
        self.commit_address(submitted, ui, ctx);

        self.handle_navigation_keys(ui, ctx);
        if requests.back {
            self.back();
        }
        if requests.forward {
            self.forward();
        }
        if requests.up {
            self.navigate(vfs::dirname(&self.path));
        }

        let entries = self.load_entries(ctx);
        reconcile_selection(&mut self.selected, &entries);
        self.handle_file_keys(ui, ctx);

        let outcome = self.draw_body(ui, ctx, &layout, &entries);
        self.apply_file_outcome(ui, ctx, outcome);

        self.draw_error_dialog(ui);
        self.handle_clipboard_keys(ui, ctx);
        self.apply_pending_action(ctx, &entries);
        self.draw_operation_dialog(ui, ctx, &entries);
        self.draw_properties_dialog(ui, ctx, &entries);
        self.draw_status_bar(ui, layout.status, entries.len());
    }
}

/// Runs the confirmed file operation, mapping the dialog name to the VFS call.
///
/// # Errors
///
/// Returns the VFS error unchanged so the caller can show XP's wording and
/// play the error sound.
fn run_file_operation(
    ctx: &AppCtx,
    operation: &str,
    path: &str,
    name: &str,
    selected: &Option<String>,
    entries: &[vfs::Entry],
) -> std::io::Result<()> {
    let entry = selected_entry(selected, entries);
    match operation {
        "New Folder" => ctx.vfs.create_folder(path, name),
        "Rename" => ctx.vfs.rename(&vfs::join(path, &entry_name(entry)), name),
        "Move to Recycle Bin" => ctx.vfs.recycle(&vfs::join(path, &entry_name(entry))),
        // Inside the bin, Delete is permanent and Restore takes the storage id
        // rather than a path.
        "Delete" => ctx.vfs.purge(&entry_id(entry)),
        "Restore" => ctx.vfs.restore(&entry_id(entry)),
        "Empty Recycle Bin" => ctx.vfs.empty_trash().map(|_| ()),
        _ => Ok(()),
    }
}

/// The selected entry's name, or an error describing its disappearance.
fn entry_name(entry: Option<&vfs::Entry>) -> String {
    entry.map(|e| e.name.clone()).unwrap_or_default()
}

/// The selected entry's storage id, or an empty id when it vanished.
fn entry_id(entry: Option<&vfs::Entry>) -> String {
    entry.map(|e| e.id.clone()).unwrap_or_default()
}

/// The status-bar caption for the current listing.
fn status_caption(transferring: bool, count: usize) -> String {
    if transferring {
        return "Copying files…".to_owned();
    }
    if count == 1 {
        return "1 object".to_owned();
    }
    format!("{count} objects")
}

/// Draws the Recycle Bin's properties body: where the item came from.
fn draw_trash_properties(ui: &mut egui::Ui, ctx: &AppCtx, entry: &vfs::Entry) {
    let original = ctx
        .vfs
        .list_trash()
        .ok()
        .and_then(|items| items.into_iter().find(|item| item.id == entry.id))
        .map(|item| item.original.replace('/', "\\"))
        .unwrap_or_default();
    let shown = if original.is_empty() {
        "unknown".to_owned()
    } else {
        original
    };
    ui.label(format!("Original Location: {shown}"));
    ui.label(format!("Size: {} bytes", entry.size));
}

/// Draws an ordinary file's properties body: location, size, timestamp.
fn draw_file_properties(ui: &mut egui::Ui, ctx: &AppCtx, path: &str, entry: &vfs::Entry) {
    ui.label(format!("Location: {}", path.replace('/', "\\")));
    ui.label(format!("Size: {} bytes", entry.size));
    if let Some(modified) = entry.modified {
        let date: chrono::DateTime<chrono::Local> = modified.into();
        ui.label(format!(
            "Modified: {}",
            date.format("%A, %B %d, %Y, %H:%M:%S")
        ));
    }
    ui.label(format!(
        "Host path: {}",
        ctx.vfs.resolve(&vfs::join(path, &entry.name)).display()
    ));
}

/// One toolbar button: icon, caption, whether it accepts clicks, and the action
/// code it reports when pressed.
#[derive(Clone, Copy)]
struct ToolbarButton {
    /// Atlas key for the icon, relative to the asset root.
    icon: &'static str,
    /// Caption drawn beside the icon; empty means icon-only.
    label: &'static str,
    /// Whether the button accepts clicks; disabled buttons paint greyed out.
    enabled: bool,
    /// Navigation the button requests: 1 Back, 2 Forward, 3 Up, 0 no effect.
    action: u8,
}

/// Navigation the user asked for by clicking the toolbar.
///
/// Batched into one value because the bar and the per-button painter both need
/// to raise flags. Threading three `&mut bool` separately pushes the button
/// painter past the six-parameter limit and reads worse at every call site.
#[derive(Default)]
struct ToolbarRequests {
    /// The user asked to step back one history entry.
    back: bool,
    /// The user asked to step forward one history entry.
    forward: bool,
    /// The user asked to move to the parent folder.
    up: bool,
}

impl ToolbarRequests {
    /// Raises the flag named by a button's action code.
    fn apply(&mut self, action: u8) {
        match action {
            1 => self.back = true,
            2 => self.forward = true,
            3 => self.up = true,
            _ => {}
        }
    }
}

/// Draws the navigation toolbar and records the buttons the user pressed.
fn draw_toolbar(
    ui: &mut egui::Ui,
    assets: &mut Assets,
    bar: Rect,
    can_back: bool,
    can_forward: bool,
    requests: &mut ToolbarRequests,
) {
    ui.painter().line_segment(
        [bar.left_bottom(), bar.right_bottom()],
        Stroke::new(1.0, theme::rgba(0x000000, 26)),
    );
    let buttons = [
        ToolbarButton {
            icon: "windowsIcons/back.png",
            label: "Back",
            enabled: can_back,
            action: 1,
        },
        ToolbarButton {
            icon: "windowsIcons/forward.png",
            label: "Forward",
            enabled: can_forward,
            action: 2,
        },
        ToolbarButton {
            icon: "windowsIcons/up.png",
            label: "Up",
            enabled: true,
            action: 3,
        },
        ToolbarButton {
            icon: "windowsIcons/299(32x32).png",
            label: "Search",
            enabled: true,
            action: 0,
        },
    ];
    let mut x = bar.left() + 4.0;
    for button in buttons {
        x += draw_toolbar_button(ui, assets, bar, x, button, requests);
    }
}

/// Draws one toolbar button and returns the horizontal space it consumed.
///
/// Returns the width plus the two-point gap that separates buttons.
fn draw_toolbar_button(
    ui: &mut egui::Ui,
    assets: &mut Assets,
    bar: Rect,
    x: f32,
    button: ToolbarButton,
    requests: &mut ToolbarRequests,
) -> f32 {
    let font = FontId::proportional(11.0);
    let icon_only = button.icon.ends_with("back.png") || button.icon.ends_with("forward.png");
    let label_width = if button.label.is_empty() {
        0.0
    } else {
        fonts_measure(ui, button.label, &font) + 4.0
    };
    let width = if icon_only {
        30.0
    } else {
        22.0 + 4.0 + label_width
    };
    let rect = Rect::from_min_size(
        Pos2::new(x, bar.top() + 1.0),
        Vec2::new(width, bar.height() - 2.0),
    );
    let response = ui.interact(rect, Id::new(("exp-tb", button.label)), Sense::click());
    draw_toolbar_icon(ui, assets, button.icon, rect, width, button.enabled);
    if !button.label.is_empty() && width > 30.0 {
        ui.painter().text(
            Pos2::new(rect.left() + 22.0, rect.center().y),
            Align2::LEFT_CENTER,
            button.label,
            font,
            if button.enabled {
                Color32::BLACK
            } else {
                Color32::from_gray(140)
            },
        );
    }
    if button.enabled && response.clicked() {
        requests.apply(button.action);
    }
    width + 2.0
}

/// Draws a toolbar button's icon, tinted grey when disabled.
fn draw_toolbar_icon(
    ui: &mut egui::Ui,
    assets: &mut Assets,
    icon: &str,
    rect: Rect,
    width: f32,
    enabled: bool,
) {
    let tint = if enabled {
        Color32::WHITE
    } else {
        Color32::from_gray(180)
    };
    let icon_rect = Rect::from_center_size(
        Pos2::new(rect.left() + width.min(30.0) / 2.0, rect.center().y),
        Vec2::splat(if width >= 30.0 { 30.0 } else { 20.0 }),
    );
    assets.image_tinted(ui.painter(), icon, icon_rect, tint);
}

/// Draws the address bar and reports whether the user committed the address.
fn draw_address(ui: &mut egui::Ui, assets: &mut Assets, bar: Rect, path: &mut String) -> bool {
    ui.painter().line_segment(
        [bar.left_top(), bar.right_top()],
        Stroke::new(1.0, theme::rgba(0xffffff, 178)),
    );
    let font = FontId::proportional(11.0);
    let inner = Rect::from_min_max(
        Pos2::new(bar.left() + 2.0, bar.top()),
        Pos2::new(bar.right() - 2.0, bar.bottom() - 2.0),
    );
    let label_width = draw_address_label(ui, inner, &font);
    let go = draw_go_button(ui, assets, inner, &font);
    let field = draw_address_box(ui, assets, inner, label_width, go.left(), &font);
    let response = ui.put(
        field,
        egui::TextEdit::singleline(path)
            .font(font)
            .frame(egui::Frame::NONE),
    );
    let enter = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    let go_response = ui.interact(go, Id::new("explorer-go"), Sense::click());
    enter || go_response.clicked()
}

/// Draws the "Address" label and returns the space it occupies.
fn draw_address_label(ui: &egui::Ui, inner: Rect, font: &FontId) -> f32 {
    let label_width = fonts_measure(ui, "Address", font) + 10.0;
    ui.painter().text(
        Pos2::new(inner.left() + 5.0, inner.center().y),
        Align2::LEFT_CENTER,
        "Address",
        font.clone(),
        theme::rgba(0x000000, 128),
    );
    label_width
}

/// Draws the Go button at the right end of the address bar.
fn draw_go_button(ui: &mut egui::Ui, assets: &mut Assets, inner: Rect, font: &FontId) -> Rect {
    let go_width = 5.0 + 16.0 + 3.0 + fonts_measure(ui, "Go", font) + 18.0;
    let go = Rect::from_min_size(
        Pos2::new(inner.right() - go_width, inner.top()),
        Vec2::new(go_width, inner.height()),
    );
    assets.image_fit(
        ui.painter(),
        "windowsIcons/290.png",
        Rect::from_center_size(
            Pos2::new(go.left() + 13.0, go.center().y),
            Vec2::splat(16.0),
        ),
    );
    ui.painter().text(
        Pos2::new(go.left() + 24.0, go.center().y),
        Align2::LEFT_CENTER,
        "Go",
        font.clone(),
        Color32::BLACK,
    );
    go
}

/// Draws the sunken address field and returns the rectangle for its text.
fn draw_address_box(
    ui: &mut egui::Ui,
    assets: &mut Assets,
    inner: Rect,
    label_width: f32,
    go_left: f32,
    _font: &FontId,
) -> Rect {
    let box_rect = Rect::from_min_max(
        Pos2::new(inner.left() + label_width, inner.top()),
        Pos2::new(go_left, inner.bottom()),
    );
    ui.painter().rect_filled(box_rect, 0.0, Color32::WHITE);
    ui.painter().rect_stroke(
        box_rect,
        0.0,
        Stroke::new(1.0, theme::rgba(0x7a7aff, 153)),
        StrokeKind::Inside,
    );
    assets.image_fit(
        ui.painter(),
        "windowsIcons/folder.png",
        Rect::from_min_size(
            Pos2::new(box_rect.left() + 2.0, box_rect.center().y - 7.0),
            Vec2::splat(14.0),
        ),
    );
    Rect::from_min_max(
        box_rect.min + Vec2::new(18.0, 1.0),
        box_rect.max - Vec2::new(2.0, 1.0),
    )
}

/// Draws the blue task pane with its three XP cards.
fn draw_task_pane(ui: &mut egui::Ui, assets: &mut Assets, left: Rect, path: &str) {
    let x = left.left() + 10.0;
    let width = LEFT_W - 20.0;
    let mut y = left.top() + 10.0;
    y = card(
        ui,
        assets,
        CardBox { x, y, width },
        "System Tasks",
        &[
            ("windowsIcons/view-info.ico", "View system information"),
            ("windowsIcons/302(16x16).png", "Add or remove programs"),
            ("windowsIcons/300(16x16).png", "Change a setting"),
        ],
    );
    y = card(
        ui,
        assets,
        CardBox { x, y, width },
        "Other Places",
        &[
            ("windowsIcons/676(16x16).png", "My Computer"),
            ("windowsIcons/308(16x16).png", "My Documents"),
            ("windowsIcons/318(16x16).png", "Shared Documents"),
            ("windowsIcons/300(16x16).png", "Control Panel"),
        ],
    );
    let folder_name = vfs::basename(path);
    let details = vec![
        ("windowsIcons/folder.png", folder_name.as_str()),
        ("windowsIcons/folder.png", "File Folder"),
    ];
    let _ = card_owned(ui, assets, CardBox { x, y, width }, "Details", &details);
}

/// Where a task-pane card is drawn: its left edge, top edge, and width.
///
/// Exists so the card painters take their placement as one value rather than
/// threading three loose floats through every call and helper.
#[derive(Clone, Copy)]
struct CardBox {
    /// Left edge of the card, in points.
    x: f32,
    /// Top edge of the card, in points.
    y: f32,
    /// Full width of the card, in points.
    width: f32,
}

/// Draws one task-pane card and returns the y coordinate below it.
fn card(
    ui: &mut egui::Ui,
    assets: &mut Assets,
    card_box: CardBox,
    title: &str,
    rows: &[(&'static str, &str)],
) -> f32 {
    let owned: Vec<(&str, &str)> = rows.iter().map(|(icon, text)| (*icon, *text)).collect();
    card_owned(ui, assets, card_box, title, &owned)
}

/// Draws one task-pane card from owned row labels and returns the next y.
///
/// A card is a 23-point gradient header with a collapse glyph, over a lighter
/// body holding one icon-and-label row per entry.
fn card_owned(
    ui: &mut egui::Ui,
    assets: &mut Assets,
    card_box: CardBox,
    title: &str,
    rows: &[(&str, &str)],
) -> f32 {
    let CardBox { x, y, width } = card_box;
    let header_height = 23.0;
    let row_height = 16.0;
    let body_height = 5.0 + rows.len() as f32 * row_height + 5.0;
    let card = Rect::from_min_size(
        Pos2::new(x, y),
        Vec2::new(width, header_height + body_height),
    );
    let header = Rect::from_min_size(card.min, Vec2::new(width, header_height));
    draw_card_header(ui, assets, header, title);
    let body = Rect::from_min_size(
        Pos2::new(card.left(), header.bottom()),
        Vec2::new(width, body_height),
    );
    draw_card_body(ui, assets, body, rows, row_height);
    card.bottom() + 12.0
}

/// Draws a task-pane card header with its title and collapse glyph.
fn draw_card_header(ui: &egui::Ui, assets: &mut Assets, header: Rect, title: &str) {
    theme::gradient(
        ui.painter(),
        header,
        &[
            (0.0, theme::rgb(0xf0f0ff)),
            (0.3, theme::rgb(0xf0f0ff)),
            (1.0, theme::rgb(0xa8bcff)),
        ],
        false,
    );
    ui.painter().text(
        Pos2::new(header.left() + 11.0, header.center().y),
        Align2::LEFT_CENTER,
        title,
        fonts::bold(11.0),
        theme::XP_PANEL_TEXT,
    );
    assets.image_fit(
        ui.painter(),
        "windowsIcons/pullup.png",
        Rect::from_min_size(
            Pos2::new(header.right() - 20.0, header.center().y - 9.0),
            Vec2::splat(18.0),
        ),
    );
}

/// Draws a card's gradient body and one icon-and-label row per entry.
fn draw_card_body(
    ui: &egui::Ui,
    assets: &mut Assets,
    body: Rect,
    rows: &[(&str, &str)],
    row_height: f32,
) {
    theme::gradient(
        ui.painter(),
        body,
        &[
            (0.0, theme::rgb(0xb4c8fb)),
            (0.5, theme::rgb(0xa4b9fb)),
            (1.0, theme::rgb(0xb4c8fb)),
        ],
        false,
    );
    let font = FontId::proportional(10.0);
    let mut y = body.top() + 5.0;
    for (icon, text) in rows {
        assets.image_fit(
            ui.painter(),
            icon,
            Rect::from_min_size(Pos2::new(body.left() + 10.0, y + 1.0), Vec2::splat(14.0)),
        );
        ui.painter().text(
            Pos2::new(body.left() + 29.0, y + 7.0),
            Align2::LEFT_CENTER,
            *text,
            font.clone(),
            theme::XP_PANEL_TEXT,
        );
        y += row_height;
    }
}

/// Draws the icon grid for the current folder.
///
/// Selection, context menus and activation are all recorded in `outcome` so the
/// caller can apply them after the entry borrow ends.
#[allow(clippy::too_many_arguments)]
fn draw_files(
    ui: &mut egui::Ui,
    assets: &mut Assets,
    right: Rect,
    path: &str,
    entries: &[vfs::Entry],
    options: &FolderOptions,
    selected: &mut Option<String>,
    outcome: &mut FileOutcome,
) {
    let columns = ((right.width() - 16.0) / CELL_W).floor().max(1.0) as usize;
    crate::apps::place(ui, right, |ui| {
        egui::ScrollArea::vertical()
            .id_salt(("explorer-files", path))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let origin = ui.cursor().min;
                for (index, entry) in entries.iter().enumerate() {
                    draw_file_cell(
                        ui, assets, path, entry, index, columns, origin, options, selected, outcome,
                    );
                }
                let rows = entries.len().div_ceil(columns);
                ui.allocate_space(Vec2::new(right.width() - 16.0, rows as f32 * CELL_H + 16.0));
            });
    });
}

/// Draws one icon cell and handles its interaction.
#[allow(clippy::too_many_arguments)]
fn draw_file_cell(
    ui: &mut egui::Ui,
    assets: &mut Assets,
    path: &str,
    entry: &vfs::Entry,
    index: usize,
    columns: usize,
    origin: Pos2,
    options: &FolderOptions,
    selected: &mut Option<String>,
    outcome: &mut FileOutcome,
) {
    let column = index % columns;
    let row = index / columns;
    let cell = Rect::from_min_size(
        Pos2::new(
            origin.x + 8.0 + column as f32 * CELL_W,
            origin.y + 8.0 + row as f32 * CELL_H,
        ),
        Vec2::new(CELL_W - 6.0, CELL_H - 6.0),
    );
    let response = ui.interact(
        cell,
        ui.id().with(("exp-item", path, &entry.id)),
        Sense::click(),
    );
    if response.clicked() || response.secondary_clicked() {
        *selected = Some(entry.id.clone());
    }
    response.context_menu(|ui| {
        context_menu_items(ui, path, entry, outcome);
    });
    let is_selected = selected.as_deref() == Some(entry.id.as_str());
    if is_selected {
        ui.painter().rect_filled(cell, 2.0, theme::rgb(0x316ac5));
    }
    draw_file_icon(ui, assets, cell, entry);
    draw_file_caption(ui, cell, entry, options, is_selected);
    if options.single_click && response.hovered() {
        *selected = Some(entry.id.clone());
    }
    if response.double_clicked() || (options.single_click && response.clicked()) {
        activate_entry(path, entry, outcome);
    }
}

/// Fills the context menu for one entry, which differs inside the bin.
fn context_menu_items(
    ui: &mut egui::Ui,
    path: &str,
    entry: &vfs::Entry,
    outcome: &mut FileOutcome,
) {
    if path == vfs::TRASH_XP {
        for action in ["Restore", "Delete"] {
            if ui.button(action).clicked() {
                outcome.pending_action = Some(action.to_owned());
                ui.close();
            }
        }
        return;
    }
    if ui.button("Open").clicked() {
        activate_entry(path, entry, outcome);
        ui.close();
    }
    ui.separator();
    for action in ["Cut", "Copy", "Rename", "Delete", "Properties"] {
        if ui.button(action).clicked() {
            outcome.pending_action = Some(action.to_owned());
            ui.close();
        }
    }
}

/// Records the effect of opening one entry: navigate into folders, open files.
fn activate_entry(path: &str, entry: &vfs::Entry, outcome: &mut FileOutcome) {
    if entry.is_dir {
        outcome.navigate_to = Some(vfs::join(path, &entry.name));
    } else {
        outcome.launch = Some(xp_path(path, &entry.name));
    }
}

/// Draws an entry's icon, centred near the top of its cell.
fn draw_file_icon(ui: &egui::Ui, assets: &mut Assets, cell: Rect, entry: &vfs::Entry) {
    assets.image_fit(
        ui.painter(),
        icon_for(entry),
        Rect::from_center_size(
            Pos2::new(cell.center().x, cell.top() + 24.0),
            Vec2::splat(32.0),
        ),
    );
}

/// Draws an entry's caption and, for folders, XP's "File Folder" subtitle.
fn draw_file_caption(
    ui: &egui::Ui,
    cell: Rect,
    entry: &vfs::Entry,
    options: &FolderOptions,
    is_selected: bool,
) {
    let font = FontId::proportional(11.0);
    let color = if is_selected {
        Color32::WHITE
    } else {
        Color32::BLACK
    };
    let label = caption_for(entry, options);
    let shown = theme::ellipsize(ui.painter(), &label, &font, cell.width() - 4.0);
    ui.painter().text(
        Pos2::new(cell.center().x, cell.top() + 50.0),
        Align2::CENTER_CENTER,
        shown,
        font,
        color,
    );
    if !entry.is_dir {
        return;
    }
    ui.painter().text(
        Pos2::new(cell.center().x, cell.top() + 63.0),
        Align2::CENTER_CENTER,
        "File Folder",
        FontId::proportional(10.0),
        if is_selected {
            Color32::WHITE
        } else {
            theme::rgba(0x000000, 120)
        },
    );
}

/// The caption shown under an icon, honouring "hide known extensions".
fn caption_for(entry: &vfs::Entry, options: &FolderOptions) -> String {
    if !options.hide_extensions || entry.is_dir {
        return entry.name.clone();
    }
    let extension = entry
        .name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if !HIDDEN_EXTENSIONS.contains(&extension.as_str()) {
        return entry.name.clone();
    }
    entry
        .name
        .rsplit_once('.')
        .map(|(stem, _)| stem)
        .unwrap_or(&entry.name)
        .to_owned()
}

/// Resolves by id rather than display name so sorted refreshes cannot silently
/// retarget a file operation to a neighbouring item.
fn selected_entry<'a>(
    selected: &Option<String>,
    entries: &'a [vfs::Entry],
) -> Option<&'a vfs::Entry> {
    let id = selected.as_deref()?;
    entries.iter().find(|entry| entry.id == id)
}

/// Clears a selection that no longer exists in the listing.
fn reconcile_selection(selected: &mut Option<String>, entries: &[vfs::Entry]) {
    if selected_entry(selected, entries).is_none() {
        *selected = None;
    }
}

/// Pairs a folder's XP path with one entry name.
fn xp_path(dir: &str, name: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(vfs::join(dir, name))
}

/// Reports whether a name has an extension the shell will launch.
fn is_executable(name: &str) -> bool {
    let extension = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    matches!(extension.as_str(), "exe" | "com" | "bat")
}

/// Picks the icon asset for one entry from its folder flag and extension.
fn icon_for(entry: &vfs::Entry) -> &'static str {
    if entry.is_dir {
        return "windowsIcons/folder.png";
    }
    let extension = entry
        .name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match extension.as_str() {
        "exe" | "com" => "windowsIcons/300(32x32).png",
        "txt" | "ini" | "log" | "cfg" => "windowsIcons/327(32x32).png",
        _ => "windowsIcons/327(32x32).png",
    }
}

/// Measures the advance width of `text` in `font`.
fn fonts_measure(ui: &egui::Ui, text: &str, font: &FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), font.clone(), Color32::BLACK)
        .size()
        .x
}

#[cfg(test)]
mod selection_tests {
    use super::*;

    /// Builds a file entry whose id and name agree.
    fn entry(name: &str) -> vfs::Entry {
        vfs::Entry {
            name: name.to_owned(),
            id: name.to_owned(),
            is_dir: false,
            size: 0,
            modified: None,
        }
    }

    /// A refresh that inserts and re-sorts entries must keep the selection.
    #[test]
    fn refresh_preserves_selection_after_insert_and_sort() {
        let mut selected = Some("report.txt".to_owned());
        let entries = vec![entry("aaa.txt"), entry("report.txt"), entry("zzz.txt")];
        reconcile_selection(&mut selected, &entries);
        assert_eq!(
            selected_entry(&selected, &entries).unwrap().name,
            "report.txt"
        );
        let reordered = vec![entry("zzz.txt"), entry("report.txt")];
        reconcile_selection(&mut selected, &reordered);
        assert_eq!(
            selected_entry(&selected, &reordered).unwrap().name,
            "report.txt"
        );
    }

    /// A selection that vanished must not retarget a neighbour with the same
    /// position in the list.
    #[test]
    fn deleted_or_hidden_selection_does_not_target_replacement() {
        let mut selected = Some("report.txt".to_owned());
        reconcile_selection(&mut selected, &[entry("another.txt")]);
        assert_eq!(selected, None);
        assert!(selected_entry(&selected, &[entry("another.txt")]).is_none());
    }

    /// Two files recycled under the same name share a display name but must
    /// stay separately selectable, which is what the `id` field is for.
    #[test]
    fn recycle_bin_selection_uses_id_not_display_name() {
        let mut a = entry("notes.txt");
        a.id = "100-notes.txt".to_owned();
        let mut b = entry("notes.txt");
        b.id = "200-notes.txt".to_owned();
        let entries = vec![a, b];
        let mut selected = Some("200-notes.txt".to_owned());
        reconcile_selection(&mut selected, &entries);
        assert_eq!(
            selected_entry(&selected, &entries).unwrap().id,
            "200-notes.txt"
        );
    }
}
