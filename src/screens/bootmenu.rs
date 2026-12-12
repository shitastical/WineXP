//! Boot-device menu, ported from Reborn XP (`xp.quenq.com`) `#bootloader`.
//!
//! Markup (landing HTML) and rules (`css/index.css`):
//!
//! ```html
//! <div id="bootloader" class="boot-screen"><p>Use the ↑ and ↓ keys to move the
//! selection.</p><p>Press ENTER to boot the selected OS, or ESC to restart.</p>
//! <p class="title">Please select an option:</p><ul id="boot-options-list">
//! <li data-action="start-xp">Start Windows XP</li>
//! <li data-action="install-xp">Reinstall Windows XP</li></ul>
//! <p id="countdown-text" class="title">Booting in <span id="timer-seconds">10</span>...</p></div>
//! ```
//!
//! ```css
//! #bootloader{background-color:#000}
//! .boot-screen{color:#ccc;font-family:vga8x14,monospace;padding:80px 60px;font-size:20px;line-height:1.6}
//! .boot-screen p{margin:0 0 1em}
//! .boot-screen .title{text-transform:uppercase;margin-top:1.5em;margin-bottom:.5em}
//! .boot-screen ul{list-style:none;padding:0;margin:0 0 0 40px}
//! .boot-screen li{padding:4px 8px;display:block;width:fit-content}
//! .boot-screen li.selected{background-color:#ccc;color:#000}
//! ```
//!
//! Two options, ↑/↓ to move (wrapping), ENTER to boot, ESC to restart, and a
//! 10→0 countdown that boots the highlighted option unless a key is pressed.

use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Ui, Vec2};

use crate::ui::fonts;

/// The boot menu entries, in order (index 0 boots normally).
pub const OPTIONS: &[&str] = &["Start WineXP", "Install or Repair WineXP"];

/// `.boot-screen { padding:80px 60px; font-size:20px; line-height:1.6 }`.
const PAD: Vec2 = Vec2::new(60.0, 80.0);

/// Body font size in points, from the source's `font-size:20px`.
const FONT_PX: f32 = 20.0;

/// One text line's height, from `line-height:1.6`.
const LINE_H: f32 = FONT_PX * 1.6;

/// `p { margin:0 0 1em }` — the gap after each instruction paragraph.
const PARA_GAP: f32 = FONT_PX;

/// `.title { margin-top:1.5em }` — space above a section heading.
const TITLE_TOP: f32 = FONT_PX * 1.5;

/// `.title { margin-bottom:.5em }` — space below a section heading.
const TITLE_BOTTOM: f32 = FONT_PX * 0.5;

/// `ul { margin-left:40px }` — the option list's left indent.
const LIST_INDENT: f32 = 40.0;

/// `li { padding:4px 8px }` — padding around each option's label.
const ITEM_PAD: Vec2 = Vec2::new(8.0, 4.0);

/// The boot screens' body text colour, `#ccc`.
const TEXT: Color32 = Color32::from_rgb(0xcc, 0xcc, 0xcc);

/// The inverse-video background of the selected option (`li.selected`).
const HIGHLIGHT: Color32 = Color32::from_rgb(0xcc, 0xcc, 0xcc);

/// Renders the menu with `current` highlighted in inverse video.
///
/// `countdown` is the seconds remaining, or `None` once a key has stopped it.
/// Drawing is split into one function per block, so the reading order matches
/// the source markup: instructions, title, options, countdown.
pub fn render(ui: &Ui, screen: Rect, current: usize, countdown: Option<u32>) {
    let painter = ui.painter();
    painter.rect_filled(screen, 0.0, Color32::BLACK);

    let font = fonts::vga(FONT_PX);
    let left = screen.left() + PAD.x;
    let mut y = screen.top() + PAD.y;

    y = draw_instructions(painter, &font, left, y);
    y = draw_title(painter, &font, left, y);
    y = draw_options(painter, &font, left, y, current);
    draw_countdown(painter, &font, left, y, countdown);
}

/// Draws the two navigation hints and returns the next baseline.
///
/// Exists so the instructions stay a flat loop instead of pushing the caller
/// four indentation levels down.
fn draw_instructions(painter: &Painter, font: &FontId, left: f32, top: f32) -> f32 {
    let lines = [
        "Use the \u{2191} and \u{2193} keys to move the selection.",
        "Press ENTER to boot the selected OS, or ESC to restart.",
    ];

    let mut y = top;
    for line in lines {
        painter.text(
            Pos2::new(left, y),
            Align2::LEFT_TOP,
            line,
            font.clone(),
            TEXT,
        );
        y += LINE_H + PARA_GAP;
    }
    y
}

/// Draws the upper-case "please select an option" heading.
///
/// The heading owns its own top and bottom margins, so returning the next
/// baseline keeps the caller free of layout arithmetic.
fn draw_title(painter: &Painter, font: &FontId, left: f32, top: f32) -> f32 {
    let y = top + TITLE_TOP;
    painter.text(
        Pos2::new(left, y),
        Align2::LEFT_TOP,
        "PLEASE SELECT AN OPTION:",
        font.clone(),
        TEXT,
    );
    y + LINE_H + TITLE_BOTTOM
}

/// Draws every boot option and returns the baseline after the last one.
///
/// The row height is computed once here because the selection background and
/// the following countdown must agree on it.
fn draw_options(painter: &Painter, font: &FontId, left: f32, top: f32, current: usize) -> f32 {
    let row_height = LINE_H + ITEM_PAD.y * 2.0;

    let mut y = top;
    for (index, option) in OPTIONS.iter().enumerate() {
        draw_option(painter, font, left, y, option, index == current);
        y += row_height;
    }
    y
}

/// Draws one option, inverting its colours when it is the selected row.
///
/// The inverse-video rectangle is sized to the label plus its padding, which is
/// the source's `li { width:fit-content }` behaviour.
fn draw_option(
    painter: &Painter,
    font: &FontId,
    left: f32,
    top: f32,
    option: &str,
    highlighted: bool,
) {
    let item_left = left + LIST_INDENT;
    let width = painter
        .layout_no_wrap(option.to_owned(), font.clone(), Color32::BLACK)
        .size()
        .x
        + ITEM_PAD.x * 2.0;
    let row = Rect::from_min_size(
        Pos2::new(item_left, top - ITEM_PAD.y),
        Vec2::new(width, LINE_H + ITEM_PAD.y * 2.0),
    );

    let (background, label) = if highlighted {
        (Some(HIGHLIGHT), Color32::BLACK)
    } else {
        (None, TEXT)
    };

    if let Some(fill) = background {
        painter.rect_filled(row, 0.0, fill);
    }
    painter.text(
        Pos2::new(item_left + ITEM_PAD.x, top),
        Align2::LEFT_TOP,
        option,
        font.clone(),
        label,
    );
}

/// Draws the "booting in N..." line while the countdown is still running.
///
/// `None` means a key has stopped the timer, and XP hides the line entirely
/// rather than freezing it.
fn draw_countdown(painter: &Painter, font: &FontId, left: f32, top: f32, countdown: Option<u32>) {
    let Some(seconds) = countdown else {
        return;
    };

    painter.text(
        Pos2::new(left, top + TITLE_TOP),
        Align2::LEFT_TOP,
        format!("BOOTING IN {seconds}..."),
        font.clone(),
        TEXT,
    );
}
