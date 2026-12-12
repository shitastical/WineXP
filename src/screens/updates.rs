//! The `scene_updatescreen_xp` scene, ported from Reborn XP (`xp.quenq.com`).
//!
//! Markup (landing HTML) and rules (`css/scenes.css`):
//!
//! ```html
//! <scene_updatescreen_xp><div class="updatetop"></div><div class="updatemid">
//!   <div class="update-content"><img src="res/ui/logonlogo.png">
//!   <h1 id="update-xp-text">Installing Windows Updates... 0%</h1>
//!   <p>Do not turn off or unplug your computer.</p></div>
//! </div><div class="updatebtm"></div></scene_updatescreen_xp>
//! ```
//!
//! `scene_updatescreen_xp { grid-template-rows:80px auto 96px }`, page colour
//! `#5a7edc`, bands `#00309c` with 2 px `linear-gradient` rules, and a
//! `radial-gradient(circle at 10% 10%, #94b4ef 0, … 25%)` over the middle cell.
//!
//! The OOBE wizard reuses this scene for its final step, swapping the heading
//! for `Installing system files... N%` / `Copying additional files... N%`.

use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Ui, Vec2};

use crate::ui::assets::Assets;
use crate::ui::theme;

/// The scene's page colour `#5a7edc`.
const PAGE: Color32 = theme::rgb(0x5a7edc);

/// `#00309c` top/bottom bands.
const BAND: Color32 = theme::rgb(0x00309c);

/// `grid-template-rows: 80px auto 96px`.
const TOP_H: f32 = 80.0;

/// Height of the bottom band, from the same grid template.
const BOTTOM_H: f32 = 96.0;

/// The radial highlight's tint `#94b4ef`.
const GLOW: u32 = 0x94b4ef;

/// Width of the logo above the heading.
const LOGO_W: f32 = 137.0;

/// Height of the logo above the heading.
const LOGO_H: f32 = 86.0;

/// Renders the updates scene with `text` as the `#update-xp-text` heading.
pub fn render(ui: &Ui, assets: &mut Assets, screen: Rect, text: &str) {
    let painter = ui.painter();
    painter.rect_filled(screen, 0.0, PAGE);

    let middle = middle_rect(screen);
    draw_glow(painter, middle);
    draw_bands(painter, screen);
    draw_content(painter, assets, middle, screen, text);
}

/// The middle grid cell that holds the logo and heading.
///
/// The bands are laid out from the screen edges, so this rect is derived rather
/// than stored; both the glow and the content must agree on it.
fn middle_rect(screen: Rect) -> Rect {
    Rect::from_min_max(
        Pos2::new(screen.left(), screen.top() + TOP_H),
        Pos2::new(screen.right(), screen.bottom() - BOTTOM_H),
    )
}

/// Paints the 40-step radial highlight anchored at the middle cell's 10%/10%.
///
/// `radial-gradient(circle at 10% 10%, #94b4efff 0, #94b4ef00 25%)` is drawn as
/// concentric circles because egui has no native radial shader.
fn draw_glow(painter: &Painter, middle: Rect) {
    let origin = Pos2::new(
        middle.left() + middle.width() * 0.1,
        middle.top() + middle.height() * 0.1,
    );
    let radius = middle.width().max(middle.height()) * 0.25;

    for step in (1..=40).rev() {
        let t = step as f32 / 40.0;
        painter.circle_filled(
            origin,
            radius * t,
            theme::rgba(GLOW, ((1.0 - t) * 110.0) as u8),
        );
    }
}

/// Draws the two dark bands and their 2 px inner gradient rules.
///
/// The rules are painted after the bands so they sit on the inner edges, which
/// is the source's `border-image` behaviour.
fn draw_bands(painter: &Painter, screen: Rect) {
    let top = Rect::from_min_size(screen.min, Vec2::new(screen.width(), TOP_H));
    let bottom = Rect::from_min_size(
        Pos2::new(screen.left(), screen.bottom() - BOTTOM_H),
        Vec2::new(screen.width(), BOTTOM_H),
    );
    painter.rect_filled(top, 0.0, BAND);
    painter.rect_filled(bottom, 0.0, BAND);

    rule(
        painter,
        Rect::from_min_size(
            Pos2::new(top.left(), top.bottom() - 2.0),
            Vec2::new(top.width(), 2.0),
        ),
        &[0x5076d4, 0xc7ddff, 0xc7ddff, 0x5076d4],
    );
    rule(
        painter,
        Rect::from_min_size(
            Pos2::new(bottom.left(), bottom.top()),
            Vec2::new(bottom.width(), 2.0),
        ),
        &[0x003399, 0xf49439, 0xf49439, 0x003399],
    );
}

/// Draws the centred column: logo, heading, and the "do not turn off" note.
///
/// The column is vertically centred as a block, so its total height is summed
/// up front instead of being accumulated while painting.
fn draw_content(painter: &Painter, assets: &mut Assets, middle: Rect, screen: Rect, text: &str) {
    let logo = Vec2::new(LOGO_W, LOGO_H);
    let block_height = logo.y + 25.0 + 38.0 + 10.0 + 22.0;
    let mut y = middle.top() + (middle.height() - block_height) / 2.0;

    assets.image_fit(
        painter,
        "oobe/logonlogo.png",
        Rect::from_min_size(Pos2::new(screen.center().x - logo.x / 2.0, y), logo),
    );

    y += logo.y + 25.0;
    painter.text(
        Pos2::new(screen.center().x, y),
        Align2::CENTER_TOP,
        text,
        FontId::proportional(24.0),
        Color32::WHITE,
    );

    y += 48.0;
    painter.text(
        Pos2::new(screen.center().x, y),
        Align2::CENTER_TOP,
        "Do not turn off or unplug your computer.",
        FontId::proportional(18.0),
        Color32::WHITE,
    );
}

/// `linear-gradient(to right, …)` approximated with evenly spaced stops.
///
/// egui paints only linear RGB ramps, so a multi-stop CSS gradient is emulated
/// with one solid slice per stop.
fn rule(painter: &Painter, rect: Rect, colors: &[u32]) {
    let step = rect.width() / colors.len() as f32;

    for (index, hex) in colors.iter().enumerate() {
        painter.rect_filled(
            Rect::from_min_size(
                Pos2::new(rect.left() + index as f32 * step, rect.top()),
                Vec2::new(step, rect.height()),
            ),
            0.0,
            theme::rgb(*hex),
        );
    }
}
