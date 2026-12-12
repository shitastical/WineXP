//! About Windows (`winver.exe`).
//!
//! Ported from Windows XP `winver.exe` and Reborn XP `winver.js`:
//! The Windows banner, version string (5.1.2600 Service Pack 2 + Wine bridge version),
//! user registration info from [`crate::core::accounts::Accounts`], and physical RAM from `/proc/meminfo`.

use egui::{Align2, Color32, FontId, Id, Painter, Pos2, Rect, Sense, Stroke, Ui, Vec2};

use crate::apps::{AppCtx, XpApp};
use crate::ui::assets::Assets;
use crate::ui::fonts;
use crate::ui::theme;

/// Height of the white banner strip that carries the Windows logo.
const BANNER_H: f32 = 70.0;
/// Inset from the dialog edge to the text block and the OK button.
const PAD: f32 = 18.0;

/// The About Windows dialog.
pub struct WinVer {
    /// Product name shown above the version line, when the shell overrides the
    /// default "Microsoft Windows" wording for a branded build.
    pub app_name: Option<String>,
}

impl Default for WinVer {
    /// Opens with the stock product name.
    fn default() -> Self {
        Self { app_name: None }
    }
}

impl WinVer {
    /// Draws the white banner and the rule under it.
    ///
    /// Returns the y where the text block starts, so the caller does not repeat
    /// the banner height.
    fn draw_banner(&self, ui: &Ui, assets: &mut Assets, area: Rect) -> f32 {
        let banner = Rect::from_min_size(area.min, Vec2::new(area.width(), BANNER_H));
        ui.painter().rect_filled(banner, 0.0, Color32::WHITE);
        assets.image_fit(
            ui.painter(),
            "boot/xp_loading_logo.jpg",
            Rect::from_center_size(banner.center(), Vec2::new(260.0, 60.0)),
        );

        draw_rule(ui.painter(), area.left(), area.right(), banner.bottom());
        banner.bottom() + 16.0
    }

    /// Draws the product name, version and copyright lines.
    ///
    /// Returns the y of the registration block, past the inset rule.
    fn draw_version_block(&self, ui: &Ui, area: Rect, mut y: f32) -> f32 {
        let left = area.left() + PAD;
        let product = self
            .app_name
            .as_deref()
            .unwrap_or("Microsoft\u{00ae} Windows");
        ui.painter().text(
            Pos2::new(left, y),
            Align2::LEFT_TOP,
            product,
            fonts::bold(12.0),
            Color32::BLACK,
        );
        y += 18.0;

        let wine =
            crate::platform::wine::windows_version().unwrap_or_else(|| "Windows XP".to_owned());
        let version = format!(
            "Version 5.1 (Build 2600.xpsp_sp2_rtm.040803-2158 : Service Pack 2) \u{2014} {wine}"
        );
        ui.painter().text(
            Pos2::new(left, y),
            Align2::LEFT_TOP,
            version,
            FontId::proportional(11.0),
            Color32::BLACK,
        );
        y += 16.0;

        ui.painter().text(
            Pos2::new(left, y),
            Align2::LEFT_TOP,
            "Copyright \u{00a9} 1985-2001 Microsoft Corporation",
            FontId::proportional(11.0),
            Color32::BLACK,
        );
        y += 24.0;

        draw_rule(ui.painter(), left, area.right() - PAD, y);
        y + 12.0
    }

    /// Draws the "licensed to" block and the physical-memory line.
    fn draw_registration(&self, ui: &Ui, ctx: &AppCtx, area: Rect, mut y: f32) {
        let left = area.left() + PAD;
        ui.painter().text(
            Pos2::new(left, y),
            Align2::LEFT_TOP,
            "This product is licensed to:",
            FontId::proportional(11.0),
            Color32::BLACK,
        );
        y += 16.0;

        let user = if ctx.user_name.is_empty() {
            "User"
        } else {
            &ctx.user_name
        };
        ui.painter().text(
            Pos2::new(left + 16.0, y),
            Align2::LEFT_TOP,
            user,
            fonts::bold(11.0),
            Color32::BLACK,
        );
        y += 15.0;

        ui.painter().text(
            Pos2::new(left + 16.0, y),
            Align2::LEFT_TOP,
            "WineXP Workstation",
            FontId::proportional(11.0),
            Color32::BLACK,
        );
        y += 24.0;

        let memory_kb = read_mem_total_kb().unwrap_or(524288);
        ui.painter().text(
            Pos2::new(left, y),
            Align2::LEFT_TOP,
            format!("Physical memory available to Windows: {memory_kb} KB"),
            FontId::proportional(11.0),
            Color32::BLACK,
        );
    }

    /// Draws the bottom-right OK button and closes the window when it is pressed.
    ///
    /// The button paints pressed while the pointer is held down on it, which is
    /// the only feedback this dialog has.
    fn draw_ok_button(&self, ui: &mut Ui, ctx: &mut AppCtx, area: Rect) {
        let rect = Rect::from_min_size(
            Pos2::new(area.right() - 75.0 - PAD, area.bottom() - 23.0 - 14.0),
            Vec2::new(75.0, 23.0),
        );
        let response = ui.interact(rect, Id::new("winver-ok"), Sense::click());
        let pressed = response.is_pointer_button_down_on();
        ui.painter().rect_filled(rect, 0.0, theme::rgb(0xece9d8));
        if pressed {
            theme::bevel(
                ui.painter(),
                rect,
                theme::rgb(0x404040),
                theme::rgb(0xffffff),
            );
        } else {
            theme::bevel(
                ui.painter(),
                rect,
                theme::rgb(0xffffff),
                theme::rgb(0x404040),
            );
        }
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            "OK",
            FontId::proportional(11.0),
            Color32::BLACK,
        );
        if response.clicked() {
            ctx.request_close();
        }
    }
}

impl XpApp for WinVer {
    /// Draws the dialog: banner, version block, registration block, OK button.
    fn ui(&mut self, ui: &mut Ui, ctx: &mut AppCtx) {
        let area = ctx.content_rect;
        ui.painter().rect_filled(area, 0.0, theme::rgb(0xf0f0ea));

        let y = self.draw_banner(ui, ctx.assets, area);
        let y = self.draw_version_block(ui, area, y);
        self.draw_registration(ui, ctx, area, y);
        self.draw_ok_button(ui, ctx, area);
    }
}

/// Draws the two-tone hairline used under the banner and between the blocks.
///
/// One light pixel under one grey pixel is the XP etched rule; the caller
/// chooses the inset by passing the x range.
fn draw_rule(painter: &Painter, from: f32, to: f32, y: f32) {
    painter.line_segment(
        [Pos2::new(from, y), Pos2::new(to, y)],
        Stroke::new(1.0, theme::rgb(0xa0a0a0)),
    );
    painter.line_segment(
        [Pos2::new(from, y + 1.0), Pos2::new(to, y + 1.0)],
        Stroke::new(1.0, Color32::WHITE),
    );
}

/// Reads `MemTotal` from `/proc/meminfo`, in kilobytes.
///
/// Returns `None` when the file is missing or malformed; the caller then shows
/// the 512 MB figure XP reports on a machine with no readable memory map.
fn read_mem_total_kb() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    for line in text.lines() {
        if line.starts_with("MemTotal:") {
            let value = line.split_whitespace().nth(1)?;
            return value.parse::<u64>().ok();
        }
    }
    None
}
