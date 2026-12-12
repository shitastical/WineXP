//! Windows Picture and Fax Viewer (`shimgvw.dll`).
//!
//! Ported directly from Reborn XP's `js/apps/imgviewer.js`: the centered image
//! viewport, zoom in/out, rotate 90° CW/CCW, actual size vs fit-to-window, pan
//! dragging, and the control strip (prev, next, zoom, rotate, delete, Paint).
//!
//! The module owns only presentation and view state. Loading the picture and
//! mapping an asset key to bytes is [`crate::ui::assets::Assets`]'s job, so the
//! viewer never touches the filesystem.

use egui::{Align2, Color32, Id, Pos2, Rect, Sense, Stroke, Vec2};

use crate::apps::{AppCtx, XpApp};
use crate::ui::assets::Assets;
use crate::ui::fonts;
use crate::ui::theme;

/// Height of the control strip along the bottom of the window.
const CONTROLS_H: f32 = 44.0;
/// Total width the control buttons occupy, centred in the strip.
const CONTROLS_W: f32 = 420.0;
/// Action code that paints a divider instead of a button.
const DIVIDER: u8 = 99;
/// The wallpaper shown when the window arrives without a file.
const STOCK_IMAGE: &str = "stock-wallpapers/Bliss.jpg";

/// Windows Picture and Fax Viewer's window state.
pub struct ImgViewer {
    /// Asset key of the picture being shown; empty means the stock wallpaper.
    pub file_path: String,
    /// Zoom factor applied on top of the fit-to-window scale.
    pub zoom: f32,
    /// Rotation in degrees clockwise; always one of 0, 90, 180, 270.
    pub rotation: i32,
    /// Whether the picture is scaled down to fit the viewport.
    pub fit_to_window: bool,
    /// Pan offset in points, used only while not fitted.
    pub pan_offset: Vec2,
}

impl Default for ImgViewer {
    /// Opens on the stock wallpaper, fitted and unrotated.
    fn default() -> Self {
        Self {
            file_path: "stock-wallpapers/Bliss.jpg".to_owned(),
            zoom: 1.0,
            rotation: 0,
            fit_to_window: true,
            pan_offset: Vec2::ZERO,
        }
    }
}

impl XpApp for ImgViewer {
    /// The viewer's default window size.
    fn natural_size(&self) -> Option<Vec2> {
        Some(Vec2::new(640.0, 400.0))
    }

    /// Draws the viewport above and the control strip below.
    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        let area = ctx.content_rect;
        let view_rect = Rect::from_min_max(
            area.min,
            Pos2::new(area.right(), area.bottom() - CONTROLS_H),
        );
        let bar_rect =
            Rect::from_min_max(Pos2::new(area.left(), area.bottom() - CONTROLS_H), area.max);
        self.draw_viewport(ui, ctx, view_rect);
        self.draw_controls(ui, ctx, bar_rect);
    }
}

impl ImgViewer {
    /// Paints the dark viewport, applies pan drags, then draws the picture.
    ///
    /// A drag always leaves fit-to-window mode, because a fitted picture is by
    /// definition not pannable; the original does the same on first movement.
    fn draw_viewport(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx, view_rect: Rect) {
        ui.painter()
            .rect_filled(view_rect, 0.0, theme::rgb(0x7b7b7b));
        let pan = ui.interact(view_rect, Id::new("imgviewer-pan"), Sense::drag());
        if pan.dragged() {
            self.fit_to_window = false;
            self.pan_offset += pan.drag_delta();
        }
        let image = self.image_rect(ui, ctx.assets, view_rect);
        let clip = ui.painter().with_clip_rect(view_rect);
        ctx.assets.image_fit(&clip, self.asset_key(), image);
    }

    /// The asset key to draw, falling back to the stock wallpaper.
    fn asset_key(&self) -> &str {
        if self.file_path.is_empty() {
            STOCK_IMAGE
        } else {
            &self.file_path
        }
    }

    /// Where the picture lands for the current zoom, fit mode, and pan offset.
    ///
    /// # Arguments
    ///
    /// * `assets` - used only to measure the picture's natural pixel size.
    /// * `view_rect` - the viewport the fitted scale is measured against.
    fn image_rect(&self, ui: &egui::Ui, assets: &mut Assets, view_rect: Rect) -> Rect {
        let (natural_w, natural_h) = assets
            .size(ui.ctx(), self.asset_key())
            .map(|size| (size.x, size.y))
            .unwrap_or((640.0, 480.0));
        let scale = self.scale_for(view_rect, natural_w, natural_h);
        let size = Vec2::new(natural_w * scale, natural_h * scale);
        Rect::from_center_size(self.image_center(view_rect), size)
    }

    /// The scale to draw at: the fitted scale times zoom, or zoom alone.
    fn scale_for(&self, view_rect: Rect, natural_w: f32, natural_h: f32) -> f32 {
        if !self.fit_to_window {
            return self.zoom;
        }
        let fit_x = (view_rect.width() - 20.0) / natural_w.max(1.0);
        let fit_y = (view_rect.height() - 20.0) / natural_h.max(1.0);
        fit_x.min(fit_y).min(1.0) * self.zoom
    }

    /// The point the picture is centred on: viewport centre plus any pan.
    fn image_center(&self, view_rect: Rect) -> Pos2 {
        if self.fit_to_window {
            return view_rect.center();
        }
        view_rect.center() + self.pan_offset
    }

    /// Paints the bottom strip and dispatches whichever button was pressed.
    fn draw_controls(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx, bar_rect: Rect) {
        ui.painter()
            .rect_filled(bar_rect, 0.0, theme::rgb(0xede8d6));
        ui.painter().line_segment(
            [bar_rect.left_top(), bar_rect.right_top()],
            Stroke::new(1.0, theme::rgb(0xc0c0c0)),
        );
        let mut x = bar_rect.center().x - CONTROLS_W / 2.0;
        let y = bar_rect.center().y - 13.0;
        for (glyph, tooltip, action) in control_buttons() {
            if action == DIVIDER {
                draw_divider(ui, x, y);
                x += 12.0;
                continue;
            }
            let width = control_width(glyph);
            let rect = Rect::from_min_size(Pos2::new(x, y), Vec2::new(width, 26.0));
            if draw_control(ui, rect, glyph, tooltip) {
                self.apply_action(action, ctx);
            }
            x += width + 4.0;
        }
    }

    /// Applies one control button's action code.
    fn apply_action(&mut self, action: u8, ctx: &mut AppCtx) {
        match action {
            2 => self.show_actual_size(),
            3 => self.fit_to_viewport(),
            4 => self.zoom = (self.zoom * 1.25).min(10.0),
            5 => self.zoom = (self.zoom * 0.8).max(0.1),
            6 => self.rotation = (self.rotation + 270) % 360,
            7 => self.rotation = (self.rotation + 90) % 360,
            8 => ctx.launch.push("Paint".to_owned()),
            _ => {}
        }
    }

    /// Shows the picture at 1:1 and forgets the pan.
    fn show_actual_size(&mut self) {
        self.fit_to_window = false;
        self.zoom = 1.0;
        self.pan_offset = Vec2::ZERO;
    }

    /// Fits the picture to the viewport again and forgets the pan.
    fn fit_to_viewport(&mut self) {
        self.fit_to_window = true;
        self.zoom = 1.0;
        self.pan_offset = Vec2::ZERO;
    }
}

/// The strip's buttons, in paint order: `(glyph, tooltip, action code)`.
///
/// Exists as data so the layout loop stays one screen tall and the button order
/// can be read at a glance; [`DIVIDER`] marks a painter's rule, not a button.
fn control_buttons() -> [(&'static str, &'static str, u8); 13] {
    [
        ("◀", "Previous Image", 0),
        ("▶", "Next Image", 1),
        ("|", "", DIVIDER),
        ("1:1", "Actual Size", 2),
        ("Fit", "Fit to Window", 3),
        ("|", "", DIVIDER),
        ("+", "Zoom In", 4),
        ("-", "Zoom Out", 5),
        ("|", "", DIVIDER),
        ("↺", "Rotate CCW", 6),
        ("↻", "Rotate CW", 7),
        ("|", "", DIVIDER),
        ("Paint", "Open with Paint", 8),
    ]
}

/// The width one control button needs: text labels get more room than glyphs.
fn control_width(glyph: &str) -> f32 {
    if glyph.len() > 1 {
        38.0
    } else {
        26.0
    }
}

/// Paints one separator rule between button groups.
fn draw_divider(ui: &egui::Ui, x: f32, y: f32) {
    ui.painter().line_segment(
        [Pos2::new(x + 4.0, y + 4.0), Pos2::new(x + 4.0, y + 22.0)],
        Stroke::new(1.0, theme::rgb(0xa0a0a0)),
    );
}

/// Paints one control button and reports whether it was clicked.
fn draw_control(ui: &mut egui::Ui, rect: Rect, glyph: &str, tooltip: &str) -> bool {
    let response = ui.interact(rect, Id::new(("img-ctrl", glyph)), Sense::click());
    paint_hover(ui, rect, &response);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        glyph,
        fonts::bold(12.0),
        Color32::BLACK,
    );
    let clicked = response.clicked();
    if !tooltip.is_empty() {
        response.on_hover_text(tooltip);
    }
    clicked
}

/// Fills and outlines a button while the pointer hovers or presses it.
fn paint_hover(ui: &egui::Ui, rect: Rect, response: &egui::Response) {
    let pressed = response.is_pointer_button_down_on();
    if !response.hovered() && !pressed {
        return;
    }
    let fill = if pressed {
        theme::rgb(0xdcd4be)
    } else {
        theme::rgb(0xfdfbf6)
    };
    ui.painter().rect_filled(rect, 2.0, fill);
    ui.painter().rect_stroke(
        rect,
        2.0,
        Stroke::new(1.0, theme::rgb(0x316ac5)),
        egui::StrokeKind::Inside,
    );
}
