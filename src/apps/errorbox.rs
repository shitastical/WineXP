//! Error dialog, transcribed from `apps/ErrorBox/index.js`.

use egui::{Align2, FontId, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};

use crate::apps::{AppCtx, XpApp};
use crate::ui::theme;

/// A modal error dialog with a single OK button.
///
/// Exists because several shell paths need to report a failure without owning
/// a window class: the shell creates one, hands it the text, and gets a close
/// request when the user acknowledges.
pub struct ErrorBox {
    /// The text to show, split on newlines when painted.
    message: String,
}

impl ErrorBox {
    /// Wraps a message in a dialog the shell can push onto its window stack.
    pub fn new(message: String) -> Self {
        Self { message }
    }
}

impl XpApp for ErrorBox {
    /// Outer window size derived from the message length (the original used an
    /// auto height: 12px padding + top row + 22px button + 12px padding, plus
    /// the 31px of window chrome).
    fn natural_size(&self) -> Option<Vec2> {
        let lines = self.message.split('\n').count() as f32;
        let top = 30.0f32.max(2.0 + lines * 16.0 + 12.0);
        let content_h = 12.0 + top + 22.0 + 12.0;
        Some(Vec2::new(380.0, content_h + 31.0))
    }

    /// Draws the warning icon, the message lines and the OK button.
    ///
    /// The dialog paints its own background because the shell hands apps only a
    /// content rectangle; anything left unpainted would show the desktop through.
    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        let area = ctx.content_rect;
        let pad = 12.0;
        ui.painter().rect_filled(area, 0.0, theme::rgb(0xf5f5f5));
        self.draw_message(ui, ctx, area, pad);
        if draw_ok_button(ui, area, pad) {
            ctx.request_close();
        }
    }
}

impl ErrorBox {
    /// Draws the 30 px warning icon and the message lines beside it.
    ///
    /// The 16 px line height and two-pixel offset come from the original's
    /// `.error__messages` rule; the glyph is XP's standard error icon.
    fn draw_message(&self, ui: &mut egui::Ui, ctx: &mut AppCtx, area: Rect, pad: f32) {
        let icon = Rect::from_min_size(
            Pos2::new(area.left() + pad, area.top() + pad),
            Vec2::splat(30.0),
        );
        ctx.assets
            .image(ui.painter(), "windowsIcons/897(32x32).png", icon);
        let message_left = icon.right() + 20.0;
        let message_top = area.top() + pad + 2.0;
        let font = FontId::proportional(11.0);
        for (index, line) in self.message.split('\n').enumerate() {
            ui.painter().text(
                Pos2::new(message_left, message_top + index as f32 * 16.0),
                Align2::LEFT_TOP,
                line,
                font.clone(),
                theme::rgb(0x000000),
            );
        }
    }
}

/// Draws the centred 80 × 22 OK button and reports whether it was clicked.
///
/// The pressed state swaps the inset shadow from bottom-right to top-left,
/// which is the only visual feedback the original gives.
fn draw_ok_button(ui: &mut egui::Ui, area: Rect, pad: f32) -> bool {
    let button = Rect::from_min_size(
        Pos2::new(area.center().x - 40.0, area.bottom() - pad - 22.0),
        Vec2::new(80.0, 22.0),
    );
    let response = ui.interact(button, Id::new("error-ok"), Sense::click());
    let pressed = response.is_pointer_button_down_on();

    let painter = ui.painter();
    painter.rect_filled(button, 0.0, theme::rgb(0xf5f5f5));
    painter.rect_stroke(
        button,
        0.0,
        Stroke::new(1.0, theme::rgb(0x000000)),
        StrokeKind::Inside,
    );
    if pressed {
        painter.line_segment(
            [button.left_top(), button.right_top()],
            Stroke::new(1.0, theme::rgb(0x000000)),
        );
        painter.line_segment(
            [button.left_top(), button.left_bottom()],
            Stroke::new(1.0, theme::rgb(0x000000)),
        );
    } else {
        painter.line_segment(
            [button.right_top(), button.right_bottom()],
            Stroke::new(1.0, theme::rgb(0x000000)),
        );
        painter.line_segment(
            [button.left_bottom(), button.right_bottom()],
            Stroke::new(1.0, theme::rgb(0x000000)),
        );
    }
    let offset = if pressed { 1.0 } else { 0.0 };
    painter.text(
        button.center() + Vec2::new(offset, offset),
        Align2::CENTER_CENTER,
        "OK",
        FontId::proportional(11.0),
        theme::rgb(0x000000),
    );
    response.clicked()
}
