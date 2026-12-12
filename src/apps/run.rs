//! Run dialog.
//!
//! Ported from Reborn XP's `js/apps/run.js` (`xp.quenq.com`): the 341×154 dialog
//! with the `run.png` icon, the two-line prompt, the "Open:" field and the
//! OK / Cancel / Browse… buttons (Browse is disabled upstream).

use egui::{Align2, Color32, FontId, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};

use crate::apps::{AppCtx, XpApp};
use crate::ui::fonts;
use crate::ui::theme;

/// The Run dialog's state: what was typed, whether the field still needs its
/// one-time focus grab, and the last launch failure to report.
pub struct Run {
    /// The text in the `Open:` field.
    input: String,
    /// Set once, so the field takes focus on the first frame only.
    focus: bool,
    /// The launch failure shown in the error window; empty when there is none.
    error: String,
}

impl Default for Run {
    /// Starts with an empty field, the focus still pending, and no error.
    fn default() -> Self {
        Self {
            input: String::new(),
            focus: true,
            error: String::new(),
        }
    }
}

/// `apps.defaultAction` aliases the dialog resolves, mirroring `run.js`'s lookup
/// against the app registry.
fn resolve(name: &str) -> Option<&'static str> {
    match name.trim().to_ascii_lowercase().as_str() {
        "notepad" | "notepad.exe" => Some("Notepad"),
        "mspaint" | "paint" | "mspaint.exe" => Some("Paint"),
        "explorer" | "explorer.exe" | "my computer" => Some("My Computer"),
        "iexplore" | "iexplore.exe" | "internet explorer" => Some("Internet Explorer"),
        "winmine" | "winmine.exe" | "minesweeper" => Some("Minesweeper"),
        "cmd" | "cmd.exe" | "command prompt" => Some("Command Prompt"),
        "control" | "control.exe" | "control panel" => Some("Control Panel"),
        "winamp" | "winamp.exe" => Some("Winamp"),
        "regedit" | "regedit.exe" => Some("Registry Editor"),
        "winver" | "winver.exe" => Some("About Windows"),
        "helpctr" | "helpctr.exe" | "help" => Some("Help and Support"),
        "shimgvw" | "shimgvw.dll" | "imgviewer" => Some("Windows Picture and Fax Viewer"),
        "sysdm.cpl" | "system" | "system properties" => Some("System Properties"),
        "msinfo32" | "msinfo32.exe" | "msinfo" | "system information" => Some("System Information"),
        "devmgmt.msc" | "device manager" => Some("Device Manager"),
        "control folders" | "folder options" => Some("Folder Options"),
        "desk.cpl" => Some("Display Properties"),
        "inetcpl.cpl" | "internet options" => Some("Internet Options"),
        "appwiz.cpl" => Some("Add or Remove Programs"),
        "sndvol32" | "sndvol32.exe" => Some("Volume Control"),
        "taskmgr" | "taskmgr.exe" | "task manager" => Some("Windows Task Manager"),
        "calc" | "calc.exe" | "calculator" => Some("Calculator"),
        "charmap" | "charmap.exe" | "character map" => Some("Character Map"),
        "timedate.cpl" | "date and time" => Some("Date and Time"),
        _ => None,
    }
}

impl XpApp for Run {
    /// Draws the dialog: prompt, field, buttons, and any launch failure.
    ///
    /// The field and the button row are painted by separate functions because
    /// each owns different state, and because one `ui` holding both would nest
    /// past the four-level limit.
    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        let area = ctx.content_rect;
        ui.painter().rect_filled(area, 0.0, theme::rgb(0xf0f0ea));
        draw_prompt(ui, ctx, area);
        let entered = self.draw_open_field(ui, area);
        let clicked = draw_buttons(ui, ctx, area);
        self.draw_launch_error(ui);
        if entered || clicked {
            self.submit(ctx);
        }
    }
}

impl Run {
    /// Draws the labelled `Open:` field and reports whether Enter was pressed.
    ///
    /// The field keeps focus on the first frame so the dialog is typeable the
    /// moment it appears, which is how XP opens it.
    fn draw_open_field(&mut self, ui: &mut egui::Ui, area: Rect) -> bool {
        let font = FontId::proportional(11.0);
        let field_y = area.top() + 58.0;
        ui.painter().text(
            Pos2::new(area.left() + 12.0, field_y + 9.0),
            Align2::LEFT_CENTER,
            "Open:",
            font.clone(),
            Color32::BLACK,
        );
        let field = Rect::from_min_size(
            Pos2::new(area.left() + 48.0, field_y),
            Vec2::new(area.width() - 48.0 - 12.0, 20.0),
        );
        ui.painter().rect_filled(field, 0.0, Color32::WHITE);
        ui.painter().rect_stroke(
            field,
            0.0,
            Stroke::new(1.0, theme::rgb(0x7f9db9)),
            StrokeKind::Inside,
        );
        let edit = ui.put(
            field.shrink2(Vec2::new(3.0, 1.0)),
            egui::TextEdit::singleline(&mut self.input)
                .font(font)
                .frame(egui::Frame::NONE)
                .desired_width(field.width()),
        );
        if self.focus {
            edit.request_focus();
            self.focus = false;
        }
        edit.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter))
    }

    /// Shows the last launch failure, if any, in a small modal window.
    ///
    /// Kept apart from the body so the window's own closure never nests inside
    /// the field or button painters, and so the message survives a repaint.
    fn draw_launch_error(&mut self, ui: &mut egui::Ui) {
        if self.error.is_empty() {
            return;
        }
        let mut dismiss = false;
        egui::Window::new("Run")
            .id(Id::new("run-launch-error"))
            .collapsible(false)
            .resizable(false)
            .show(ui.ctx(), |ui| {
                ui.label(&self.error);
                if ui.button("OK").clicked() {
                    dismiss = true;
                }
            });
        if dismiss {
            self.error.clear();
        }
    }

    /// Launches what the user typed, or reports why it could not start.
    ///
    /// A known alias opens the shell's own app; anything else is handed to
    /// Wine, and an empty field is ignored rather than reported.
    fn submit(&mut self, ctx: &mut AppCtx) {
        let value = self.input.trim().to_owned();
        if let Some(name) = resolve(&value) {
            ctx.launch.push(name.to_owned());
            ctx.request_close();
            return;
        }
        if value.is_empty() {
            return;
        }
        match crate::platform::wine::run_command(&value) {
            Ok(()) => ctx.request_close(),
            Err(error) => self.error = format!("Windows cannot run '{value}'.\n{error}"),
        }
    }
}

/// Draws the dialog icon and the two-line prompt above the field.
fn draw_prompt(ui: &mut egui::Ui, ctx: &mut AppCtx, area: Rect) {
    let icon = Rect::from_min_size(
        Pos2::new(area.left() + 10.0, area.top() + 10.0),
        Vec2::splat(32.0),
    );
    ctx.assets.image_fit(ui.painter(), "cpl/run.png", icon);
    let text_x = icon.right() + 10.0;
    let font = FontId::proportional(11.0);
    ui.painter().text(
        Pos2::new(text_x, area.top() + 16.0),
        Align2::LEFT_CENTER,
        "Type the name of a program, folder, document, or",
        font.clone(),
        Color32::BLACK,
    );
    ui.painter().text(
        Pos2::new(text_x, area.top() + 30.0),
        Align2::LEFT_CENTER,
        "Internet resource, and Windows will open it for you.",
        font,
        Color32::BLACK,
    );
}

/// Draws Browse / Cancel / OK and reports whether OK was pressed.
///
/// Browse is painted disabled because `run.js` never wires it up; drawing it as
/// enabled would promise a file picker this port does not have.
fn draw_buttons(ui: &mut egui::Ui, ctx: &mut AppCtx, area: Rect) -> bool {
    let mut submit = false;
    let button_y = area.bottom() - 28.0;
    let mut x = area.right() - 12.0;
    for (label, enabled) in [("Browse...", false), ("Cancel", true), ("OK", true)] {
        let width = 75.0;
        let rect = Rect::from_min_size(Pos2::new(x - width, button_y), Vec2::new(width, 23.0));
        x -= width + 6.0;
        let response = ui.interact(rect, Id::new(("run-btn", label)), Sense::click());
        paint_run_button(ui, rect, label, enabled, response.hovered());
        if !enabled || !response.clicked() {
            continue;
        }
        match label {
            "OK" => submit = true,
            "Cancel" => ctx.request_close(),
            _ => {}
        }
    }
    submit
}

/// Paints one Run button in its normal, hovered or disabled state.
fn paint_run_button(ui: &egui::Ui, rect: Rect, label: &str, enabled: bool, hovered: bool) {
    let hovered = enabled && hovered;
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
    let text_color = if enabled {
        Color32::BLACK
    } else {
        Color32::from_gray(150)
    };
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        fonts::bold(11.0),
        text_color,
    );
}
