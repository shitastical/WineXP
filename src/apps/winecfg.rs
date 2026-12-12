//! Wine Configuration (`winecfg`).
//!
//! Surfaces the *real* host Wine prefix: the drives from `dosdevices`, the
//! Windows applications installed under `Program Files`, the reported Windows
//! version, and a Launch action that starts an installed app as a real Wine
//! process. Layout follows `winecfg`'s Applications / Drives tabs.
//!
//! The module owns presentation only. Everything it shows comes from
//! [`crate::platform::wine`], which is the one place that knows how a prefix is
//! laid out.

use std::path::PathBuf;

use egui::{Align2, Color32, FontId, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};

use crate::apps::{place, AppCtx, XpApp};
use crate::platform::wine;
use crate::ui::fonts;
use crate::ui::theme;

/// The two tabs `winecfg` presents.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    /// Installed Windows applications, launched by double click.
    Applications,
    /// The `dosdevices` drive mappings.
    Drives,
}

/// The applet's state.
pub struct WineCfg {
    /// Which tab is showing.
    tab: Tab,
    /// Selected row in the application list, if any.
    selected: Option<usize>,
    /// The status line under the panel: launch results and failures.
    status: String,
}

impl Default for WineCfg {
    /// Starts on the Applications tab with nothing selected.
    fn default() -> Self {
        Self {
            tab: Tab::Applications,
            selected: None,
            status: String::new(),
        }
    }
}

impl WineCfg {
    /// Draws the native-tools toolbar along the top.
    ///
    /// Each button starts the real Wine tool against the configured prefix; the
    /// outcome is reported in the status line rather than swallowed, because a
    /// missing `winecfg` binary is the common failure here.
    fn draw_toolbar(&mut self, ui: &mut egui::Ui, area: Rect) {
        let toolbar = Rect::from_min_size(area.min, Vec2::new(area.width(), 32.0));
        let mut chosen = None;
        place(ui, toolbar, |ui| {
            chosen = draw_tool_buttons(ui);
        });
        let Some((label, command)) = chosen else {
            return;
        };
        let result = if command == "winecfg" {
            wine::configure()
        } else {
            wine::run_command(command)
        };
        self.status = match result {
            Ok(()) => format!("Started {label} in {}", wine::prefix().display()),
            Err(error) => format!("Could not start {label}: {error}"),
        };
    }

    /// Draws the tab strip and returns the panel rectangle beneath it.
    fn draw_tabs(&mut self, ui: &mut egui::Ui, area: Rect) -> Rect {
        let tabs_y = area.top() + 32.0;
        let mut x = area.left() + 6.0;
        for (tab, label) in [(Tab::Applications, "Applications"), (Tab::Drives, "Drives")] {
            let width = measure(ui, label, &FontId::proportional(11.0)) + 24.0;
            let rect = Rect::from_min_size(Pos2::new(x, tabs_y), Vec2::new(width, 22.0));
            let response = ui.interact(rect, Id::new(("winecfg-tab", label)), Sense::click());
            if response.clicked() {
                self.tab = tab;
            }
            paint_tab(ui.painter(), rect, label, self.tab == tab);
            x += width + 2.0;
        }
        Rect::from_min_max(
            Pos2::new(area.left() + 6.0, tabs_y + 22.0),
            Pos2::new(area.right() - 6.0, area.bottom() - 46.0),
        )
    }

    /// Draws the status line between the panel and the footer.
    fn draw_status(&self, ui: &mut egui::Ui, area: Rect) {
        place(
            ui,
            Rect::from_min_size(
                Pos2::new(area.left() + 8.0, area.bottom() - 42.0),
                Vec2::new(area.width() - 16.0, 20.0),
            ),
            |ui| {
                ui.label(&self.status);
            },
        );
    }

    /// Draws the prefix, Windows version and Wine availability footer.
    fn draw_footer(&self, painter: &egui::Painter, area: Rect) {
        let version = wine::windows_version().unwrap_or_else(|| "unknown".to_owned());
        let availability = if wine::is_available() {
            "found"
        } else {
            "not found on PATH"
        };
        let text = format!(
            "Prefix: {}   •   {}   •   wine {}",
            wine::prefix().display(),
            version,
            availability
        );
        painter.text(
            Pos2::new(area.left() + 8.0, area.bottom() - 18.0),
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(10.0),
            theme::rgba(0x000000, 150),
        );
    }

    /// Draws the Applications tab: header, list, then any launch status.
    fn applications(&mut self, ui: &mut egui::Ui, panel: Rect) {
        let apps = wine::installed_apps();
        if apps.is_empty() {
            ui.painter().text(
                panel.center(),
                Align2::CENTER_CENTER,
                "No Windows applications found in Program Files.",
                FontId::proportional(11.0),
                theme::rgba(0x000000, 140),
            );
            return;
        }
        paint_application_header(ui.painter(), panel);
        let launch = draw_application_rows(ui, panel, &apps, &mut self.selected);
        if let Some(exe) = launch {
            self.status = match wine::launch(&exe) {
                Ok(()) => format!("Launched {}", exe.display()),
                Err(error) => format!("Could not launch: {error}"),
            };
        }
        paint_status_note(ui.painter(), panel, &self.status);
    }

    /// Draws the Drives tab: one bordered row per `dosdevices` mapping.
    fn drives(&mut self, ui: &mut egui::Ui, panel: Rect) {
        ui.painter().text(
            Pos2::new(panel.left() + 10.0, panel.top() + 16.0),
            Align2::LEFT_CENTER,
            "Drive mappings (dosdevices):",
            fonts::bold(11.0),
            theme::XP_PANEL_TEXT,
        );
        let mut y = panel.top() + 34.0;
        let row_height = 22.0;
        for drive in wine::drives() {
            if y + row_height > panel.bottom() - 6.0 {
                break;
            }
            let rect = Rect::from_min_size(
                Pos2::new(panel.left() + 6.0, y),
                Vec2::new(panel.width() - 12.0, row_height - 2.0),
            );
            paint_drive_row(ui.painter(), rect, &drive);
            y += row_height;
        }
    }
}

impl XpApp for WineCfg {
    /// Draws the applet: toolbar, tab strip, panel, status line and footer.
    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        let area = ctx.content_rect;
        ui.painter().rect_filled(area, 0.0, theme::rgb(0xf0f0ea));

        self.draw_toolbar(ui, area);
        let panel = self.draw_tabs(ui, area);
        ui.painter().rect_filled(panel, 0.0, Color32::WHITE);
        ui.painter().rect_stroke(
            panel,
            0.0,
            Stroke::new(1.0, theme::rgb(0x8f8f7e)),
            StrokeKind::Inside,
        );

        match self.tab {
            Tab::Applications => self.applications(ui, panel),
            Tab::Drives => self.drives(ui, panel),
        }
        self.draw_status(ui, area);
        self.draw_footer(ui.painter(), area);
    }
}

/// Draws the four native Wine tool buttons and reports the one pressed.
///
/// Returns `(caption, command)` so the caller can report which tool was
/// started in the status line.
fn draw_tool_buttons(ui: &mut egui::Ui) -> Option<(&'static str, &'static str)> {
    let tools = [
        ("Configure Wine...", "winecfg"),
        ("Wine Registry...", "regedit.exe"),
        ("Add/Remove Programs...", "uninstaller.exe"),
        ("Wine Command Prompt...", "cmd.exe"),
    ];
    let mut chosen = None;
    ui.horizontal(|ui| {
        for (label, command) in tools {
            if ui.button(label).clicked() {
                chosen = Some((label, command));
            }
        }
    });
    chosen
}

/// Draws one tab, filled white when it is the active one.
fn paint_tab(painter: &egui::Painter, rect: Rect, label: &str, active: bool) {
    let (top, bottom) = if active {
        (Color32::WHITE, Color32::WHITE)
    } else {
        (theme::rgb(0xe0dfd5), theme::rgb(0xc8c7bd))
    };
    theme::vgrad(painter, rect, top, bottom);
    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, theme::rgb(0x8f8f7e)),
        StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(11.0),
        Color32::BLACK,
    );
}

/// Draws the Applications tab's caption above the list.
fn paint_application_header(painter: &egui::Painter, panel: Rect) {
    painter.text(
        Pos2::new(panel.left() + 10.0, panel.top() + 16.0),
        Align2::LEFT_CENTER,
        "Applications installed in this Wine prefix:",
        fonts::bold(11.0),
        theme::XP_PANEL_TEXT,
    );
}

/// Draws one installed application row inside the panel's scroll area.
///
/// Selection is applied before painting so a click highlights the row in the
/// same frame, which is what the native `winecfg` list does. Returns true when
/// the row was double-clicked, meaning "launch this application".
fn draw_application_row(
    ui: &mut egui::Ui,
    row: Rect,
    index: usize,
    app: &wine::InstalledApp,
    selected: &mut Option<usize>,
) -> bool {
    let response = ui.interact(row, Id::new(("winecfg-app", index)), Sense::click());
    if response.clicked() {
        *selected = Some(index);
    }
    if *selected == Some(index) {
        ui.painter().rect_filled(row, 2.0, theme::rgb(0x316ac5));
    }
    let colour = if *selected == Some(index) {
        Color32::WHITE
    } else {
        Color32::BLACK
    };
    ui.painter().text(
        Pos2::new(row.left() + 6.0, row.center().y),
        Align2::LEFT_CENTER,
        &app.name,
        FontId::proportional(11.0),
        colour,
    );
    response.double_clicked()
}

/// Draws the scrollable application list and reports the executable to launch.
///
/// The scroll area lives here rather than in [`WineCfg::applications`] so the
/// per-row loop stays at three indentation levels; keeping it inline pushed the
/// row body past the four-level ceiling.
fn draw_application_rows(
    ui: &mut egui::Ui,
    panel: Rect,
    apps: &[wine::InstalledApp],
    selected: &mut Option<usize>,
) -> Option<PathBuf> {
    let mut y = panel.top() + 32.0;
    let row_height = 20.0;
    let mut launch = None;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (index, app) in apps.iter().enumerate() {
                if y + row_height > panel.bottom() - 6.0 {
                    break;
                }
                let row = Rect::from_min_size(
                    Pos2::new(panel.left() + 6.0, y),
                    Vec2::new(panel.width() - 12.0, row_height - 2.0),
                );
                if draw_application_row(ui, row, index, app, selected) {
                    launch = Some(app.exe.clone());
                }
                y += row_height;
            }
        });
    launch
}

/// Draws one drive mapping row: letter, label, then host target.
fn paint_drive_row(painter: &egui::Painter, rect: Rect, drive: &wine::Drive) {
    painter.rect_stroke(
        rect,
        2.0,
        Stroke::new(1.0, theme::rgba(0x000000, 30)),
        StrokeKind::Inside,
    );
    painter.text(
        Pos2::new(rect.left() + 8.0, rect.center().y),
        Align2::LEFT_CENTER,
        format!("{}:", drive.letter),
        fonts::bold(11.0),
        theme::rgb(0x000080),
    );
    painter.text(
        Pos2::new(rect.left() + 44.0, rect.center().y),
        Align2::LEFT_CENTER,
        drive.label(),
        FontId::proportional(11.0),
        Color32::BLACK,
    );
    painter.text(
        Pos2::new(rect.left() + 140.0, rect.center().y),
        Align2::LEFT_CENTER,
        drive.target.display().to_string(),
        FontId::proportional(10.0),
        theme::rgba(0x000000, 150),
    );
}

/// Draws the last launch result along the bottom of the Applications panel.
fn paint_status_note(painter: &egui::Painter, panel: Rect, status: &str) {
    if status.is_empty() {
        return;
    }
    painter.text(
        Pos2::new(panel.left() + 10.0, panel.bottom() - 12.0),
        Align2::LEFT_CENTER,
        status,
        FontId::proportional(10.0),
        theme::rgb(0x206020),
    );
}

/// Width of `text` at `font`.
fn measure(ui: &egui::Ui, text: &str, font: &FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), font.clone(), Color32::BLACK)
        .size()
        .x
}
