//! System Information (`msinfo32.exe`) — XP-style tree and Item/Value panes.
//! Hardware comes from the host; XP OS strings describe the recreated shell.
//! Unsupported resource/driver queries are explicitly marked unavailable.
//!
//! The window owns three things: the category tree, the selected category's
//! rows, and the menu bar that can refresh or copy those rows. Detection runs
//! off-thread (see [`crate::platform::sysinfo::detect_async`]) so the probe
//! never blocks a frame.

use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::apps::{place, AppCtx, XpApp};
use crate::platform::sysinfo::SystemInfo;
use crate::ui::theme;

/// Height of the menu bar strip, matching XP's menu font metrics.
const MENU_H: f32 = 20.0;

/// Width of the category tree pane before the window gets narrow.
const TREE_W: f32 = 226.0;

/// Height of the Item/Value header row.
const HEADER_H: f32 = 20.0;

/// Height of one tree row and one detail row; XP uses the same metric for both.
const ROW_H: f32 = 18.0;

/// Which pane content a tree entry selects.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// The "System Summary" page.
    Summary,
    /// A collapsible folder; selects nothing itself.
    Header,
    /// A placeholder for an unimplemented resource/driver query.
    Irq,
    /// The DMA channel page; also a placeholder.
    Dma,
    /// The I/O and Memory resource pages; a placeholder.
    Memory,
    /// Installed display adapters.
    Display,
    /// Host name and network adapter status.
    Network,
    /// Host drives.
    Storage,
    /// Environment variables of the running shell.
    Env,
    /// System driver page; a placeholder.
    Drivers,
    /// Host processes, read from `/proc`.
    Tasks,
}

/// The category tree: label, indent depth, and the pane each entry selects.
///
/// Entries at depth zero are folders; an entry's children are the following
/// depth-one rows, which is why [`visible_nodes`] tracks the folder it saw last.
const TREE: &[(&str, u8, Kind)] = &[
    ("System Summary", 0, Kind::Summary),
    ("Hardware Resources", 0, Kind::Header),
    ("Conflicts/Sharing", 1, Kind::Irq),
    ("DMA", 1, Kind::Dma),
    ("I/O", 1, Kind::Memory),
    ("IRQs", 1, Kind::Irq),
    ("Memory", 1, Kind::Memory),
    ("Components", 0, Kind::Header),
    ("Display", 1, Kind::Display),
    ("Network", 1, Kind::Network),
    ("Storage", 1, Kind::Storage),
    ("Software Environment", 0, Kind::Header),
    ("Environment Variables", 1, Kind::Env),
    ("System Drivers", 1, Kind::Drivers),
    ("Running Tasks", 1, Kind::Tasks),
];

/// The msinfo32 window: detected hardware, tree selection, and folder state.
pub struct SystemInfoApp {
    /// The most recent successful host probe.
    info: SystemInfo,
    /// Receiver for the probe that is still running, if any.
    pending_info: std::sync::mpsc::Receiver<SystemInfo>,
    /// Index into [`TREE`] of the selected category.
    selected: usize,
    /// Expansion state, one flag per depth-zero folder, in tree order.
    expanded: [bool; 3],
    /// Whether a probe is outstanding and the window should keep repainting.
    refreshing: bool,
}

impl Default for SystemInfoApp {
    /// Opens on System Summary with every folder expanded, as XP does.
    fn default() -> Self {
        Self {
            info: SystemInfo::default(),
            pending_info: crate::platform::sysinfo::detect_async(),
            selected: 0,
            expanded: [true; 3],
            refreshing: true,
        }
    }
}

/// What the menu bar asked the app to do this frame.
///
/// Batched into one value because the menu bodies are closures that cannot each
/// borrow the app mutably; they record intent here and [`SystemInfoApp::apply_menu`]
/// performs it once the bar has closed.
#[derive(Default)]
struct MenuAction {
    /// File > Exit was chosen.
    exit: bool,
    /// Edit > Copy selected category was chosen.
    copy_rows: bool,
    /// View > Refresh was chosen.
    refresh: bool,
    /// Applets to open from the Tools menu.
    launch: Vec<String>,
}

impl SystemInfoApp {
    /// Polls the background probe and keeps repainting while it runs.
    fn poll_detection(&mut self, egui_ctx: &egui::Context) {
        if let Ok(info) = self.pending_info.try_recv() {
            self.info = info;
            self.refreshing = false;
        }
        if self.refreshing {
            egui_ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    /// Draws the menu bar and performs whatever it asked for.
    fn menu_bar(&mut self, ui: &mut Ui, ctx: &mut AppCtx) {
        let area = ctx.content_rect;
        let menu = Rect::from_min_size(area.min, Vec2::new(area.width(), MENU_H));
        let mut action = MenuAction::default();
        place(ui, menu, |ui| {
            ui.horizontal(|ui| {
                menu_file(ui, &mut action);
                menu_edit(ui, &mut action);
                menu_view(ui, &mut action);
                ui.add_enabled(false, egui::Button::new("Favorites"));
                menu_tools(ui, &mut action);
                menu_help(ui, &mut action);
            });
        });
        self.apply_menu(ui, action, ctx);
    }

    /// Carries out one frame's worth of menu intent.
    ///
    /// Copy and Refresh are ordered after Exit and Launch because the former two
    /// need `self`, while the latter only touch the shell.
    fn apply_menu(&mut self, ui: &Ui, action: MenuAction, ctx: &mut AppCtx) {
        if action.exit {
            ctx.request_close();
        }
        for name in action.launch {
            ctx.launch.push(name);
        }
        if action.refresh {
            self.pending_info = crate::platform::sysinfo::detect_async();
            self.refreshing = true;
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        }
        if action.copy_rows {
            let text = self
                .rows()
                .into_iter()
                .map(|(key, value)| format!("{key}\t{value}"))
                .collect::<Vec<_>>()
                .join("\n");
            ui.ctx().copy_text(text);
        }
    }

    /// Draws the category tree, toggling folders and selection as clicked.
    fn tree(&mut self, ui: &mut Ui, rect: Rect) {
        paint_tree_frame(ui, rect);
        let nodes = visible_nodes(&self.expanded);
        place(ui, rect.shrink(2.0), |ui| self.draw_tree_list(ui, &nodes));
    }

    /// Draws the scrolling list of visible tree rows.
    fn draw_tree_list(&mut self, ui: &mut Ui, nodes: &[(usize, Option<usize>)]) {
        egui::ScrollArea::both()
            .id_salt("msinfo-tree")
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                for (index, folder) in nodes {
                    self.draw_tree_row(ui, *index, *folder);
                }
            });
    }

    /// Draws one tree row: expander or selection highlight, then its label.
    fn draw_tree_row(&mut self, ui: &mut Ui, index: usize, folder: Option<usize>) {
        let (label, depth, kind) = TREE[index];
        let (row, response) = ui.allocate_exact_size(Vec2::new(220.0, ROW_H), Sense::click());
        if kind == Kind::Header {
            self.draw_expander(ui, row, folder.unwrap(), response.clicked());
        } else if response.clicked() {
            self.selected = index;
        }
        let selected = self.selected == index;
        if kind != Kind::Header && selected {
            ui.painter().rect_filled(row, 0.0, theme::rgb(0x316ac5));
        }
        paint_tree_label(ui, row, label, depth, selected);
    }

    /// Draws a folder's square expander, toggling it when the row was clicked.
    fn draw_expander(&mut self, ui: &mut Ui, row: Rect, folder: usize, clicked: bool) {
        if clicked {
            self.expanded[folder] = !self.expanded[folder];
        }
        let expander = Rect::from_center_size(
            Pos2::new(row.left() + 8.0, row.center().y),
            Vec2::splat(9.0),
        );
        ui.painter().rect_stroke(
            expander,
            0.0,
            Stroke::new(1.0, Color32::GRAY),
            StrokeKind::Inside,
        );
        ui.painter().text(
            expander.center(),
            Align2::CENTER_CENTER,
            if self.expanded[folder] { "−" } else { "+" },
            FontId::proportional(10.0),
            Color32::BLACK,
        );
    }

    /// Draws the Item/Value pane for the selected category.
    fn details_pane(&self, ui: &mut Ui, rect: Rect) {
        let rows = self.rows();
        ui.painter().rect_filled(rect, 0.0, Color32::WHITE);
        place(ui, rect.shrink(1.0), |ui| self.draw_details_list(ui, &rows));
    }

    /// Draws the scrolling Item/Value table: header row, then one row per pair.
    fn draw_details_list(&self, ui: &mut Ui, rows: &[(String, String)]) {
        egui::ScrollArea::both()
            .id_salt(("msinfo-details", self.selected))
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                let font = FontId::proportional(11.0);
                let item_width = 190.0;
                let width = details_width(ui, rows, &font, item_width);
                paint_details_header(ui, width, item_width, &font);
                for (item, value) in rows {
                    paint_details_row(ui, width, item_width, &font, item, value);
                }
            });
    }

    /// The Item/Value rows for the selected category.
    fn rows(&self) -> Vec<(String, String)> {
        match TREE[self.selected].2 {
            Kind::Summary => self.summary_rows(),
            Kind::Header => Vec::new(),
            Kind::Irq | Kind::Dma | Kind::Memory | Kind::Drivers => vec![pair(
                "Status",
                "Host resource/driver enumeration is not implemented.",
            )],
            Kind::Display => display_rows(&self.info),
            Kind::Network => vec![
                pair("Host Name", self.hostname()),
                pair("Status", "Network adapter enumeration is not implemented."),
            ],
            Kind::Storage => storage_rows(&self.info),
            Kind::Env => environment_rows(),
            Kind::Tasks => running_tasks(),
        }
    }

    /// The System Summary rows: XP identity first, then live host figures.
    fn summary_rows(&self) -> Vec<(String, String)> {
        let unknown = || "Not available".to_owned();
        let mut rows = vec![
            pair("OS Name", "Microsoft Windows XP Professional"),
            pair("Version", "5.1.2600 Service Pack 3 Build 2600"),
            pair("OS Manufacturer", "Microsoft Corporation"),
            pair("System Name", self.hostname()),
            pair(
                "System Manufacturer",
                self.info.sys_vendor.clone().unwrap_or_else(unknown),
            ),
            pair(
                "System Model",
                self.info.product_name.clone().unwrap_or_else(unknown),
            ),
            pair(
                "System Type",
                self.info.architecture.clone().unwrap_or_else(unknown),
            ),
            pair(
                "System Up Time",
                self.info.uptime.clone().unwrap_or_else(unknown),
            ),
            pair("Processor", self.info.cpu_descriptor()),
            pair(
                "BIOS Version/Date",
                self.info.bios.clone().unwrap_or_else(unknown),
            ),
            pair("Windows Directory", "C:\\WINDOWS"),
            pair("System Directory", "C:\\WINDOWS\\system32"),
        ];
        for (label, value) in [
            ("Total Physical Memory", self.info.ram_total_gb()),
            ("Available Physical Memory", self.info.ram_available_gb()),
            (
                "Page File Space (host swap)",
                self.info.swap_total_kb.map(|k| k as f64 / 1048576.0),
            ),
            (
                "Available Page File Space",
                self.info.swap_free_kb.map(|k| k as f64 / 1048576.0),
            ),
        ] {
            rows.push(pair(
                label,
                value.map(|g| format!("{g:.2} GB")).unwrap_or_else(unknown),
            ));
        }
        if let Some(cores) = self.info.cpu_cores {
            rows.push(pair("Logical Processors", cores.to_string()));
        }
        if let Some(os) = &self.info.os_name {
            rows.push(pair("Host OS", os));
        }
        if let Some(kernel) = &self.info.kernel {
            rows.push(pair("Host Kernel", kernel));
        }
        rows.push(pair(
            "Detected via",
            self.info.source.as_deref().unwrap_or("Detecting hardware…"),
        ));
        rows.push(pair(
            "OS Identity",
            "XP shell recreation; hardware values describe the host.",
        ));
        rows
    }

    /// The detected host name, or the same "Not available" wording as the rows.
    fn hostname(&self) -> String {
        self.info
            .hostname
            .clone()
            .unwrap_or_else(|| "Not available".to_owned())
    }
}

impl XpApp for SystemInfoApp {
    /// Paints the window: menu bar, category tree, and the Item/Value pane.
    fn ui(&mut self, ui: &mut Ui, ctx: &mut AppCtx) {
        self.poll_detection(ui.ctx());
        let area = ctx.content_rect;
        ui.painter().rect_filled(area, 0.0, theme::rgb(0xf0f0ea));
        self.menu_bar(ui, ctx);
        let body = Rect::from_min_max(Pos2::new(area.left(), area.top() + MENU_H), area.max);
        let tree = Rect::from_min_size(
            body.min,
            Vec2::new(TREE_W.min(body.width() * 0.45), body.height()),
        );
        let details = Rect::from_min_max(Pos2::new(tree.right() + 4.0, body.top()), body.max);
        self.tree(ui, tree);
        self.details_pane(ui, details);
    }
}

/// Associate children with the preceding folder, not the next one.
fn visible_nodes(expanded: &[bool; 3]) -> Vec<(usize, Option<usize>)> {
    let mut result = Vec::new();
    let mut current = None;
    let mut next = 0;
    for (index, (_, depth, kind)) in TREE.iter().enumerate() {
        if *kind == Kind::Header {
            current = Some(next);
            next += 1;
        }
        if *depth == 0 || current.is_some_and(|folder| expanded[folder]) {
            result.push((index, current));
        }
    }
    result
}

/// Paints the tree pane's white field and its one-pixel border.
fn paint_tree_frame(ui: &Ui, rect: Rect) {
    ui.painter().rect_filled(rect, 0.0, Color32::WHITE);
    ui.painter().rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, theme::rgb(0x919b9c)),
        StrokeKind::Inside,
    );
}

/// Paints one tree row's caption, indented by its depth and inverted if selected.
fn paint_tree_label(ui: &Ui, row: Rect, label: &str, depth: u8, selected: bool) {
    ui.painter().text(
        Pos2::new(row.left() + 18.0 + depth as f32 * 16.0, row.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(11.0),
        if selected {
            Color32::WHITE
        } else {
            Color32::BLACK
        },
    );
}

/// The Item/Value pane width: the widest value, or the pane itself if wider.
fn details_width(ui: &Ui, rows: &[(String, String)], font: &FontId, item_width: f32) -> f32 {
    let value_width = rows
        .iter()
        .map(|(_, value)| {
            ui.painter()
                .layout_no_wrap(value.clone(), font.clone(), Color32::BLACK)
                .size()
                .x
        })
        .fold(180.0, f32::max);
    (item_width + value_width + 24.0).max(ui.available_width())
}

/// Paints the gradient "Item | Value" header row.
fn paint_details_header(ui: &mut Ui, width: f32, item_width: f32, font: &FontId) {
    let (head, _) = ui.allocate_exact_size(Vec2::new(width, HEADER_H), Sense::hover());
    theme::vgrad(
        ui.painter(),
        head,
        theme::rgb(0xf5f5f2),
        theme::rgb(0xe6e6e1),
    );
    ui.painter().text(
        head.left_center() + Vec2::new(6.0, 0.0),
        Align2::LEFT_CENTER,
        "Item",
        font.clone(),
        Color32::BLACK,
    );
    ui.painter().text(
        head.left_center() + Vec2::new(item_width + 10.0, 0.0),
        Align2::LEFT_CENTER,
        "Value",
        font.clone(),
        Color32::BLACK,
    );
}

/// Paints one Item/Value row, clipping the item cell to its column.
fn paint_details_row(
    ui: &mut Ui,
    width: f32,
    item_width: f32,
    font: &FontId,
    item: &str,
    value: &str,
) {
    let (row, _) = ui.allocate_exact_size(Vec2::new(width, ROW_H), Sense::hover());
    let item_clip = Rect::from_min_max(row.min, Pos2::new(row.left() + item_width, row.bottom()));
    ui.painter()
        .with_clip_rect(ui.clip_rect().intersect(item_clip))
        .text(
            row.left_center() + Vec2::new(6.0, 0.0),
            Align2::LEFT_CENTER,
            item,
            font.clone(),
            Color32::BLACK,
        );
    ui.painter().text(
        row.left_center() + Vec2::new(item_width + 10.0, 0.0),
        Align2::LEFT_CENTER,
        value,
        font.clone(),
        Color32::BLACK,
    );
}

/// The Display pane: one row per detected adapter, or an explicit absence.
fn display_rows(info: &SystemInfo) -> Vec<(String, String)> {
    if info.gpus.is_empty() {
        return vec![pair("Name", "Not available")];
    }
    info.gpus.iter().map(|gpu| pair("Name", gpu)).collect()
}

/// The Storage pane: one row per detected drive, or an explicit absence.
fn storage_rows(info: &SystemInfo) -> Vec<(String, String)> {
    if info.disks.is_empty() {
        return vec![pair("Status", "Not available")];
    }
    info.disks.iter().map(|disk| pair("Drive", disk)).collect()
}

/// The Environment Variables pane: every variable of this process, sorted.
fn environment_rows() -> Vec<(String, String)> {
    let mut vars: Vec<_> = std::env::vars_os()
        .map(|(key, value)| {
            (
                key.to_string_lossy().into_owned(),
                value.to_string_lossy().into_owned(),
            )
        })
        .collect();
    vars.sort();
    vars
}

/// The Running Tasks pane: host processes as name/PID rows, ordered by PID.
fn running_tasks() -> Vec<(String, String)> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    for entry in entries.flatten() {
        let Some((pid, name)) = process_identity(&entry) else {
            continue;
        };
        rows.push((pid, name));
    }
    rows.sort_by_key(|(pid, _)| *pid);
    rows.into_iter()
        .map(|(pid, name)| pair(name, format!("PID {pid}")))
        .collect()
}

/// Reads one `/proc` entry's PID and command name, if it is a process directory.
///
/// Returns `None` for the non-numeric entries `/proc` always contains (such as
/// `self` and `meminfo`), which are not tasks.
fn process_identity(entry: &std::fs::DirEntry) -> Option<(u32, String)> {
    let pid = entry.file_name().to_string_lossy().parse::<u32>().ok()?;
    let name = std::fs::read_to_string(entry.path().join("comm")).ok()?;
    Some((pid, name.trim().to_owned()))
}

/// Builds an Item/Value row from anything string-like.
fn pair(key: impl Into<String>, value: impl Into<String>) -> (String, String) {
    (key.into(), value.into())
}

/// File menu: only Exit is implemented.
fn menu_file(ui: &mut Ui, action: &mut MenuAction) {
    ui.menu_button("File", |ui| {
        if ui.button("Exit").clicked() {
            action.exit = true;
            ui.close();
        }
    });
}

/// Edit menu: copies the selected category's rows as tab-separated text.
fn menu_edit(ui: &mut Ui, action: &mut MenuAction) {
    ui.menu_button("Edit", |ui| {
        if ui.button("Copy selected category").clicked() {
            action.copy_rows = true;
            ui.close();
        }
    });
}

/// View menu: re-runs host detection.
fn menu_view(ui: &mut Ui, action: &mut MenuAction) {
    ui.menu_button("View", |ui| {
        if ui.button("Refresh").clicked() {
            action.refresh = true;
            ui.close();
        }
    });
}

/// Tools menu: opens the applets XP's msinfo32 points at.
fn menu_tools(ui: &mut Ui, action: &mut MenuAction) {
    ui.menu_button("Tools", |ui| {
        for name in ["System Properties", "Windows Update"] {
            if ui.button(name).clicked() {
                action.launch.push(name.to_owned());
                ui.close();
            }
        }
    });
}

/// Help menu: opens the About box.
fn menu_help(ui: &mut Ui, action: &mut MenuAction) {
    ui.menu_button("Help", |ui| {
        if ui.button("About Windows").clicked() {
            action.launch.push("About Windows".to_owned());
            ui.close();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every folder hides exactly its own depth-one children while collapsed.
    #[test]
    fn folders_hide_only_their_own_children() {
        for (folder, children) in [(0, 2..7), (1, 8..11), (2, 12..15)] {
            let mut expanded = [true; 3];
            expanded[folder] = false;
            let visible = visible_nodes(&expanded);
            for index in 0..TREE.len() {
                assert_eq!(
                    visible.iter().any(|(i, _)| *i == index),
                    !children.contains(&index)
                );
            }
        }
    }

    /// The summary reports a detected CPU and marks a missing BIOS explicitly.
    #[test]
    fn summary_uses_detected_cpu_and_reports_missing_bios() {
        let (_, receiver) = std::sync::mpsc::channel();
        let app = SystemInfoApp {
            info: SystemInfo {
                cpu_name: Some("Real CPU".to_owned()),
                ..Default::default()
            },
            pending_info: receiver,
            selected: 0,
            expanded: [true; 3],
            refreshing: true,
        };
        let rows = app.summary_rows();
        assert_eq!(
            rows.iter().find(|(k, _)| k == "Processor").unwrap().1,
            "Real CPU"
        );
        assert_eq!(
            rows.iter()
                .find(|(k, _)| k == "BIOS Version/Date")
                .unwrap()
                .1,
            "Not available"
        );
    }
}
