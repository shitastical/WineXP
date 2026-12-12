//! Add or Remove Programs — the Control Panel `appwiz.cpl` applet.
//!
//! Ported from Reborn XP's `js/apps/appwiz.js` (`xp.quenq.com`), which builds the
//! classic Windows XP two-pane applet: a left task pane
//! ("Change or Remove Programs", "Add New Programs", "Add/Remove Windows
//! Components", "Set Program Access and Defaults") and a right-hand
//! "Currently installed programs" list with a "Sort by: Name" control.
//!
//! Where the original keeps its fake installs in `localStorage`
//! (`installedApp_*` keys) and renders a `defaultapp.png` icon per entry, this
//! port lists the **real Windows applications installed in the host Wine
//! prefix** (see [`crate::platform::wine::installed_apps`]) — the folders under
//! `Program Files` / `Program Files (x86)` — and can start them as real Wine
//! processes via [`crate::platform::wine::launch`].
//!
//! Strings, colours and metrics are transcribed from the source. The source's
//! `res/icons/*.png` art (ChangeorRemovePrograms.png, AddNewPrograms.png,
//! AddorRemoveWindowsComponents.png, defaults.png, defaultapp.png) is not part
//! of this project's asset bundle, so the closest bundled `windowsIcons`
//! graphics stand in for it.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use egui::{Align2, Color32, FontId, Id, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2};

use crate::apps::{AppCtx, XpApp};
use crate::platform::wine;
use crate::ui::assets::Assets;
use crate::ui::fonts;
use crate::ui::theme;

/// Left task-pane width (the blue gradient column).
const PANE_W: f32 = 176.0;
/// Height of one row in the "Currently installed programs" list.
const ROW_H: f32 = 26.0;
/// The generic per-application icon, standing in for the source's
/// `res/icons/defaultapp.png`.
const DEFAULT_APP_ICON: &str = "windowsIcons/windows.png";

/// The four task-pane entries, in source order, with the icons standing in for
/// `res/icons/{ChangeorRemovePrograms,AddNewPrograms,AddorRemoveWindowsComponents,defaults}.png`.
const TASKS: [(View, &str, &str); 4] = [
    (
        View::ChangeRemove,
        "windowsIcons/297(32x32).png",
        "Change or Remove Programs",
    ),
    (
        View::AddNew,
        "windowsIcons/300(32x32).png",
        "Add New Programs",
    ),
    (
        View::Components,
        "windowsIcons/676(32x32).png",
        "Add/Remove Windows Components",
    ),
    (
        View::SetAccess,
        "windowsIcons/308(32x32).png",
        "Set Program Access and Defaults",
    ),
];

/// Which pane is showing, mirroring `arp-view-*` in the source markup.
#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    /// `#arp-view-change-remove` — the real Wine program list.
    ChangeRemove,
    /// `#arp-view-add-new`.
    AddNew,
    /// `#arp-view-windows-components`.
    Components,
    /// `#arp-view-set-access`.
    SetAccess,
}

/// One installed program: the real folder name plus the size and usage columns.
struct AppEntry {
    /// Display name, taken from the application folder.
    name: String,
    /// The executable a double click or Launch starts.
    exe: PathBuf,
    /// Bytes on disk in the application folder (Wine exposes no Add/Remove entry).
    size: u64,
    /// "Frequently" / "Occasionally" / "Rarely", bucketed from the folder's
    /// last-modified time — Wine has no real launch-frequency statistics.
    used: &'static str,
}

/// The applet's window state: which pane is open, the scanned program list, and
/// the row a confirmation dialog is waiting on.
///
/// # Invariants
///
/// * `apps` is filled once by [`AppWiz::load`]; `loaded` stops the Wine prefix
///   being rescanned on every frame.
/// * `confirm` always indexes into `apps`, and is cleared when the list is
///   reloaded beneath it or the entry disappears.
pub struct AppWiz {
    /// Which task-pane entry is selected.
    view: View,
    /// Programs found under the host Wine prefix.
    apps: Vec<AppEntry>,
    /// Whether [`AppWiz::load`] has run for this window.
    loaded: bool,
    /// The highlighted row, if any.
    selected: Option<usize>,
    /// Index of the entry awaiting an uninstall confirmation, if any.
    confirm: Option<usize>,
    /// Last user-facing outcome, shown in the footer when non-empty.
    status: String,
}

impl Default for AppWiz {
    /// Starts on the program list with nothing scanned yet.
    fn default() -> Self {
        Self {
            view: View::ChangeRemove,
            apps: Vec::new(),
            loaded: false,
            selected: None,
            confirm: None,
            status: String::new(),
        }
    }
}

impl XpApp for AppWiz {
    /// Draws the whole applet: task pane, tool row, selected pane, then footer.
    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        let area = ctx.content_rect;
        // `background-color: #ECE9D8` (the applet body in the source markup).
        ui.painter().rect_filled(area, 0.0, theme::rgb(0xece9d8));

        // The real Wine prefix is read once, when the applet first draws.
        if !self.loaded {
            self.load();
        }

        self.task_pane(ui, ctx, area);

        let main = main_rect(area);
        ui.painter().rect_filled(main, 0.0, Color32::WHITE);

        let tools = Rect::from_min_size(main.min, Vec2::new(main.width(), 32.0));
        self.draw_tools(ui, ctx, tools);

        let content = Rect::from_min_max(egui::pos2(main.left(), tools.bottom()), main.max);
        self.draw_view(ui, ctx, content);

        // A pending uninstall confirmation overlays the whole applet.
        self.confirm_dialog(ui, area);
        self.draw_footer(ui, main, area);
    }

    /// `wm.setSize(r, 550, 400)` in the source's `start()`.
    fn natural_size(&self) -> Option<Vec2> {
        Some(Vec2::new(550.0, 400.0))
    }
}

impl AppWiz {
    /// Reads the real Wine prefix (`Program Files` / `Program Files (x86)`) and
    /// measures each application folder for the Size / Used columns.
    ///
    /// # Side effects
    ///
    /// Walks the prefix once per call. `loaded` records that the scan happened
    /// so the frame loop does not repeat it.
    fn load(&mut self) {
        self.loaded = true;
        self.apps = wine::installed_apps()
            .into_iter()
            .map(|app| {
                let dir = app.exe.parent().map(Path::to_path_buf);
                let size = dir.as_deref().map(dir_size).unwrap_or(0);
                let used = dir.as_deref().map(used_label).unwrap_or("Rarely");
                AppEntry {
                    name: app.name,
                    exe: app.exe,
                    size,
                    used,
                }
            })
            .collect();
    }

    /// Draws the tool row above the list: Wine's uninstaller, install, refresh.
    fn draw_tools(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx, tools: Rect) {
        crate::apps::place(ui, tools, |ui| {
            ui.horizontal(|ui| {
                if ui.button("Wine Add/Remove Programs...").clicked() {
                    self.status = match wine::run_command("uninstaller.exe") {
                        Ok(()) => "Opened Wine's registered software manager.".to_owned(),
                        Err(error) => format!("Could not open Wine software manager: {error}"),
                    };
                }
                if ui.button("Install from file...").clicked() {
                    ctx.launch.push("Run".to_owned());
                }
                if ui.button("Refresh").clicked() {
                    self.load();
                }
            });
        });
    }

    /// Dispatches to whichever of the four panes is selected.
    fn draw_view(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx, area: Rect) {
        match self.view {
            View::ChangeRemove => self.change_remove(ui, ctx, area),
            View::AddNew => self.add_new(ui, area),
            View::Components => self.components(ui, area),
            View::SetAccess => self.set_access(ui, area),
        }
    }

    /// The left task pane: the classic blue gradient with the four tasks
    /// (`arp-sidebar` in the source, restyled to the XP "task pane" look).
    fn task_pane(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx, area: Rect) {
        let pane = Rect::from_min_size(area.min, Vec2::new(PANE_W, area.height()));
        theme::vgrad(
            ui.painter(),
            pane,
            theme::rgb(0x748aff),
            theme::rgb(0x4057d3),
        );

        ui.painter().text(
            Pos2::new(pane.left() + 14.0, pane.top() + 18.0),
            Align2::LEFT_CENTER,
            "Add or Remove Programs",
            fonts::bold(12.0),
            Color32::WHITE,
        );

        let mut y = pane.top() + 40.0;
        for task in TASKS {
            let height = self.draw_task_item(ui, ctx, pane, y, task);
            y += height + 4.0;
        }
    }

    /// Draws one task-pane entry and returns the height it consumed.
    ///
    /// The source stacks icon over a centred, wrapped caption
    /// (`.arp-sidebar-item { display:flex; flex-direction:column; }`), so the
    /// row height follows the wrapped line count.
    fn draw_task_item(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &mut AppCtx,
        pane: Rect,
        y: f32,
        task: (View, &str, &str),
    ) -> f32 {
        let (view, icon, label) = task;
        let label_font = FontId::proportional(11.0);
        let lines = wrap(ui.painter(), label, &label_font, PANE_W - 34.0);
        let height = 40.0 + lines.len() as f32 * 13.0;
        let item = Rect::from_min_size(
            Pos2::new(pane.left() + 8.0, y),
            Vec2::new(PANE_W - 16.0, height),
        );
        let response = ui.interact(item, Id::new(("appwiz-task", label)), Sense::click());
        if response.clicked() {
            self.view = view;
        }
        let active = self.view == view;
        paint_task_background(ui, item, active, response.hovered());
        paint_task_icon(ui, ctx, icon, item);
        paint_task_caption(ui, item, &lines, active);
        height
    }

    /// `#arp-view-change-remove` — the real installed-programs list.
    fn change_remove(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx, area: Rect) {
        let pad = 10.0;
        let header_y = area.top() + pad + 8.0;
        paint_change_remove_header(ui, area, pad, header_y);
        let list = list_rect(area, header_y + 12.0, pad);
        paint_list_frame(ui, list);
        self.draw_app_list(ui, ctx, list);
    }

    /// Draws the program rows and applies the clicks made inside them.
    fn draw_app_list(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx, list: Rect) {
        if self.apps.is_empty() {
            paint_empty_list(ui, list);
            return;
        }
        let mut action = RowAction {
            selected: self.selected,
            ..RowAction::default()
        };
        draw_app_rows(ui, ctx.assets, &self.apps, list, &mut action);
        self.selected = action.selected;
        if let Some(index) = action.remove {
            self.confirm = Some(index);
        }
        if let Some(exe) = action.launch {
            self.status = match wine::launch(&exe) {
                Ok(()) => format!("Launched {}", exe.display()),
                Err(error) => format!("Could not launch: {error}"),
            };
        }
    }

    /// `#arp-view-add-new`.
    fn add_new(&mut self, ui: &mut egui::Ui, area: Rect) {
        let pad = 20.0;
        let x = area.left() + pad;
        let mut y = area.top() + pad + 9.0;
        ui.painter().text(
            Pos2::new(x, y),
            Align2::LEFT_CENTER,
            "Add New Programs",
            fonts::bold(13.0),
            theme::rgb(0x003399),
        );
        y += 30.0;
        for line in [
            "To add a new program from the Reborn XP App Store, click the button below.",
            "This will open the App Store where you can browse and install new applications.",
        ] {
            ui.painter().text(
                Pos2::new(x, y),
                Align2::LEFT_CENTER,
                line,
                FontId::proportional(11.0),
                Color32::BLACK,
            );
            y += 18.0;
        }

        y += 6.0;
        let button = Rect::from_min_size(Pos2::new(x, y), Vec2::new(112.0, 24.0));
        if xp_button(ui, button, "Open App Store", true).clicked() {
            self.status = "The App Store is not available in this build.".to_owned();
        }

        y += 34.0;
        ui.painter().line_segment(
            [Pos2::new(x, y), Pos2::new(area.right() - pad, y)],
            Stroke::new(1.0, theme::rgb(0xcccccc)),
        );
        y += 20.0;
        ui.painter().text(
            Pos2::new(x, y),
            Align2::LEFT_CENTER,
            "Note: Clicking \"Open App Store\" will close this \"Add or Remove Programs\" window.",
            FontId::proportional(10.0),
            theme::rgba(0x000000, 150),
        );
    }

    /// `#arp-view-windows-components`.
    fn components(&mut self, ui: &mut egui::Ui, area: Rect) {
        let pad = 20.0;
        let x = area.left() + pad;
        let y = area.top() + pad + 9.0;
        ui.painter().text(
            Pos2::new(x, y),
            Align2::LEFT_CENTER,
            "Add/Remove Windows Components",
            fonts::bold(13.0),
            theme::rgb(0x003399),
        );
        ui.painter().text(
            Pos2::new(x, y + 30.0),
            Align2::LEFT_CENTER,
            "Managing Windows Components is not implemented in this simulation.",
            FontId::proportional(11.0),
            Color32::BLACK,
        );
    }

    /// `#arp-view-set-access`.
    fn set_access(&mut self, ui: &mut egui::Ui, area: Rect) {
        let pad = 10.0;
        let header_y = area.top() + pad + 8.0;
        ui.painter().text(
            Pos2::new(area.left() + pad, header_y),
            Align2::LEFT_CENTER,
            "Choose a default program for each file type",
            FontId::proportional(12.0),
            theme::rgb(0x003399),
        );
        let rule_y = header_y + 12.0;
        paint_header_rule(ui, area, pad, rule_y);

        let list = list_rect(area, rule_y, pad);
        // `#file-associations-list { border:1px solid #7F9DB9; background-color:#ECE9D8; }`
        ui.painter().rect_filled(list, 0.0, theme::rgb(0xece9d8));
        ui.painter().rect_stroke(
            list,
            0.0,
            Stroke::new(1.0, theme::rgb(0x7f9db9)),
            StrokeKind::Inside,
        );
        ui.painter().text(
            list.center(),
            Align2::CENTER_CENTER,
            "File type associations are not available in this simulation.",
            FontId::proportional(11.0),
            theme::rgba(0x000000, 140),
        );
    }

    /// The confirmation spawned by the per-row "Change/Remove" button:
    /// `dialogHandler.spawnDialog({ icon:"question", title:"Confirm Uninstall" … })`.
    fn confirm_dialog(&mut self, ui: &mut egui::Ui, area: Rect) {
        let Some(index) = self.confirm else {
            return;
        };
        if index >= self.apps.len() {
            self.confirm = None;
            return;
        }
        let name = self.apps[index].name.clone();

        paint_confirm_backdrop(ui, area);
        let panel = Rect::from_center_size(area.center(), Vec2::new(330.0, 140.0));
        paint_confirm_panel(ui, panel, &name);
        self.draw_confirm_buttons(ui, panel);
    }

    /// Draws the Yes/No pair and applies the choice.
    ///
    /// The source falls back to an alert when no uninstall handler exists, so
    /// Yes reports that uninstall is unavailable rather than pretending to
    /// remove anything.
    fn draw_confirm_buttons(&mut self, ui: &mut egui::Ui, panel: Rect) {
        let button_y = panel.bottom() - 32.0;
        let no = Rect::from_min_size(
            Pos2::new(panel.right() - 12.0 - 75.0, button_y),
            Vec2::new(75.0, 23.0),
        );
        let yes = Rect::from_min_size(
            Pos2::new(no.left() - 6.0 - 75.0, button_y),
            Vec2::new(75.0, 23.0),
        );
        if xp_button(ui, yes, "Yes", true).clicked() {
            self.status = "Uninstall functionality is currently unavailable.".to_owned();
            self.confirm = None;
        }
        if xp_button(ui, no, "No", true).clicked() {
            self.confirm = None;
        }
    }

    /// Paints the status line along the bottom of the main pane.
    ///
    /// Falls back to a summary of the real prefix when nothing has happened
    /// yet, so the footer is never blank.
    fn draw_footer(&self, ui: &egui::Ui, main: Rect, area: Rect) {
        let footer_y = area.bottom() - 12.0;
        let (text, color) = if self.status.is_empty() {
            (
                format!(
                    "{} program(s) in {}",
                    self.apps.len(),
                    wine::prefix().display()
                ),
                theme::rgba(0x000000, 150),
            )
        } else {
            (self.status.clone(), theme::rgb(0x206020))
        };
        ui.painter().text(
            Pos2::new(main.left() + 10.0, footer_y),
            Align2::LEFT_CENTER,
            &text,
            FontId::proportional(10.0),
            color,
        );
    }
}

// ---- task pane --------------------------------------------------------------

/// Paints a task entry's selection fill, or its hover tint when it is not the
/// selected one.
fn paint_task_background(ui: &mut egui::Ui, item: Rect, active: bool, hovered: bool) {
    if active {
        // `.arp-sidebar-item.selected { background-color:#fff; border:1px solid #316AC5; }`
        ui.painter().rect_filled(item, 3.0, Color32::WHITE);
        ui.painter().rect_stroke(
            item,
            3.0,
            Stroke::new(1.0, theme::rgb(0x316ac5)),
            StrokeKind::Inside,
        );
        return;
    }
    if hovered {
        ui.painter()
            .rect_filled(item, 3.0, theme::rgba(0xffffff, 40));
    }
}

/// Paints a task entry's 32 px icon, centred above its caption.
fn paint_task_icon(ui: &mut egui::Ui, ctx: &mut AppCtx, icon: &str, item: Rect) {
    let icon_rect = Rect::from_min_size(
        Pos2::new(item.center().x - 16.0, item.top() + 6.0),
        Vec2::splat(32.0),
    );
    ctx.assets.image_fit(ui.painter(), icon, icon_rect);
}

/// Paints a task entry's wrapped caption in the selected or unselected style.
fn paint_task_caption(ui: &mut egui::Ui, item: Rect, lines: &[String], active: bool) {
    let color = if active {
        theme::XP_PANEL_TEXT
    } else {
        Color32::WHITE
    };
    let font = if active {
        fonts::bold(11.0)
    } else {
        FontId::proportional(11.0)
    };
    let mut y = item.top() + 44.0;
    for line in lines {
        ui.painter().text(
            Pos2::new(item.center().x, y),
            Align2::CENTER_CENTER,
            line,
            font.clone(),
            color,
        );
        y += 13.0;
    }
}

// ---- layout helpers ---------------------------------------------------------

/// The main pane right of the task pane.
fn main_rect(area: Rect) -> Rect {
    Rect::from_min_max(Pos2::new(area.left() + PANE_W, area.top()), area.max)
}

/// The bordered list inside a pane, from the header rule down to the footer.
fn list_rect(area: Rect, rule_y: f32, pad: f32) -> Rect {
    Rect::from_min_max(
        Pos2::new(area.left() + pad, rule_y + 6.0),
        Pos2::new(
            area.right() - pad,
            (area.bottom() - pad - 16.0).max(rule_y + 60.0),
        ),
    )
}

// ---- header ----------------------------------------------------------------

/// Paints the Change-or-Remove header: title, sort control, and the rule under it.
fn paint_change_remove_header(ui: &mut egui::Ui, area: Rect, pad: f32, header_y: f32) {
    // `h3` — color:#003399; font-size:12px; font-weight:normal.
    ui.painter().text(
        Pos2::new(area.left() + pad, header_y),
        Align2::LEFT_CENTER,
        "Currently installed programs:",
        FontId::proportional(12.0),
        theme::rgb(0x003399),
    );
    let small = FontId::proportional(10.0);
    let x = paint_sort_combo(ui, area, pad, header_y, &small);
    let x = paint_sort_label(ui, x, header_y, &small);
    paint_show_updates(ui, x, header_y, &small);
    paint_header_rule(ui, area, pad, header_y + 12.0);
}

/// Paints the "Sort by: Name" combo and returns the cursor left of it.
fn paint_sort_combo(ui: &mut egui::Ui, area: Rect, pad: f32, header_y: f32, small: &FontId) -> f32 {
    let mut x = area.right() - pad;
    let combo_w = measure(ui, "Name", small) + 28.0;
    let combo = Rect::from_min_size(
        Pos2::new(x - combo_w, header_y - 9.0),
        Vec2::new(combo_w, 18.0),
    );
    ui.painter().rect_filled(combo, 0.0, Color32::WHITE);
    ui.painter().rect_stroke(
        combo,
        0.0,
        Stroke::new(1.0, theme::rgb(0x7f9db9)),
        StrokeKind::Inside,
    );
    ui.painter().text(
        Pos2::new(combo.left() + 5.0, combo.center().y),
        Align2::LEFT_CENTER,
        "Name",
        small.clone(),
        Color32::from_gray(120),
    );
    let (ax, ay) = (combo.right() - 10.0, combo.center().y);
    ui.painter().add(Shape::convex_polygon(
        vec![
            Pos2::new(ax - 5.0, ay - 2.0),
            Pos2::new(ax + 5.0, ay - 2.0),
            Pos2::new(ax, ay + 3.0),
        ],
        Color32::from_gray(120),
        Stroke::NONE,
    ));
    x -= combo_w + 6.0;
    x
}

/// Paints the "Sort by:" caption and returns the cursor left of it.
fn paint_sort_label(ui: &mut egui::Ui, x: f32, header_y: f32, small: &FontId) -> f32 {
    let sort_w = measure(ui, "Sort by:", small);
    ui.painter().text(
        Pos2::new(x, header_y),
        Align2::RIGHT_CENTER,
        "Sort by:",
        small.clone(),
        Color32::BLACK,
    );
    x - sort_w - 14.0
}

/// Paints the disabled "Show updates" checkbox.
///
/// The source hides it with `display:none`; the port draws it greyed so the
/// header keeps the layout the transcription was measured against.
fn paint_show_updates(ui: &mut egui::Ui, x: f32, header_y: f32, small: &FontId) {
    let label = "Show updates";
    let label_w = measure(ui, label, small);
    let box_size = 13.0;
    let checkbox = Rect::from_min_size(
        Pos2::new(x - box_size - 4.0 - label_w, header_y - box_size / 2.0),
        Vec2::splat(box_size),
    );
    ui.painter()
        .rect_filled(checkbox, 1.0, theme::rgb(0xf4f3ee));
    ui.painter().rect_stroke(
        checkbox,
        1.0,
        Stroke::new(1.0, theme::rgb(0xa0a0a0)),
        StrokeKind::Inside,
    );
    ui.painter().text(
        Pos2::new(checkbox.right() + 4.0, header_y),
        Align2::LEFT_CENTER,
        label,
        small.clone(),
        Color32::from_gray(130),
    );
}

/// Paints the `border-bottom:1px solid #ccc` rule under a pane header.
fn paint_header_rule(ui: &mut egui::Ui, area: Rect, pad: f32, rule_y: f32) {
    ui.painter().line_segment(
        [
            Pos2::new(area.left() + pad, rule_y),
            Pos2::new(area.right() - pad, rule_y),
        ],
        Stroke::new(1.0, theme::rgb(0xcccccc)),
    );
}

// ---- program list ----------------------------------------------------------

/// What a click inside the program list asked the applet to do.
#[derive(Default)]
struct RowAction {
    /// The row that should be highlighted after this frame.
    selected: Option<usize>,
    /// The executable to start, from a Launch button or a double click.
    launch: Option<PathBuf>,
    /// The row awaiting an uninstall confirmation.
    remove: Option<usize>,
}

/// The right-aligned button and column positions inside one program row.
struct RowMetrics {
    /// The Launch button.
    launch: Rect,
    /// The Change/Remove button.
    change: Rect,
    /// Right edge of the Used column.
    used_right: f32,
    /// Right edge of the Size column.
    size_right: f32,
    /// Right edge of the Name column.
    name_right: f32,
}

/// Computes one row's column edges from its rectangle.
///
/// The three column gaps (54 px, 62 px) are the measured offsets between the
/// Size and Used captions in the source's flex row.
fn row_metrics(row: Rect) -> RowMetrics {
    let (change_w, launch_w, gap, button_h) = (96.0, 58.0, 6.0, 20.0);
    let change = Rect::from_min_size(
        Pos2::new(
            row.right() - 6.0 - change_w,
            row.center().y - button_h / 2.0,
        ),
        Vec2::new(change_w, button_h),
    );
    let launch = Rect::from_min_size(
        Pos2::new(
            change.left() - gap - launch_w,
            row.center().y - button_h / 2.0,
        ),
        Vec2::new(launch_w, button_h),
    );
    let used_right = launch.left() - 8.0;
    let size_right = used_right - 54.0;
    let name_right = size_right - 62.0;
    RowMetrics {
        launch,
        change,
        used_right,
        size_right,
        name_right,
    }
}

/// Paints the scroll viewport of program rows, then the rows themselves.
fn draw_app_rows(
    ui: &mut egui::Ui,
    assets: &mut Assets,
    apps: &[AppEntry],
    list: Rect,
    action: &mut RowAction,
) {
    crate::apps::place(ui, list, |ui| {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let width = ui.available_width();
                for (index, entry) in apps.iter().enumerate() {
                    draw_app_row(ui, assets, entry, index, width, action);
                }
            });
    });
}

/// Draws one program row and records the clicks inside it.
fn draw_app_row(
    ui: &mut egui::Ui,
    assets: &mut Assets,
    entry: &AppEntry,
    index: usize,
    width: f32,
    action: &mut RowAction,
) {
    let (row, response) = ui.allocate_exact_size(Vec2::new(width, ROW_H), Sense::click());
    if response.clicked() {
        action.selected = Some(index);
    }
    if response.double_clicked() {
        action.launch = Some(entry.exe.clone());
    }

    let selected = action.selected == Some(index);
    paint_row_background(ui, row, selected, response.hovered());

    let foreground = if selected {
        Color32::WHITE
    } else {
        Color32::BLACK
    };
    let metrics = row_metrics(row);
    paint_row_content(ui, assets, row, entry, &metrics, foreground);

    if xp_button(ui, metrics.launch, "Launch", true).clicked() {
        action.launch = Some(entry.exe.clone());
    }
    if xp_button(ui, metrics.change, "Change/Remove", true).clicked() {
        action.selected = Some(index);
        action.remove = Some(index);
    }
}

/// Paints a row's selection fill and its separator rule.
fn paint_row_background(ui: &mut egui::Ui, row: Rect, selected: bool, hovered: bool) {
    if selected {
        ui.painter().rect_filled(row, 0.0, theme::rgb(0x316ac5));
    } else if hovered {
        // `.app-entry-arp:hover { background-color:#F0F8FF; }`
        ui.painter().rect_filled(row, 0.0, theme::rgb(0xf0f8ff));
    }
    // `.app-entry-arp { border-bottom:1px solid #F0F0F0; }`
    ui.painter().line_segment(
        [
            Pos2::new(row.left(), row.bottom() - 0.5),
            Pos2::new(row.right(), row.bottom() - 0.5),
        ],
        Stroke::new(1.0, theme::rgb(0xf0f0f0)),
    );
}

/// Paints a row's icon and its Name / Size / Used captions.
fn paint_row_content(
    ui: &mut egui::Ui,
    assets: &mut Assets,
    row: Rect,
    entry: &AppEntry,
    metrics: &RowMetrics,
    foreground: Color32,
) {
    // `.app-icon-arp { width:20px; height:20px; margin-right:8px; }`
    let icon = Rect::from_min_size(
        Pos2::new(row.left() + 6.0, row.center().y - 10.0),
        Vec2::splat(20.0),
    );
    assets.image_fit(ui.painter(), DEFAULT_APP_ICON, icon);

    let name_x = icon.right() + 8.0;
    let font = FontId::proportional(11.0);
    let label = theme::ellipsize(
        ui.painter(),
        &entry.name,
        &font,
        (metrics.name_right - name_x).max(20.0),
    );
    ui.painter().text(
        Pos2::new(name_x, row.center().y),
        Align2::LEFT_CENTER,
        label,
        font.clone(),
        foreground,
    );
    ui.painter().text(
        Pos2::new(metrics.size_right, row.center().y),
        Align2::RIGHT_CENTER,
        format_size(entry.size),
        font.clone(),
        foreground,
    );
    ui.painter().text(
        Pos2::new(metrics.used_right, row.center().y),
        Align2::RIGHT_CENTER,
        entry.used,
        font,
        foreground,
    );
}

/// Paints the bordered frame around the program list.
fn paint_list_frame(ui: &mut egui::Ui, list: Rect) {
    ui.painter().rect_filled(list, 0.0, Color32::WHITE);
    ui.painter().rect_stroke(
        list,
        0.0,
        Stroke::new(1.0, theme::rgb(0x7f9db9)),
        StrokeKind::Inside,
    );
}

/// Paints the placeholder shown when the Wine prefix has no applications.
fn paint_empty_list(ui: &mut egui::Ui, list: Rect) {
    ui.painter().text(
        list.center(),
        Align2::CENTER_CENTER,
        "No third-party applications have been installed.",
        FontId::proportional(11.0),
        theme::rgba(0x000000, 140),
    );
}

// ---- confirmation dialog ---------------------------------------------------

/// Dims everything behind the confirmation dialog.
fn paint_confirm_backdrop(ui: &mut egui::Ui, area: Rect) {
    ui.painter()
        .rect_filled(area, 0.0, theme::rgba(0x000000, 80));
}

/// Paints the dialog frame, its title bar, the question glyph, and the prompt.
fn paint_confirm_panel(ui: &mut egui::Ui, panel: Rect, name: &str) {
    ui.painter().rect_filled(panel, 4.0, theme::rgb(0xece9d8));
    ui.painter().rect_stroke(
        panel,
        4.0,
        Stroke::new(1.0, theme::rgb(0x0a246a)),
        StrokeKind::Inside,
    );

    let title = Rect::from_min_size(
        Pos2::new(panel.left() + 4.0, panel.top() + 4.0),
        Vec2::new(panel.width() - 8.0, 20.0),
    );
    theme::gradient(ui.painter(), title, &theme::titlebar_active(), true);
    ui.painter().text(
        Pos2::new(title.left() + 8.0, title.center().y),
        Align2::LEFT_CENTER,
        "Confirm Uninstall",
        fonts::bold(11.0),
        Color32::WHITE,
    );

    // `icon:"question"` — drawn, since the source's dialog art is not bundled.
    ui.painter().text(
        Pos2::new(panel.left() + 28.0, panel.top() + 74.0),
        Align2::CENTER_CENTER,
        "?",
        fonts::bold(30.0),
        theme::rgb(0x003399),
    );

    paint_confirm_question(ui, panel, name);
}

/// Paints the wrapped "are you sure" prompt beside the question glyph.
fn paint_confirm_question(ui: &egui::Ui, panel: Rect, name: &str) {
    let text = format!("Are you sure you want to completely remove {name}?");
    let font = FontId::proportional(11.0);
    let mut y = panel.top() + 52.0;
    for line in wrap(ui.painter(), &text, &font, 230.0) {
        ui.painter().text(
            Pos2::new(panel.left() + 58.0, y),
            Align2::LEFT_CENTER,
            line,
            font.clone(),
            Color32::BLACK,
        );
        y += 15.0;
    }
}

// ---- metrics & painting helpers ---------------------------------------------

/// Width of `text` at `font`.
fn measure(ui: &egui::Ui, text: &str, font: &FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), font.clone(), Color32::BLACK)
        .size()
        .x
}

/// A classic XP push button (matches the dialog buttons used elsewhere in the app).
fn xp_button(ui: &mut egui::Ui, rect: Rect, label: &str, enabled: bool) -> egui::Response {
    let id = Id::new((
        "appwiz-button",
        label,
        rect.left() as i32,
        rect.top() as i32,
    ));
    let response = ui.interact(rect, id, Sense::click());
    let hovered = enabled && response.hovered();
    theme::vgrad(
        ui.painter(),
        rect,
        if hovered {
            theme::rgb(0xfdf5e8)
        } else {
            theme::rgb(0xf7f7f4)
        },
        if hovered {
            theme::rgb(0xf6cf9c)
        } else {
            theme::rgb(0xdedfd7)
        },
    );
    ui.painter().rect_stroke(
        rect,
        3.0,
        Stroke::new(
            1.0,
            if enabled {
                theme::rgb(0x003c74)
            } else {
                theme::rgb(0x9a9a90)
            },
        ),
        StrokeKind::Inside,
    );
    let color = if enabled {
        Color32::BLACK
    } else {
        Color32::from_gray(150)
    };
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        fonts::bold(11.0),
        color,
    );
    response
}

/// Greedy word wrap so a caption fits `max_width`.
fn wrap(painter: &egui::Painter, text: &str, font: &FontId, max_width: f32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let candidate = if current.is_empty() {
            word.to_owned()
        } else {
            format!("{current} {word}")
        };
        let width = painter
            .layout_no_wrap(candidate.clone(), font.clone(), Color32::BLACK)
            .size()
            .x;
        if width <= max_width || current.is_empty() {
            current = candidate;
        } else {
            lines.push(std::mem::take(&mut current));
            current = word.to_owned();
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

/// Total size, in bytes, of the files under `dir` (symlinks are not followed).
fn dir_size(dir: &Path) -> u64 {
    let mut total = 0u64;
    let mut budget = 20_000usize;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        if budget == 0 {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            if budget == 0 {
                break;
            }
            budget -= 1;
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(entry.path());
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

/// The XP "Used" vocabulary, bucketed from the folder's last-modified time
/// (Wine keeps no per-application usage statistics).
fn used_label(dir: &Path) -> &'static str {
    let Ok(modified) = std::fs::metadata(dir).and_then(|meta| meta.modified()) else {
        return "Rarely";
    };
    let Ok(age) = SystemTime::now().duration_since(modified) else {
        return "Frequently";
    };
    let days = age.as_secs() / 86_400;
    if days <= 30 {
        "Frequently"
    } else if days <= 180 {
        "Occasionally"
    } else {
        "Rarely"
    }
}

/// Formats a byte count the way the XP Size column does (`5.99MB`).
fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let value = bytes as f64;
    if bytes == 0 {
        String::new()
    } else if value >= GB {
        format!("{:.2}GB", value / GB)
    } else if value >= MB {
        format!("{:.2}MB", value / MB)
    } else {
        format!("{:.0}KB", (value / KB).max(1.0))
    }
}
