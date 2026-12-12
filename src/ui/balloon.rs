//! The "Your computer might be at risk" notification balloon.
//!
//! XP shows this tray balloon a few seconds after logon, when no antivirus is
//! registered. WineXP reproduces its timing, geometry, and dismissal so the
//! desktop reads as period-correct rather than as a generic toast.
//!
//! The drawing is deliberately staged — frame, tail, content, close button —
//! because each stage is separately verifiable against the original component,
//! and because the balloon must stay readable at every fade opacity.

use egui::{Align2, Color32, FontId, Id, Painter, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};

use crate::ui::assets::Assets;
use crate::ui::fonts;
use crate::ui::theme;

/// Seconds after logon before the balloon appears.
const APPEAR_AFTER: f64 = 3.0;
/// Fade-in completes here; between [`APPEAR_AFTER`] and this the balloon grows
/// from transparent to opaque.
const FADE_IN_UNTIL: f64 = 4.0;
/// Fade-out starts here.
const FADE_OUT_FROM: f64 = 18.0;
/// The balloon is gone after this many seconds.
const GONE_AFTER: f64 = 19.0;

/// Balloon caption.
const HEADER: &str = "Your computer might be at risk";
/// First body line.
const LINE_ONE: &str = "Antivirus software might not be installed";
/// Second body line, which is also the call to action.
const LINE_TWO: &str = "Click this balloon to fix this problem.";

/// Corner radius of the balloon body.
const CORNER_RADIUS: f32 = 7.0;
/// Distance from the header text to the icon and from the body text to the
/// right edge. The icon-plus-gap occupies the space in between.
const TEXT_LEFT: f32 = 10.0;
/// Right padding of the body text.
const TEXT_RIGHT: f32 = 6.0;
/// Side of the small warning icon.
const ICON_SIZE: f32 = 14.0;
/// Space between the warning icon and the header text.
const ICON_TEXT_GAP: f32 = 8.0;
/// Top padding above the header row.
const HEADER_TOP: f32 = 6.0;
/// Gap between the header row and the first body line.
const HEADER_GAP: f32 = 5.0;
/// Height of one body line.
const LINE_HEIGHT: f32 = 12.0;
/// Gap between the two body lines.
const LINE_GAP: f32 = 10.0;
/// Bottom padding of the balloon.
const BOTTOM_PAD: f32 = 10.0;
/// Distance from the screen's right edge to the balloon.
const SCREEN_RIGHT_INSET: f32 = 66.0;
/// Distance from the taskbar to the balloon's bottom edge.
const TASKBAR_INSET: f32 = 19.0;
/// Side of the close button's hit area.
const CLOSE_SIZE: f32 = 14.0;
/// Distance from the balloon's top-right corner to the close button.
const CLOSE_INSET: f32 = 4.0;
/// Length of each stroke in the close glyph's cross.
const CLOSE_ARM: f32 = 4.0;

/// Whether the balloon has been closed by the user this session.
#[derive(Default)]
pub struct BalloonState {
    /// Set once the close button is pressed; the balloon never returns.
    dismissed: bool,
}

/// Draws the balloon while its timing window is open.
///
/// # Returns
///
/// `true` on frames where the balloon was painted, which the shell uses to
/// keep the tray area re-rendering during the fade.
///
/// # Side effects
///
/// Sets [`BalloonState::dismissed`] when the close button is clicked.
pub fn render(
    ui: &mut egui::Ui,
    assets: &mut Assets,
    screen: Rect,
    elapsed: f64,
    state: &mut BalloonState,
) -> bool {
    if !is_visible(state, elapsed) {
        return false;
    }

    let opacity = opacity_at(elapsed);
    let rect = balloon_rect(ui, screen);
    let painter = ui.painter().with_clip_rect(screen);

    draw_frame(&painter, rect, opacity);
    draw_tail(&painter, rect, opacity);
    draw_content(&painter, assets, rect, opacity);
    draw_close_button(ui, &painter, rect, opacity, state);

    true
}

/// Whether the balloon belongs on screen at `elapsed` seconds after logon.
fn is_visible(state: &BalloonState, elapsed: f64) -> bool {
    if state.dismissed {
        return false;
    }
    (APPEAR_AFTER..=GONE_AFTER).contains(&elapsed)
}

/// Alpha multiplier for the balloon at `elapsed`, ramping in over one second
/// and out over the final second, exactly as the original animation does.
fn opacity_at(elapsed: f64) -> f32 {
    if elapsed < FADE_IN_UNTIL {
        return (elapsed - APPEAR_AFTER) as f32;
    }
    if elapsed > FADE_OUT_FROM {
        return (GONE_AFTER - elapsed) as f32;
    }
    1.0
}

/// Applies the balloon's fade to `color`.
fn fade(color: Color32, opacity: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(
        color.r(),
        color.g(),
        color.b(),
        (color.a() as f32 * opacity) as u8,
    )
}

/// Measures the balloon's content and returns its screen rectangle.
fn balloon_rect(ui: &egui::Ui, screen: Rect) -> Rect {
    let inner_width = content_width(ui);
    let width = inner_width + ICON_SIZE + ICON_TEXT_GAP + TEXT_LEFT + TEXT_RIGHT;
    let height =
        HEADER_TOP + ICON_SIZE + HEADER_GAP + LINE_HEIGHT + LINE_GAP + LINE_HEIGHT + BOTTOM_PAD;
    let body = Vec2::new(width, height);

    let right = screen.right() - SCREEN_RIGHT_INSET;
    let bottom = screen.bottom() - theme::FOOTER_H - TASKBAR_INSET;
    Rect::from_min_size(Pos2::new(right - body.x, bottom - body.y), body)
}

/// Width of the widest text row, so the body wraps around its content.
fn content_width(ui: &egui::Ui) -> f32 {
    let header = measure(ui, HEADER, fonts::bold(11.0));
    let line_one = measure(ui, LINE_ONE, body_font());
    let line_two = measure(ui, LINE_TWO, body_font());
    (header + ICON_SIZE + ICON_TEXT_GAP)
        .max(line_one)
        .max(line_two)
}

/// Width of `text` in `font`, without wrapping.
fn measure(ui: &egui::Ui, text: &str, font: FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), font, Color32::BLACK)
        .size()
        .x
}

/// The 11 px face used for the balloon's body text.
fn body_font() -> FontId {
    FontId::proportional(11.0)
}

/// Paints the cream body and its hairline border.
fn draw_frame(painter: &Painter, rect: Rect, opacity: f32) {
    painter.rect_filled(rect, CORNER_RADIUS, fade(theme::rgb(0xffffe1), opacity));
    painter.rect_stroke(
        rect,
        CORNER_RADIUS,
        Stroke::new(1.0, fade(Color32::BLACK, opacity)),
        StrokeKind::Inside,
    );
}

/// Paints the pointer triangle that anchors the balloon to the tray.
fn draw_tail(painter: &Painter, rect: Rect, opacity: f32) {
    let points = vec![
        Pos2::new(rect.right() - 2.0, rect.bottom() - 1.0),
        Pos2::new(rect.right() - 21.0, rect.bottom() + 17.0),
        Pos2::new(rect.right() - 2.0, rect.bottom() + 17.0),
    ];
    painter.add(egui::Shape::convex_polygon(
        points,
        fade(theme::rgb(0xffffe1), opacity),
        Stroke::new(1.0, fade(Color32::BLACK, opacity)),
    ));
}

/// Paints the warning icon and the three text rows.
fn draw_content(painter: &Painter, assets: &mut Assets, rect: Rect, opacity: f32) {
    let ink = fade(Color32::BLACK, opacity);
    let icon = Rect::from_min_size(
        Pos2::new(rect.left() + TEXT_LEFT, rect.top() + HEADER_TOP),
        Vec2::splat(ICON_SIZE),
    );
    assets.image(painter, "windowsIcons/229(16x16).png", icon);

    painter.text(
        Pos2::new(icon.right() + ICON_TEXT_GAP, icon.center().y),
        Align2::LEFT_CENTER,
        HEADER,
        fonts::bold(11.0),
        ink,
    );

    let first_line_top = rect.top() + HEADER_TOP + ICON_SIZE + HEADER_GAP;
    painter.text(
        Pos2::new(rect.left() + TEXT_LEFT, first_line_top),
        Align2::LEFT_TOP,
        LINE_ONE,
        body_font(),
        ink,
    );
    painter.text(
        Pos2::new(
            rect.left() + TEXT_LEFT,
            first_line_top + LINE_HEIGHT + LINE_GAP,
        ),
        Align2::LEFT_TOP,
        LINE_TWO,
        body_font(),
        ink,
    );
}

/// Paints the close button and records a click on it.
///
/// The hover highlight is intentionally not faded: XP draws it at full opacity
/// even while the balloon is still fading in.
fn draw_close_button(
    ui: &mut egui::Ui,
    painter: &Painter,
    rect: Rect,
    opacity: f32,
    state: &mut BalloonState,
) {
    let close = Rect::from_min_size(
        Pos2::new(
            rect.right() - CLOSE_SIZE - CLOSE_INSET,
            rect.top() + CLOSE_INSET,
        ),
        Vec2::splat(CLOSE_SIZE),
    );
    let response = ui.interact(close, Id::new("balloon-close"), Sense::click());
    if response.hovered() {
        painter.rect_filled(close, 3.0, theme::rgb(0xffa90c));
    }

    let center = close.center();
    let arm = CLOSE_ARM;
    let stroke = Stroke::new(2.0, fade(Color32::from_gray(170), opacity));
    painter.line_segment(
        [
            Pos2::new(center.x - arm, center.y - arm),
            Pos2::new(center.x + arm, center.y + arm),
        ],
        stroke,
    );
    painter.line_segment(
        [
            Pos2::new(center.x + arm, center.y - arm),
            Pos2::new(center.x - arm, center.y + arm),
        ],
        stroke,
    );

    if response.clicked() {
        state.dismissed = true;
    }
}
