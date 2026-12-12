//! Registry Editor — XP-style key tree and value list backed by Wine's registry.
//!
//! The window reads the persisted Wine hive files and edits them only through
//! `reg.exe`; a hive file is never written directly. This module owns the
//! presentation and the pending-command channel — locating and invoking Wine is
//! [`crate::platform::wine`]'s concern.

use crate::apps::{place, AppCtx, XpApp};
use crate::ui::theme;
use egui::{Color32, Rect, Vec2};
use std::collections::BTreeSet;

/// Registry hives, in the order Regedit lists them.
///
/// The index into this table is also the persisted view state, so the order is
/// part of Regedit's on-screen contract and must not be reshuffled.
const HIVES: [&str; 5] = [
    "HKEY_CLASSES_ROOT",
    "HKEY_CURRENT_USER",
    "HKEY_LOCAL_MACHINE",
    "HKEY_USERS",
    "HKEY_CURRENT_CONFIG",
];

/// Height of the menu strip, matching XP's menu font metrics.
const MENU_H: f32 = 24.0;

/// Height of the address strip below the menu.
const ADDRESS_H: f32 = 24.0;

/// Height of the status strip that shows the full key path.
const STATUS_H: f32 = 22.0;

/// Share of the body width given to the key tree.
const TREE_FRACTION: f32 = 0.36;

/// Widest the key tree may grow before it stops taking space from the values.
const TREE_MAX_WIDTH: f32 = 260.0;

/// Deepest key nesting the tree walks.
///
/// A real hive is nowhere near this deep; the cap only stops a cyclic or
/// pathological hive from recursing until the stack runs out.
const MAX_TREE_DEPTH: usize = 32;

/// How often a pending `reg.exe` result is polled, in milliseconds.
const POLL_INTERVAL_MS: u64 = 100;

/// Label of the empty default value XP shows for a key without one.
const DEFAULT_VALUE_NAME: &str = "(Default)";

/// Shown as a value's data when the key has no value set.
const UNSET_VALUE_DATA: &str = "(value not set)";

/// One registry value as the value list shows it.
///
/// Kept as owned strings rather than a typed enum because Regedit prints the
/// type name and the raw data side by side, exactly as the hive spells them.
#[derive(Clone, Debug)]
pub struct RegValue {
    /// Value name; `(Default)` for the hive's unnamed value.
    pub name: String,
    /// Hive type name, for example `REG_SZ` or `REG_DWORD`.
    pub reg_type: String,
    /// Value data rendered the way Regedit shows it.
    pub data: String,
}

impl RegValue {
    /// Builds the placeholder row a key without a default value still shows.
    fn unset_default() -> Self {
        Self {
            name: DEFAULT_VALUE_NAME.to_owned(),
            reg_type: "REG_SZ".to_owned(),
            data: UNSET_VALUE_DATA.to_owned(),
        }
    }
}

/// Registry Editor window state.
///
/// # Invariants
///
/// * `address` always names `full_key()` for the hive and subkey currently
///   loaded; it is only edited by [`RegEdit::reload`] and the address field.
/// * `values` always starts with a `(Default)` row, so the grid never jumps
///   when a key gains or loses its unnamed value.
pub struct RegEdit {
    /// Index into [`HIVES`] of the selected hive.
    selected_hive: usize,
    /// Key path below the hive, without the hive's own name.
    subkey: String,
    /// Values of the selected key, `(Default)` first.
    values: Vec<RegValue>,
    /// Every key name found in the selected hive, as a flat sorted list.
    keys: Vec<String>,
    /// Editable address-bar text.
    address: String,
    /// Index into `values` of the highlighted row.
    selected_value: Option<usize>,
    /// Value name being edited in the dialog.
    edit_name: String,
    /// Value type being edited in the dialog.
    edit_type: String,
    /// Value data being edited in the dialog.
    edit_data: String,
    /// Whether the edit dialog is open.
    editing: bool,
    /// Last failure, shown in an error window until dismissed.
    error: String,
    /// Result channel of the registry command that is still running.
    pending: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
}

impl Default for RegEdit {
    /// Opens on the current Windows version key, as Regedit does.
    fn default() -> Self {
        let mut app = Self {
            selected_hive: 2,
            subkey: "Software\\Microsoft\\Windows\\CurrentVersion".to_owned(),
            values: Vec::new(),
            keys: Vec::new(),
            address: String::new(),
            selected_value: None,
            edit_name: String::new(),
            edit_type: "REG_SZ".to_owned(),
            edit_data: String::new(),
            editing: false,
            error: String::new(),
            pending: None,
        };
        app.reload();
        app
    }
}

/// Decodes the backslash escapes Wine writes inside registry strings.
///
/// Wine doubles every backslash in a hive file and escapes newlines, carriage
/// returns and tabs; the editor shows the text XP's own Regedit would show.
fn unescape(value: &str) -> String {
    let mut result = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            result.push(c);
            continue;
        }
        if let Some(next) = chars.next() {
            result.push(match next {
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                other => other,
            });
        }
    }
    result
}

/// Extracts the key path from one `[Key]` header line.
///
/// Wine headers have doubled backslashes and a timestamp after the closing
/// bracket, so the path is decoded before it is compared with the hive prefix.
fn header(line: &str) -> Option<String> {
    let line = line.strip_prefix('[')?;
    Some(unescape(line.split_once(']')?.0))
}

/// Parses one `"name"=data` line into a typed value.
///
/// Returns `None` for anything that is not a value — comments, blank lines and
/// the header line itself — so callers can ignore those without branching.
fn parse_value(line: &str) -> Option<RegValue> {
    let (name, value) = line.split_once('=')?;
    if !(name.starts_with('"') || name == "@") {
        return None;
    }
    let name = if name == "@" {
        DEFAULT_VALUE_NAME.to_owned()
    } else {
        unescape(name.trim_matches('"'))
    };
    let (reg_type, data) = typed_data(value)?;
    Some(RegValue {
        name,
        reg_type: reg_type.to_owned(),
        data,
    })
}

/// Reads the type prefix Wine uses and returns the type name with its data.
///
/// The hive spells types as `dword:`, `hex(2):`, `hex(7):` and `hex:`, or as a
/// bare quoted string for `REG_SZ`. Anything else is not a value this editor
/// can show, which is why the caller drops it.
fn typed_data(value: &str) -> Option<(&'static str, String)> {
    if let Some(data) = value.strip_prefix("dword:") {
        return Some(("REG_DWORD", u32::from_str_radix(data, 16).ok()?.to_string()));
    }
    if let Some(data) = value.strip_prefix("hex(2):") {
        return Some(("REG_EXPAND_SZ", data.to_owned()));
    }
    if let Some(data) = value.strip_prefix("hex(7):") {
        return Some(("REG_MULTI_SZ", data.to_owned()));
    }
    if let Some(data) = value.strip_prefix("hex:") {
        return Some(("REG_BINARY", data.to_owned()));
    }
    if value.starts_with('"') {
        return Some(("REG_SZ", unescape(value.trim_matches('"'))));
    }
    None
}

/// The hive file and the fixed key prefix that belongs to one [`HIVES`] entry.
///
/// The prefix exists because two hives are views onto the same file:
/// `HKEY_CLASSES_ROOT` is `Software\Classes` inside `system.reg`, and
/// `HKEY_CURRENT_CONFIG` is the hardware profile subtree.
fn hive_source(hive: usize) -> (&'static str, &'static str) {
    match hive {
        0 => ("system.reg", "Software\\Classes"),
        1 => ("user.reg", ""),
        2 => ("system.reg", ""),
        3 => ("userdef.reg", ""),
        _ => (
            "system.reg",
            "System\\CurrentControlSet\\Hardware Profiles\\Current",
        ),
    }
}

/// Strips the hive's fixed prefix from one header path.
///
/// Returns the empty string for the prefix key itself and `None` for a key that
/// lives outside this hive's readable subtree.
fn relative_key(key: &str, prefix: &str) -> Option<String> {
    if prefix.is_empty() {
        return Some(key.to_owned());
    }
    if key.eq_ignore_ascii_case(prefix) {
        return Some(String::new());
    }
    let wanted = format!("{}\\", prefix.to_ascii_lowercase());
    if !key.to_ascii_lowercase().starts_with(&wanted) {
        return None;
    }
    Some(key[prefix.len() + 1..].to_owned())
}

/// The immediate child key names under one parent path.
fn child_names(keys: &[String], parent: &str) -> BTreeSet<String> {
    let prefix = if parent.is_empty() {
        String::new()
    } else {
        format!("{parent}\\")
    };
    keys.iter()
        .filter_map(|key| key.strip_prefix(&prefix))
        .filter_map(|rest| rest.split('\\').next())
        .filter(|child| !child.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Joins a parent path and a child name with the registry separator.
fn join_key(parent: &str, child: &str) -> String {
    if parent.is_empty() {
        child.to_owned()
    } else {
        format!("{parent}\\{child}")
    }
}

/// What the key tree asked for this frame.
#[derive(Default)]
struct TreeChoice {
    /// Hive row the user clicked, if any.
    hive: Option<usize>,
    /// Key path the user clicked, if any.
    navigate: Option<String>,
}

/// The bands of one Registry Editor frame, in screen coordinates.
struct RegLayout {
    /// Menu strip.
    menu: Rect,
    /// Address strip.
    address: Rect,
    /// Everything between the address strip and the status strip.
    body: Rect,
    /// Key tree column.
    left: Rect,
    /// Value list column.
    right: Rect,
}

impl RegLayout {
    /// Splits `area` into the menu, address, body and the two columns.
    ///
    /// # Arguments
    ///
    /// * `area` - the window's content rectangle.
    fn of(area: Rect) -> Self {
        let menu = Rect::from_min_size(area.min, Vec2::new(area.width(), MENU_H));
        let address = Rect::from_min_size(
            egui::pos2(area.left() + 4.0, menu.bottom()),
            Vec2::new(area.width() - 8.0, ADDRESS_H),
        );
        let body = Rect::from_min_max(
            egui::pos2(area.left(), address.bottom()),
            area.max - Vec2::new(0.0, STATUS_H),
        );
        let tree_width = (body.width() * TREE_FRACTION).min(TREE_MAX_WIDTH);
        let left = Rect::from_min_size(body.min, Vec2::new(tree_width, body.height()));
        let right = Rect::from_min_max(egui::pos2(left.right() + 4.0, body.top()), body.max);
        Self {
            menu,
            address,
            body,
            left,
            right,
        }
    }
}

impl RegEdit {
    /// The full registry path of the selected key, hive included.
    fn full_key(&self) -> String {
        if self.subkey.is_empty() {
            return HIVES[self.selected_hive].to_owned();
        }
        format!("{}\\{}", HIVES[self.selected_hive], self.subkey)
    }

    /// Reloads the key and value lists from the selected hive's file.
    ///
    /// The address bar is updated first so a failed read still leaves the
    /// window pointing at the key the user asked for, and the error names the
    /// file that could not be read.
    fn reload(&mut self) {
        self.address = self.full_key();
        self.values.clear();
        self.keys.clear();
        self.selected_value = None;
        let Some(content) = self.read_hive() else {
            return;
        };
        self.error.clear();
        self.collect_keys(&content);
        self.ensure_default_value();
    }

    /// Reads the selected hive file, reporting a read failure in the window.
    fn read_hive(&mut self) -> Option<String> {
        let (file, _) = hive_source(self.selected_hive);
        let path = crate::platform::wine::prefix().join(file);
        match std::fs::read_to_string(&path) {
            Ok(content) => Some(content),
            Err(error) => {
                self.error = format!("Cannot read {}: {error}", path.display());
                None
            }
        }
    }

    /// Walks the hive text, collecting key headings and the selected key's values.
    ///
    /// A hive is a flat file whose `[Key]` headers open a scope and whose
    /// `"name"=data` lines belong to the most recent header, so one pass that
    /// remembers the current header is enough.
    fn collect_keys(&mut self, content: &str) {
        let (_, prefix) = hive_source(self.selected_hive);
        let mut current: Option<String> = None;
        for line in content.lines() {
            let Some(parsed) = header(line) else {
                self.collect_value(line, current.as_deref());
                continue;
            };
            let key = relative_key(&parsed, prefix);
            if let Some(name) = key.as_deref() {
                self.keys.push(name.to_owned());
            }
            current = key;
        }
        self.keys.sort();
        self.keys.dedup();
    }

    /// Records one value line when it belongs to the selected key.
    fn collect_value(&mut self, line: &str, current: Option<&str>) {
        let Some(key) = current else {
            return;
        };
        if !key.eq_ignore_ascii_case(&self.subkey) {
            return;
        }
        if let Some(value) = parse_value(line) {
            self.values.push(value);
        }
    }

    /// Guarantees the list starts with the `(Default)` row XP always shows.
    fn ensure_default_value(&mut self) {
        if self
            .values
            .iter()
            .any(|value| value.name == DEFAULT_VALUE_NAME)
        {
            return;
        }
        self.values.insert(0, RegValue::unset_default());
    }

    /// Jumps to a typed registry path, accepting `My Computer\` and slashes.
    ///
    /// An unrecognised hive is reported instead of navigated, because silently
    /// staying put would look like the Go button did nothing.
    fn navigate(&mut self, path: &str) {
        let path = path
            .trim()
            .trim_start_matches("My Computer\\")
            .replace('/', "\\");
        let (hive, key) = path.split_once('\\').unwrap_or((&path, ""));
        let Some(index) = HIVES
            .iter()
            .position(|name| name.eq_ignore_ascii_case(hive))
        else {
            self.error =
                "Enter a full registry path starting with HKEY_LOCAL_MACHINE or another hive."
                    .to_owned();
            return;
        };
        self.selected_hive = index;
        self.subkey = key.to_owned();
        self.reload();
    }

    /// Opens the edit dialog prefilled from the selected value.
    fn begin_edit(&mut self) {
        let Some(value) = self.selected_value.and_then(|index| self.values.get(index)) else {
            return;
        };
        self.edit_name = if value.name == DEFAULT_VALUE_NAME {
            String::new()
        } else {
            value.name.clone()
        };
        self.edit_type = value.reg_type.clone();
        self.edit_data = if value.data == UNSET_VALUE_DATA {
            String::new()
        } else {
            value.data.clone()
        };
        self.editing = true;
    }

    /// Applies the edit dialog through `reg.exe`, off the UI thread.
    ///
    /// The command runs on a worker thread because `reg.exe` under Wine can take
    /// seconds; the result arrives through `pending` and is polled each frame.
    fn save_value(&mut self) {
        let key = self.full_key();
        let name = self.edit_name.clone();
        let reg_type = self.edit_type.clone();
        let data = self.edit_data.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        self.pending = Some(receiver);
        std::thread::spawn(move || {
            let mut args = vec!["add".to_owned(), key];
            if name.is_empty() {
                args.push("/ve".to_owned());
            } else {
                args.extend(["/v".to_owned(), name]);
            }
            args.extend([
                "/t".to_owned(),
                reg_type,
                "/d".to_owned(),
                data,
                "/f".to_owned(),
            ]);
            let result = crate::platform::wine::registry_command(&args).map_err(|e| e.to_string());
            let _ = sender.send(result);
        });
    }

    /// Collects the result of the last `reg.exe` command, if it has arrived.
    fn poll_pending(&mut self, ui: &egui::Ui) {
        let received = match self.pending.as_ref() {
            Some(receiver) => receiver.try_recv(),
            None => return,
        };
        match received {
            Ok(result) => self.finish_pending(result),
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(POLL_INTERVAL_MS));
            }
            Err(_) => {
                self.pending = None;
                self.error = "Registry operation interrupted.".to_owned();
            }
        }
    }

    /// Applies a completed registry command to the window.
    fn finish_pending(&mut self, result: Result<String, String>) {
        self.pending = None;
        match result {
            Ok(_) => {
                self.editing = false;
                self.reload();
            }
            Err(error) => self.error = error,
        }
    }

    /// Draws the menu strip.
    fn draw_menu_bar(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx, rect: Rect) {
        place(ui, rect, |ui| {
            ui.horizontal(|ui| {
                self.draw_file_menu(ui, ctx);
                self.draw_edit_menu(ui);
                self.draw_view_menu(ui);
                ui.add_enabled(false, egui::Button::new("Favorites"));
                self.draw_help_menu(ui, ctx);
            });
        });
    }

    /// Draws the File menu.
    fn draw_file_menu(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        ui.menu_button("File", |ui| {
            if ui.button("Open native Wine Registry Editor...").clicked() {
                self.open_native_editor();
                ui.close();
            }
            if ui.button("Exit").clicked() {
                ctx.request_close();
                ui.close();
            }
        });
    }

    /// Launches Wine's own Regedit, reporting a spawn failure.
    fn open_native_editor(&mut self) {
        if let Err(error) = crate::platform::wine::run_command("regedit.exe") {
            self.error = error.to_string();
        }
    }

    /// Draws the Edit menu.
    fn draw_edit_menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("Edit", |ui| {
            let modify = ui.add_enabled(
                self.selected_value.is_some(),
                egui::Button::new("Modify..."),
            );
            if modify.clicked() {
                self.begin_edit();
                ui.close();
            }
            if ui.button("New String Value").clicked() {
                self.new_value("REG_SZ", "");
                ui.close();
            }
            if ui.button("New DWORD Value").clicked() {
                self.new_value("REG_DWORD", "0");
                ui.close();
            }
        });
    }

    /// Opens the edit dialog on a fresh value of the given type.
    fn new_value(&mut self, reg_type: &str, data: &str) {
        self.edit_name = "New Value #1".to_owned();
        self.edit_type = reg_type.to_owned();
        self.edit_data = data.to_owned();
        self.editing = true;
    }

    /// Draws the View menu.
    fn draw_view_menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("View", |ui| {
            if ui.button("Refresh").clicked() {
                self.reload();
                ui.close();
            }
        });
    }

    /// Draws the Help menu.
    fn draw_help_menu(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        ui.menu_button("Help", |ui| {
            if ui.button("About Windows").clicked() {
                ctx.launch.push("About Windows".to_owned());
                ui.close();
            }
        });
    }

    /// Draws the address bar and navigates when the user commits it.
    fn draw_address(&mut self, ui: &mut egui::Ui, rect: Rect, area: Rect) {
        let mut go = false;
        place(ui, rect, |ui| {
            ui.horizontal(|ui| {
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.address)
                        .desired_width((area.width() - 70.0).max(40.0)),
                );
                let entered =
                    response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                go = entered || ui.button("Go").clicked();
            });
        });
        if go {
            let address = self.address.clone();
            self.navigate(&address);
        }
    }

    /// Draws the hive list and key tree, reporting what the user clicked.
    fn draw_key_tree(&self, ui: &mut egui::Ui, rect: Rect) -> TreeChoice {
        let mut choice = TreeChoice::default();
        place(ui, rect, |ui| {
            egui::ScrollArea::both()
                .id_salt("registry-tree")
                .auto_shrink([false; 2])
                .show(ui, |ui| draw_hives(ui, self, &mut choice));
        });
        choice
    }

    /// Applies the hive or key the user clicked in the tree.
    fn apply_tree_choice(&mut self, choice: TreeChoice) {
        if let Some(index) = choice.hive {
            self.selected_hive = index;
            self.subkey.clear();
            self.reload();
        }
        if let Some(key) = choice.navigate {
            self.subkey = key;
            self.reload();
        }
    }

    /// Draws the value grid and reports whether a value was double-clicked.
    fn draw_values(&mut self, ui: &mut egui::Ui, rect: Rect) -> bool {
        let mut edit = false;
        place(ui, rect, |ui| {
            egui::ScrollArea::both()
                .id_salt("registry-values")
                .auto_shrink([false; 2])
                .show(ui, |ui| draw_value_grid(ui, self, &mut edit));
        });
        edit
    }

    /// Draws the full key path in the status strip.
    fn draw_status(&self, ui: &mut egui::Ui, area: Rect, layout: &RegLayout) {
        let rect = Rect::from_min_max(
            egui::pos2(area.left() + 4.0, layout.body.bottom()),
            area.max,
        );
        place(ui, rect, |ui| {
            ui.label(self.full_key());
        });
    }

    /// Draws the edit dialog while it is open.
    fn draw_edit_dialog(&mut self, ui: &mut egui::Ui) {
        if !self.editing {
            return;
        }
        let mut save = false;
        let mut cancel = false;
        self.show_edit_window(ui, &mut save, &mut cancel);
        if save {
            self.save_value();
        }
        if cancel {
            self.editing = false;
        }
    }

    /// Paints the edit window and reports the buttons the user pressed.
    fn show_edit_window(&mut self, ui: &mut egui::Ui, save: &mut bool, cancel: &mut bool) {
        egui::Window::new(self.edit_window_title())
            .id(egui::Id::new("registry-edit-value"))
            .collapsible(false)
            .resizable(false)
            .show(ui.ctx(), |ui| draw_edit_fields(ui, self, save, cancel));
    }

    /// The edit window's caption, which names the type being edited.
    fn edit_window_title(&self) -> &'static str {
        if self.edit_type == "REG_DWORD" {
            "Edit DWORD Value"
        } else {
            "Edit String"
        }
    }

    /// Draws the error window until the user dismisses it.
    fn draw_error_dialog(&mut self, ui: &mut egui::Ui) {
        if self.error.is_empty() {
            return;
        }
        let mut dismissed = false;
        egui::Window::new("Registry Editor")
            .id(egui::Id::new("registry-error"))
            .collapsible(false)
            .show(ui.ctx(), |ui| {
                ui.label(&self.error);
                dismissed = ui.button("OK").clicked();
            });
        if dismissed {
            self.error.clear();
        }
    }
}

/// Everything one tree level needs: the flat key list, the selected path, and
/// where a click is reported.
///
/// Bundled so the recursive painters stay inside the six-parameter rule without
/// threading the same three values through every call.
struct TreeView<'a> {
    /// Every key name in the hive, as a flat sorted list.
    keys: &'a [String],
    /// Path of the key currently loaded, compared case-insensitively.
    selected: &'a str,
    /// Receives the key the user clicked, if any.
    navigate: &'a mut Option<String>,
}

/// Draws one level of the key tree below `parent`.
///
/// # Arguments
///
/// * `depth` - how many levels down this call already is; capped by
///   [`MAX_TREE_DEPTH`] so a malformed hive cannot overflow the stack.
fn key_tree(ui: &mut egui::Ui, parent: &str, view: &mut TreeView, depth: usize) {
    if depth > MAX_TREE_DEPTH {
        return;
    }
    for child in child_names(view.keys, parent) {
        draw_tree_node(ui, parent, &child, view, depth);
    }
}

/// Draws one collapsing key node and recurses into its children.
///
/// The node opens itself when the loaded key sits underneath it, so a click
/// deep in the tree does not collapse the path the user is reading.
fn draw_tree_node(ui: &mut egui::Ui, parent: &str, child: &str, view: &mut TreeView, depth: usize) {
    let path = join_key(parent, child);
    let open = view.selected.starts_with(&format!("{path}\\"));
    let response = egui::CollapsingHeader::new(child)
        .id_salt(&path)
        .default_open(open)
        .show(ui, |ui| {
            let selected = view.selected;
            draw_select_key_row(ui, &path, selected, view.navigate);
            key_tree(ui, &path, view, depth + 1);
        });
    if response.header_response.clicked() {
        *view.navigate = Some(path);
    }
}

/// Draws the "(Select key)" row that makes a key the current selection.
fn draw_select_key_row(
    ui: &mut egui::Ui,
    path: &str,
    selected: &str,
    navigate: &mut Option<String>,
) {
    let is_selected = selected.eq_ignore_ascii_case(path);
    if ui.selectable_label(is_selected, "(Select key)").clicked() {
        *navigate = Some(path.to_owned());
    }
}

/// Draws the "My Computer" root and one row per hive.
fn draw_hives(ui: &mut egui::Ui, app: &RegEdit, choice: &mut TreeChoice) {
    ui.label("My Computer");
    for (index, label) in HIVES.iter().enumerate() {
        draw_hive_row(ui, app, choice, index, label);
    }
}

/// Draws one hive row and, when it is open, the keys inside it.
fn draw_hive_row(
    ui: &mut egui::Ui,
    app: &RegEdit,
    choice: &mut TreeChoice,
    index: usize,
    label: &str,
) {
    let selected = app.selected_hive == index;
    if ui.selectable_label(selected, label).clicked() {
        choice.hive = Some(index);
    }
    if !selected {
        return;
    }
    ui.indent(label, |ui| {
        let mut view = TreeView {
            keys: &app.keys,
            selected: &app.subkey,
            navigate: &mut choice.navigate,
        };
        key_tree(ui, "", &mut view, 0);
    });
}

/// Draws the value grid.
fn draw_value_grid(ui: &mut egui::Ui, app: &mut RegEdit, edit: &mut bool) {
    egui::Grid::new("registry-value-grid")
        .min_col_width(120.0)
        .striped(true)
        .show(ui, |ui| {
            draw_value_header(ui);
            for index in 0..app.values.len() {
                draw_value_row(ui, app, index, edit);
            }
        });
}

/// Draws the grid's column captions.
fn draw_value_header(ui: &mut egui::Ui) {
    ui.strong("Name");
    ui.strong("Type");
    ui.strong("Data");
    ui.end_row();
}

/// Draws one value row and reports a double-click through `edit`.
///
/// The row is copied out of the list first so the selection can be updated
/// while the row is drawn; `values` is small and only rebuilt on reload.
fn draw_value_row(ui: &mut egui::Ui, app: &mut RegEdit, index: usize, edit: &mut bool) {
    let Some(value) = app.values.get(index).cloned() else {
        return;
    };
    let response = ui.selectable_label(app.selected_value == Some(index), &value.name);
    if response.clicked() {
        app.selected_value = Some(index);
    }
    if response.double_clicked() {
        app.selected_value = Some(index);
        *edit = true;
    }
    ui.label(&value.reg_type);
    ui.label(&value.data);
    ui.end_row();
}

/// Draws the edit dialog's fields and reports its two buttons.
fn draw_edit_fields(ui: &mut egui::Ui, app: &mut RegEdit, save: &mut bool, cancel: &mut bool) {
    ui.label("Changes affect your real Wine prefix.");
    ui.label("Value name:");
    ui.text_edit_singleline(&mut app.edit_name);
    ui.label("Value data:");
    ui.text_edit_singleline(&mut app.edit_data);
    if app.edit_type == "REG_DWORD" {
        ui.label("Enter decimal, or hexadecimal with a 0x prefix.");
    }
    ui.horizontal(|ui| {
        *save = ui
            .add_enabled(ok_enabled(app), egui::Button::new("OK"))
            .clicked();
        *cancel = ui.button("Cancel").clicked();
    });
}

/// Whether the edit dialog can be committed right now.
///
/// A command already in flight blocks a second one, and only the two types the
/// dialog can validate are accepted.
fn ok_enabled(app: &RegEdit) -> bool {
    app.pending.is_none() && matches!(app.edit_type.as_str(), "REG_SZ" | "REG_DWORD")
}

impl XpApp for RegEdit {
    /// Draws the editor: menu, address bar, key tree, value list and status.
    ///
    /// The tree is drawn and applied before the value list so a click that
    /// navigates shows the new key's values in the same frame.
    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        self.poll_pending(ui);

        let area = ctx.content_rect;
        ui.painter().rect_filled(area, 0.0, theme::rgb(0xece9d8));
        let layout = RegLayout::of(area);

        self.draw_menu_bar(ui, ctx, layout.menu);
        self.draw_address(ui, layout.address, area);

        ui.painter().rect_filled(layout.left, 0.0, Color32::WHITE);
        ui.painter().rect_filled(layout.right, 0.0, Color32::WHITE);

        let choice = self.draw_key_tree(ui, layout.left);
        self.apply_tree_choice(choice);

        if self.draw_values(ui, layout.right) {
            self.begin_edit();
        }

        self.draw_status(ui, area, &layout);
        self.draw_edit_dialog(ui);
        self.draw_error_dialog(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Covers the hive header and value syntaxes Wine actually writes.
    #[test]
    fn wine_headers_and_values() {
        assert_eq!(
            header(r"[Software\\Microsoft\\Windows] 1700000000"),
            Some(r"Software\Microsoft\Windows".to_owned())
        );
        assert_eq!(
            parse_value(r#""Path"="C:\\Program Files""#).unwrap().data,
            r"C:\Program Files"
        );
        assert_eq!(parse_value(r#""Count"=dword:0000002a"#).unwrap().data, "42");
        assert_eq!(parse_value(r#"@="Default""#).unwrap().name, "(Default)");
    }
}
