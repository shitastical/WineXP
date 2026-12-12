//! XP "starting" screen with the three-block loader.
//!
//! Transcribed from `ducbao414/win32.run`'s `src/routes/xp/starting.svelte`.
//! The markup and CSS are copied verbatim into the constants below:
//!
//! ```html
//! <div class="absolute top-[50%] -translate-y-[50%] left-[50%] -translate-x-[50%]">
//!   <img src="/images/xp_loading_logo.jpg" width="400px">
//!   <div class="xp-loader"><div></div><div></div><div></div></div>
//! </div>
//! <div class="absolute left-8 bottom-8 text-base font-sans">
//!   <p>Copyright &copy; Microsoft Corporation</p>
//! </div>
//! <div class="absolute right-8 bottom-8">
//!   <img src="/images/xp_loading_mslogo.jpg" width="120px">
//! </div>
//! ```
//!
//! ```css
//! .xp-loader{width:150px;height:20px;border:2px solid #b2b2b2;border-radius:7px;
//!            margin:0 auto;margin-top:150px;padding:2px 1px;overflow:hidden;font-size:0}
//! .xp-loader div{width:9px;height:100%;display:inline-block;margin-right:2px;
//!            background:linear-gradient(to bottom,#2838c7 0%,#5979ef 17%,#869ef3 32%,
//!                                      #869ef3 45%,#5979ef 59%,#2838c7 100%);
//!            animation:loader 2s infinite linear}
//! @keyframes loader{0%{transform:translate(-30px)}100%{transform:translate(150px)}}
//! ```

use egui::{Align2, Color32, FontId, Pos2, Rect, Stroke, StrokeKind, Ui, Vec2};

use crate::ui::assets::Assets;
use crate::ui::theme;

/// `.xp-loader` is `150px` content width plus `2px` border + `1px` padding a side.
const LOADER_W: f32 = 156.0;

/// `20px` content height plus `2px` border + `2px` padding top and bottom.
const LOADER_H: f32 = 28.0;

/// `margin-top: 150px` — the gap between logo and loader.
const LOGO_GAP: f32 = 150.0;

/// Logo `<img width="400px">`.
const LOGO_W: f32 = 400.0;

/// Height assumed for the logo when its bitmap cannot be measured.
const LOGO_FALLBACK_H: f32 = 110.0;

/// MS logo `<img width="120px">` and the `left-8/bottom-8` insets (`8 * 4px`).
const MS_LOGO_W: f32 = 120.0;

/// Height assumed for the MS logo when its bitmap cannot be measured.
const MS_LOGO_FALLBACK_H: f32 = 25.0;

/// `bottom-8` / `left-8`: the 32 px inset for both corner items.
const INSET: f32 = 32.0;

/// Each `.xp-loader div`: `width:9px; margin-right:2px`.
const BLOCK_W: f32 = 9.0;

/// Horizontal distance between block origins (`width` plus `margin-right`).
const BLOCK_STEP: f32 = 11.0;

/// How long one full left-to-right sweep of the loader takes, in seconds.
const LOADER_PERIOD: f32 = 2.0;

/// The loader's travel, from `translate(-30px)` to `translate(150px)`.
const LOADER_TRAVEL: f32 = 180.0;

/// The loader block's vertical gradient, top to bottom.
const BLOCK_BG: [(f32, Color32); 6] = [
    (0.00, Color32::from_rgb(0x28, 0x38, 0xc7)),
    (0.17, Color32::from_rgb(0x59, 0x79, 0xef)),
    (0.32, Color32::from_rgb(0x86, 0x9e, 0xf3)),
    (0.45, Color32::from_rgb(0x86, 0x9e, 0xf3)),
    (0.59, Color32::from_rgb(0x59, 0x79, 0xef)),
    (1.00, Color32::from_rgb(0x28, 0x38, 0xc7)),
];

/// The loader's rounded frame colour.
const LOADER_BORDER: Color32 = Color32::from_rgb(0xb2, 0xb2, 0xb2);

/// Renders the starting screen; `elapsed` is seconds since the stage began.
///
/// The whole composition fades in over 0.6 s and the loader runs on its own
/// 2 s loop, so `elapsed` drives both the fade and the animation.
pub fn render(ui: &mut Ui, assets: &mut Assets, screen: Rect, elapsed: f32) {
    ui.painter().rect_filled(screen, 0.0, Color32::BLACK);

    let tint = fade_tint(elapsed);
    let logo = logo_rect(ui, assets, screen);
    let loader = loader_rect(screen, logo);

    assets.image_tinted(ui.painter(), "boot/xp_loading_logo.jpg", logo, tint);
    draw_loader_frame(ui, loader);
    draw_loader_blocks(ui, loader, elapsed);
    draw_copyright(ui, screen, tint);
    draw_ms_logo(ui, assets, screen, tint);
}

/// The white overlay used both for the fade-in and for the dimmed footer art.
///
/// Keeping one function means the logo, copyright, and MS mark can never fade
/// at different rates.
fn fade_tint(elapsed: f32) -> Color32 {
    let opacity = (elapsed / 0.6).clamp(0.0, 1.0);
    Color32::from_rgba_unmultiplied(255, 255, 255, (opacity * 255.0) as u8)
}

/// Measures an embedded bitmap, falling back to a nominal size when absent.
///
/// The starting screen must still lay out sensibly if an asset failed to
/// install, so a missing bitmap degrades to the CSS-declared dimensions.
fn image_size(assets: &mut Assets, ui: &Ui, key: &str, fallback: Vec2) -> Vec2 {
    assets.size(ui.ctx(), key).unwrap_or(fallback)
}

/// Scales `height` to `width` while preserving the bitmap's aspect ratio.
///
/// A zero-width bitmap (a failed decode) cannot supply a ratio, so the fallback
/// height keeps the layout intact.
fn scaled_height(size: Vec2, width: f32, fallback: f32) -> f32 {
    if size.x > 0.0 {
        width * size.y / size.x
    } else {
        fallback
    }
}

/// The logo and loader are one centred block, so the logo alone cannot be
/// positioned without knowing the loader's height.
///
/// Returns the logo's rectangle; the loader is derived from its bottom edge.
fn logo_rect(ui: &Ui, assets: &mut Assets, screen: Rect) -> Rect {
    let size = image_size(
        assets,
        ui,
        "boot/xp_loading_logo.jpg",
        Vec2::new(LOGO_W, LOGO_FALLBACK_H),
    );
    let height = scaled_height(size, LOGO_W, LOGO_FALLBACK_H);
    let group_height = height + LOGO_GAP + LOADER_H;
    let top = screen.center().y - group_height / 2.0;

    Rect::from_min_size(
        Pos2::new(screen.center().x - LOGO_W / 2.0, top),
        Vec2::new(LOGO_W, height),
    )
}

/// The loader frame sits `LOGO_GAP` below the logo and centred horizontally.
fn loader_rect(screen: Rect, logo: Rect) -> Rect {
    Rect::from_min_size(
        Pos2::new(screen.center().x - LOADER_W / 2.0, logo.bottom() + LOGO_GAP),
        Vec2::new(LOADER_W, LOADER_H),
    )
}

/// Draws the loader's rounded black well and its grey border.
fn draw_loader_frame(ui: &Ui, loader: Rect) {
    let painter = ui.painter();
    painter.rect_filled(loader, 7.0, Color32::BLACK);
    painter.rect_stroke(
        loader,
        7.0,
        Stroke::new(2.0, LOADER_BORDER),
        StrokeKind::Inside,
    );
}

/// Draws the three gradient blocks at their position for `elapsed`.
///
/// The source animates a single transform, so the blocks keep a constant
/// spacing and slide as a group; the clip rect reproduces `overflow:hidden`.
fn draw_loader_blocks(ui: &Ui, loader: Rect, elapsed: f32) {
    let content = Rect::from_min_size(
        Pos2::new(loader.left() + 3.0, loader.top() + 4.0),
        Vec2::new(150.0, 20.0),
    );
    let clip = ui.painter().with_clip_rect(loader.shrink(2.0));
    let progress = elapsed.rem_euclid(LOADER_PERIOD) / LOADER_PERIOD;
    let offset = -30.0 + progress * LOADER_TRAVEL;

    for index in 0..3 {
        let left = content.left() + offset + index as f32 * BLOCK_STEP;
        let block = Rect::from_min_size(
            Pos2::new(left, content.top()),
            Vec2::new(BLOCK_W, content.height()),
        );
        theme::gradient(&clip, block, &BLOCK_BG, true);
    }
}

/// Draws the copyright line in the bottom-left corner.
fn draw_copyright(ui: &Ui, screen: Rect, tint: Color32) {
    ui.painter().text(
        Pos2::new(screen.left() + INSET, screen.bottom() - INSET),
        Align2::LEFT_BOTTOM,
        "Copyright \u{00a9} Microsoft Corporation",
        FontId::proportional(16.0),
        tint,
    );
}

/// Draws the Microsoft logotype in the bottom-right corner.
fn draw_ms_logo(ui: &Ui, assets: &mut Assets, screen: Rect, tint: Color32) {
    let size = image_size(
        assets,
        ui,
        "boot/xp_loading_mslogo.jpg",
        Vec2::new(MS_LOGO_W, MS_LOGO_FALLBACK_H),
    );
    let height = scaled_height(size, MS_LOGO_W, MS_LOGO_FALLBACK_H);
    let rect = Rect::from_min_size(
        Pos2::new(
            screen.right() - INSET - MS_LOGO_W,
            screen.bottom() - INSET - height,
        ),
        Vec2::new(MS_LOGO_W, height),
    );
    assets.image_tinted(ui.painter(), "boot/xp_loading_mslogo.jpg", rect, tint);
}
