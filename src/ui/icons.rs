//! Desktop icons and the drag-selection rectangle.
//!
//! This is the leftmost layer of the desktop: a vertical column of shortcuts
//! with wrapped captions, transcribed from `WinXP/Icons`. It owns no selection
//! state — it reports what the pointer did and the shell decides what that
//! means — which keeps it usable by the desktop, Explorer, and any future
//! icon-grid view.
//!
//! Layout constants mirror the original stylesheet, so they are named rather
//! than inlined: changing one moves every icon on the desktop.

use std::sync::Arc;

use egui::{Color32, FontId, Galley, Id, Pos2, Rect, Sense, Vec2};

use crate::apps::AppKind;
use crate::ui::assets::Assets;
use crate::ui::theme;

/// One shortcut on the desktop.
pub struct DesktopIcon {
    /// Which application a double-click launches.
    pub kind: AppKind,
    /// Asset key of the 30 px icon, relative to `assets/`.
    pub icon: &'static str,
    /// Caption drawn under the icon, wrapped to the icon width.
    pub title: &'static str,
    /// Whether this icon is part of the current selection.
    pub focused: bool,
}

/// A per-icon interaction, reported to the shell for interpretation.
pub enum IconEvent {
    /// The icon was pressed once; the shell decides whether to select it.
    Down(usize),
    /// The icon was double-clicked; the shell launches `kind`.
    DoubleClick(usize),
}

/// Icon column geometry, in the same units as the original stylesheet.
const ICON_W: f32 = 70.0;
/// Left margin of the icon column.
const MARGIN_X: f32 = 40.0;
/// Top margin of the first icon.
const MARGIN_Y: f32 = 40.0;
/// Vertical space between two icons.
const GAP: f32 = 30.0;
/// Drawn size of the icon bitmap.
const IMAGE_SIZE: f32 = 30.0;
/// Space between the bitmap and its caption.
const CAPTION_GAP: f32 = 5.0;
/// Extra height added to the caption box for the focused background.
const CAPTION_PAD: f32 = 2.0;
/// Caption font size.
const CAPTION_SIZE: f32 = 10.0;
/// Horizontal inset of the focused caption background.
const CAPTION_INSET: f32 = 3.0;
/// Total horizontal caption padding (3 px each side).
const CAPTION_PADDING: f32 = 6.0;

/// Where the parts of one icon sit, computed once so interaction and painting
/// cannot disagree about the hit area.
struct IconLayout {
    /// Full clickable cell, including the caption.
    item: Rect,
    /// The bitmap.
    image: Rect,
    /// The caption box.
    text: Rect,
    /// The caption, already wrapped to the icon width.
    galley: Arc<Galley>,
}

/// Draws the icon column and reports the rectangles and the interaction.
///
/// # Arguments
///
/// * `display_focus` - false while the desktop itself is not focused, which
///   hides the selection highlight without clearing the selection.
///
/// # Returns
///
/// One rectangle per icon, in draw order (the shell uses them for marquee
/// selection), plus the interaction that happened this frame, if any.
pub fn render(
    ui: &mut egui::Ui,
    assets: &mut Assets,
    icons: &[DesktopIcon],
    display_focus: bool,
) -> (Vec<Rect>, Option<IconEvent>) {
    let mut rects = Vec::with_capacity(icons.len());
    let mut event = None;
    let mut top = MARGIN_Y;

    for (index, icon) in icons.iter().enumerate() {
        let layout = layout_icon(ui, icon, top);
        if let Some(hit) = interact_icon(ui, index, layout.item) {
            event = Some(hit);
        }
        draw_icon(ui, assets, icon, &layout, icon.focused && display_focus);
        rects.push(layout.item);
        top = layout.item.bottom() + GAP;
    }

    (rects, event)
}

/// Measures one icon cell at `top`, wrapping its caption to the column width.
fn layout_icon(ui: &egui::Ui, icon: &DesktopIcon, top: f32) -> IconLayout {
    let font = FontId::proportional(CAPTION_SIZE);
    let galley = ui.painter().layout(
        icon.title.to_owned(),
        font,
        Color32::WHITE,
        ICON_W - CAPTION_PADDING,
    );
    let text_height = galley.size().y;
    let item_height = IMAGE_SIZE + CAPTION_GAP + text_height + CAPTION_PAD;

    let item = Rect::from_min_size(Pos2::new(MARGIN_X, top), Vec2::new(ICON_W, item_height));
    let image = Rect::from_min_size(
        Pos2::new(MARGIN_X + (ICON_W - IMAGE_SIZE) / 2.0, top),
        Vec2::splat(IMAGE_SIZE),
    );
    let text = Rect::from_min_size(
        Pos2::new(item.left(), image.bottom() + CAPTION_GAP),
        Vec2::new(ICON_W, text_height),
    );

    IconLayout {
        item,
        image,
        text,
        galley,
    }
}

/// Turns a pointer hit on one icon into an [`IconEvent`].
///
/// Double-click wins over the single click that precedes it: egui reports both
/// on the same frame, and the shell would otherwise select and launch.
fn interact_icon(ui: &mut egui::Ui, index: usize, item: Rect) -> Option<IconEvent> {
    let response = ui.interact(item, Id::new(("desktop-icon", index)), Sense::click());
    if response.double_clicked() {
        return Some(IconEvent::DoubleClick(index));
    }
    if response.clicked() {
        return Some(IconEvent::Down(index));
    }
    None
}

/// Paints one icon bitmap and its caption.
fn draw_icon(
    ui: &egui::Ui,
    assets: &mut Assets,
    icon: &DesktopIcon,
    layout: &IconLayout,
    focused: bool,
) {
    if focused {
        // XP washes the selected icon blue instead of drawing a selection frame.
        let tint = Color32::from_rgba_unmultiplied(120, 120, 200, 255);
        assets.image_tinted(ui.painter(), icon.icon, layout.image, tint);
    } else {
        assets.image_fit(ui.painter(), icon.icon, layout.image);
    }
    draw_caption(ui, layout, focused);
}

/// Paints the wrapped caption, with its blue highlight when selected.
fn draw_caption(ui: &egui::Ui, layout: &IconLayout, focused: bool) {
    let painter = ui.painter();
    if focused {
        let background = Rect::from_min_size(
            Pos2::new(layout.text.left() + CAPTION_INSET, layout.text.top()),
            Vec2::new(
                layout.text.width() - CAPTION_INSET * 2.0,
                layout.text.height() + CAPTION_PAD,
            ),
        );
        painter.rect_filled(background, 0.0, theme::ICON_TEXT_SELECTED);
    }
    let origin = Pos2::new(
        layout.text.center().x - layout.galley.size().x / 2.0,
        layout.text.top(),
    );
    painter.galley(origin, layout.galley.clone(), Color32::WHITE);
}

/// Paints the dotted marquee the desktop draws while dragging.
///
/// The marquee is not a real selection rectangle: the shell receives the two
/// corners and does the hit testing, so this stays purely visual.
pub fn dashed_box(ui: &egui::Ui, start: Pos2, current: Pos2) {
    let rect = Rect::from_two_pos(start, current);
    let stroke = egui::Stroke::new(1.0, Color32::from_gray(128));
    let painter = ui.painter();

    dashed_horizontal(painter, rect.left(), rect.right(), rect.top(), stroke);
    dashed_horizontal(painter, rect.left(), rect.right(), rect.bottom(), stroke);
    dashed_vertical(painter, rect.left(), rect.top(), rect.bottom(), stroke);
    dashed_vertical(painter, rect.right(), rect.top(), rect.bottom(), stroke);
}

/// Paints a 1 px dotted line along one horizontal edge of the marquee.
fn dashed_horizontal(
    painter: &egui::Painter,
    from_x: f32,
    to_x: f32,
    y: f32,
    stroke: egui::Stroke,
) {
    let mut x = from_x;
    while x < to_x {
        let end = (x + DASH_ON).min(to_x);
        painter.line_segment([Pos2::new(x, y), Pos2::new(end, y)], stroke);
        x += DASH_PERIOD;
    }
}

/// Paints a 1 px dotted line along one vertical edge of the marquee.
fn dashed_vertical(painter: &egui::Painter, x: f32, from_y: f32, to_y: f32, stroke: egui::Stroke) {
    let mut y = from_y;
    while y < to_y {
        let end = (y + DASH_ON).min(to_y);
        painter.line_segment([Pos2::new(x, y), Pos2::new(x, end)], stroke);
        y += DASH_PERIOD;
    }
}

/// Length of one dash in the marquee outline.
const DASH_ON: f32 = 2.0;
/// Distance between the starts of two dashes.
const DASH_PERIOD: f32 = 4.0;
