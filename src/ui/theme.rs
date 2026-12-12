//! Windows XP palette, metrics and painting primitives.
//!
//! This module is the single source of truth for XP's visual language: every
//! colour and gradient below is transcribed from the original desktop's
//! styled-components CSS, so the Rust rendering and the reference rendering
//! agree pixel for pixel. Nothing here decides layout or owns state — the
//! exporters just paint into a rectangle they are given.
//!
//! The gradient tables are deliberately dense. XP's Luna theme uses long,
//! hand-tuned multi-stop gradients rather than clean two-colour ramps, and
//! collapsing them produces visibly flat title bars. Do not "simplify" them.

use egui::epaint::Mesh;
use egui::{Color32, FontId, Painter, Pos2, Rect, Shape, Stroke};

// ---- colour constructors ------------------------------------------------------

/// Converts a `0xRRGGBB` literal into an opaque [`Color32`].
///
/// A `const fn` so palette tables below stay compile-time constants instead of
/// being rebuilt on every frame. Alpha is always `255`.
pub const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb(
        (hex >> 16) as u8,
        ((hex >> 8) & 0xff) as u8,
        (hex & 0xff) as u8,
    )
}

/// Converts a `0xRRGGBB` literal plus an alpha byte into a [`Color32`].
///
/// Uses premultiplied alpha because that is what egui's mesh vertices expect;
/// passing straight alpha would make translucent overlays glow.
pub const fn rgba(hex: u32, a: u8) -> Color32 {
    Color32::from_rgba_premultiplied(
        (hex >> 16) as u8,
        ((hex >> 8) & 0xff) as u8,
        (hex & 0xff) as u8,
        a,
    )
}

// ---- metrics (CSS pixels in the original) -------------------------------------

/// Height of a standard XP title bar, in logical pixels.
pub const TITLEBAR_H: f32 = 28.0;

/// Height of the header band used by wizards and property sheets.
pub const HEADER_H: f32 = 25.0;

/// Height of the footer band that carries Back/Next/Cancel.
pub const FOOTER_H: f32 = 30.0;

/// Edge length of the square caption buttons (minimise/maximise/close).
pub const BUTTON_SIZE: f32 = 22.0;

// ---- core colours -------------------------------------------------------------

/// Title-bar fill for the focused window (Luna blue, mid-gradient).
pub const WINDOW_FOCUS_BG: Color32 = rgb(0x0831d9);

/// Title-bar fill for unfocused windows, the desaturated variant.
pub const WINDOW_BLUR_BG: Color32 = rgb(0x6582f5);

/// Text colour for a selected desktop icon.
pub const ICON_TEXT_SELECTED: Color32 = rgb(0x0b61ff);

/// Dark navy used for headings on the beige XP panel background.
pub const XP_PANEL_TEXT: Color32 = rgb(0x0c327d);

/// Selected-row fill inside an XP drop-down or menu.
pub const MENU_HIGHLIGHT: Color32 = rgb(0x2f71cd);

/// Hover fill for a menu row whose submenu is open.
pub const MENU_HIGHLIGHT_BLUE: Color32 = rgb(0x1b65cc);

/// Active (pressed or current) entry in a drop-down list.
pub const DROPDOWN_ACTIVE: Color32 = rgb(0x1660e8);

/// Warm highlight XP uses for hovered menu items and focused buttons.
pub const DROPDOWN_HOVER: Color32 = rgb(0xe99f17);

// ---- dialog chrome ------------------------------------------------------------

/// Applies the XP property-page look to a child `Ui`.
///
/// Property sheets (Display, System, Internet Options) are light-themed panels
/// with an 11px UI font, unlike the darker desktop chrome, and they are hosted
/// inside a window that may already be dark. This overrides only the style of
/// the passed `Ui` and its descendants, so the desktop and any embedded browser
/// content keep their own appearance.
///
/// # Arguments
///
/// * `ui` - the property page root; its style is replaced, not merged.
///
/// # Side effects
///
/// Mutates `ui`'s style for the remainder of the frame.
pub fn dialog_style(ui: &mut egui::Ui) {
    let style = ui.style_mut();
    style.visuals = egui::Visuals::light();
    style.override_font_id = Some(FontId::proportional(11.0));
    style.spacing.item_spacing = egui::Vec2::new(8.0, 6.0);
    style.spacing.button_padding = egui::Vec2::new(8.0, 4.0);
    style.visuals.panel_fill = rgb(0xece9d8);
    style.visuals.window_fill = rgb(0xece9d8);
    style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, rgb(0xd0d0bf));
    style.visuals.widgets.inactive.bg_fill = rgb(0xf7f7f4);
    style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, rgb(0x7f9db9));
    style.visuals.widgets.hovered.bg_fill = rgb(0xfdf5e8);
    style.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, rgb(0xe99f17));
    style.visuals.selection.bg_fill = rgb(0x316ac5);
    style.visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
}

/// Cycles the selected property-page tab with Ctrl+Tab / Ctrl+Shift+Tab.
///
/// Exists because the tabs are custom-painted, so egui's focus ring will not
/// move between them on its own. The keystroke is *consumed* so the same press
/// cannot also insert a tab character into a text field on the page.
///
/// # Arguments
///
/// * `selected` - index of the current tab; updated in place and wrapped.
/// * `count` - number of tabs; a count of zero is a no-op.
///
/// # Side effects
///
/// Consumes the Tab key from this frame's input when Ctrl is held.
pub fn dialog_tab_navigation(ui: &egui::Ui, selected: &mut usize, count: usize) {
    if count == 0 {
        return;
    }
    let modifiers = ui.input(|i| i.modifiers);
    if !modifiers.ctrl {
        return;
    }
    if !ui.input_mut(|i| i.consume_key(modifiers, egui::Key::Tab)) {
        return;
    }
    if modifiers.shift {
        *selected = (*selected + count - 1) % count;
        return;
    }
    *selected = (*selected + 1) % count;
}

/// Draws a Luna dialog button and returns its interaction response.
///
/// The button is painted by hand rather than through `egui::Button` so it
/// matches XP's 75x23 metric, three-pixel corner radius and orange hover ramp.
/// Interaction, focus and disabled handling still come from egui's response, so
/// keyboard focus rings and click semantics stay consistent with the rest of the
/// shell.
///
/// # Arguments
///
/// * `label` - caption; drawn centred, never truncated.
/// * `enabled` - when false the button is greyed and cannot be activated.
///
/// # Returns
///
/// The [`egui::Response`] for the allocated area, for callers that need
/// `.clicked()`.
///
/// # Side effects
///
/// Paints into `ui`'s painter and allocates layout space.
pub fn dialog_button(ui: &mut egui::Ui, label: &str, enabled: bool) -> egui::Response {
    let (rect, response) = allocate_dialog_button(ui, enabled);
    let active = enabled && response.hovered();
    let pressed = enabled && response.is_pointer_button_down_on();
    let colors = dialog_button_colors(enabled, active, pressed);

    paint_dialog_button_body(ui.painter(), rect, &colors);
    paint_dialog_button_label(ui.painter(), rect, label, &colors);
    if enabled && response.has_focus() {
        focus_rect(ui.painter(), rect.shrink(4.0));
    }
    response
}

/// Allocates the fixed-size clickable area of a dialog button.
///
/// Split out so [`dialog_button`] reads as painting steps only, and so the
/// exact XP button metric lives in one place.
fn allocate_dialog_button(ui: &mut egui::Ui, enabled: bool) -> (Rect, egui::Response) {
    let size = egui::Vec2::new(75.0, 23.0);
    ui.add_enabled_ui(enabled, |ui| {
        ui.allocate_exact_size(size, egui::Sense::click())
    })
    .inner
}

/// The five paint colours of a dialog button in its current interaction state.
struct DialogButtonColors {
    /// Top of the vertical body gradient.
    fill_top: Color32,
    /// Bottom of the vertical body gradient.
    fill_bottom: Color32,
    /// One-pixel outer border.
    border: Color32,
    /// Caption colour.
    text: Color32,
}

/// Resolves the button's palette for a given interaction state.
///
/// Kept as a pure function so the state machine (enabled / hovered / pressed)
/// is readable and testable without a painter.
fn dialog_button_colors(enabled: bool, active: bool, pressed: bool) -> DialogButtonColors {
    let fill_top = if pressed {
        rgb(0xdedfd7)
    } else {
        rgb(0xf7f7f4)
    };
    let fill_bottom = if active { rgb(0xf6cf9c) } else { rgb(0xdedfd7) };
    DialogButtonColors {
        fill_top,
        fill_bottom,
        border: if enabled {
            rgb(0x003c74)
        } else {
            rgb(0x9a9a90)
        },
        text: if enabled {
            Color32::BLACK
        } else {
            Color32::from_gray(150)
        },
    }
}

/// Paints the gradient body and outer border of a dialog button.
fn paint_dialog_button_body(painter: &Painter, rect: Rect, colors: &DialogButtonColors) {
    vgrad(
        painter,
        rect.shrink(1.0),
        colors.fill_top,
        colors.fill_bottom,
    );
    painter.rect_stroke(
        rect,
        3.0,
        Stroke::new(1.0, colors.border),
        egui::StrokeKind::Inside,
    );
}

/// Paints the centred caption of a dialog button.
fn paint_dialog_button_label(
    painter: &Painter,
    rect: Rect,
    label: &str,
    colors: &DialogButtonColors,
) {
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        FontId::proportional(11.0),
        colors.text,
    );
}

/// Draws a wrapped Luna tab strip and reports the selected tab.
///
/// Exists because XP property sheets use their own tab look — a raised white
/// body with an orange accent bar — which `egui` does not provide. Selection is
/// committed in place, and keyboard movement is handled before the tab is
/// painted so a keypress and the resulting highlight land in the same frame.
///
/// # Arguments
///
/// * `labels` - tab captions in display order.
/// * `selected` - index of the active tab; updated on click and on arrow keys.
///
/// # Side effects
///
/// Allocates layout space and paints into `ui`.
pub fn dialog_tabs(ui: &mut egui::Ui, labels: &[&str], selected: &mut usize) {
    let font = FontId::proportional(11.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::new(1.0, 0.0);
        for (index, label) in labels.iter().enumerate() {
            draw_single_tab(ui, label, index, labels.len(), selected, &font);
        }
    });
    ui.add_space(8.0);
}

/// Draws one tab, applying click and keyboard selection to `selected`.
///
/// Split from [`dialog_tabs`] so the strip itself stays a single loop over
/// labels, and each tab's interaction lives at one indentation level.
fn draw_single_tab(
    ui: &mut egui::Ui,
    label: &str,
    index: usize,
    count: usize,
    selected: &mut usize,
    font: &FontId,
) {
    let width = tab_label_width(ui.painter(), label, font);
    let size = egui::Vec2::new(width, 23.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());

    if response.clicked() {
        *selected = index;
        response.request_focus();
    }
    if response.has_focus() {
        move_selection_with_arrows(ui, count, selected);
    }

    // Selection may have changed above; read it after, so the highlight is
    // correct in the frame the keystroke was handled.
    let active = *selected == index;
    paint_tab(ui.painter(), rect, active, label, font);
    if response.has_focus() {
        focus_rect(ui.painter(), rect.shrink(4.0));
    }
}

/// Measures a tab's width: its label plus XP's 18px horizontal padding.
fn tab_label_width(painter: &Painter, label: &str, font: &FontId) -> f32 {
    painter
        .layout_no_wrap(label.to_owned(), font.clone(), Color32::BLACK)
        .size()
        .x
        + 18.0
}

/// Moves the selected tab by one on Left/Right when the strip has focus.
///
/// The arrows are consumed so they cannot also scroll a list on the page.
fn move_selection_with_arrows(ui: &egui::Ui, count: usize, selected: &mut usize) {
    let direction = ui.input_mut(|input| {
        if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight) {
            return 1;
        }
        if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft) {
            return -1;
        }
        0
    });
    if direction == 0 {
        return;
    }
    *selected = (*selected as isize + direction).rem_euclid(count as isize) as usize;
}

/// Paints one tab body, accent bar and caption.
///
/// Inactive tabs are dropped two pixels to sit behind the selected one, which
/// is how XP reads as a physical file-folder strip.
fn paint_tab(painter: &Painter, rect: Rect, active: bool, label: &str, font: &FontId) {
    let body = if active {
        rect
    } else {
        Rect::from_min_max(rect.min + egui::Vec2::new(0.0, 2.0), rect.max)
    };
    let (top, bottom) = if active {
        (Color32::WHITE, Color32::WHITE)
    } else {
        (rgb(0xecece0), rgb(0xd6d5cb))
    };
    vgrad(painter, body, top, bottom);
    painter.rect_stroke(
        body,
        2.0,
        Stroke::new(1.0, rgb(0x919b9c)),
        egui::StrokeKind::Inside,
    );
    if active {
        paint_tab_accent(painter, body);
    }
    painter.text(
        body.center(),
        egui::Align2::CENTER_CENTER,
        label,
        font.clone(),
        Color32::BLACK,
    );
}

/// Paints the 2px orange accent along the top edge of the selected tab.
fn paint_tab_accent(painter: &Painter, body: Rect) {
    let min = body.min + egui::Vec2::new(2.0, 1.0);
    let size = egui::Vec2::new(body.width() - 4.0, 2.0);
    painter.rect_filled(Rect::from_min_size(min, size), 0.0, rgb(0xffc73c));
}

/// Draws the dotted focus cue XP puts inside a focused button or tab.
///
/// Exists because egui's own focus ring is a solid outline, which is wrong for
/// XP; the cue is a one-pixel dotted rectangle drawn just inside the control.
///
/// # Arguments
///
/// * `rect` - the control's inner rectangle to trace.
///
/// # Side effects
///
/// Paints short line segments along all four edges.
fn focus_rect(painter: &Painter, rect: Rect) {
    let corners = [
        (rect.left_top(), rect.right_top()),
        (rect.right_top(), rect.right_bottom()),
        (rect.right_bottom(), rect.left_bottom()),
        (rect.left_bottom(), rect.left_top()),
    ];
    for (start, end) in corners {
        dotted_edge(painter, start, end);
    }
}

/// Paints a dotted run from `start` to `end`, one pixel on, one pixel off.
fn dotted_edge(painter: &Painter, start: Pos2, end: Pos2) {
    let delta = end - start;
    let length = delta.length();
    if length <= 0.0 {
        return;
    }
    let direction = delta / length;
    for offset in (0..length as usize).step_by(2) {
        let point = start + direction * offset as f32;
        painter.line_segment([point, point + direction], Stroke::new(1.0, Color32::BLACK));
    }
}

// ---- gradients ----------------------------------------------------------------

/// Title-bar gradient, `to bottom`, focused window.
///
/// The dense stops reproduce the subtle sheen at the top of the Luna title bar;
/// a two-colour ramp flattens it visibly.
pub fn titlebar_active() -> [(f32, Color32); 15] {
    [
        (0.00, rgb(0x0058ee)),
        (0.04, rgb(0x3593ff)),
        (0.06, rgb(0x288eff)),
        (0.08, rgb(0x127dff)),
        (0.10, rgb(0x036ffc)),
        (0.14, rgb(0x0262ee)),
        (0.20, rgb(0x0057e5)),
        (0.24, rgb(0x0054e3)),
        (0.56, rgb(0x0055eb)),
        (0.66, rgb(0x005bf5)),
        (0.76, rgb(0x026afe)),
        (0.86, rgb(0x0062ef)),
        (0.92, rgb(0x0052d6)),
        (0.94, rgb(0x0040ab)),
        (1.00, rgb(0x003092)),
    ]
}

/// Title-bar gradient, `to bottom`, unfocused window.
///
/// XP desaturates and slightly lightens the bar when its window loses focus;
/// this is that ramp, not a dimmed copy of the active one.
pub fn titlebar_inactive() -> [(f32, Color32); 13] {
    [
        (0.00, rgb(0x7697e7)),
        (0.03, rgb(0x7e9ee3)),
        (0.06, rgb(0x94afe8)),
        (0.08, rgb(0x97b4e9)),
        (0.14, rgb(0x82a5e4)),
        (0.17, rgb(0x7c9fe2)),
        (0.25, rgb(0x7996de)),
        (0.56, rgb(0x7b99e1)),
        (0.81, rgb(0x82a9e9)),
        (0.89, rgb(0x80a5e7)),
        (0.94, rgb(0x7b96e1)),
        (0.97, rgb(0x7a93df)),
        (1.00, rgb(0xabbae3)),
    ]
}

/// Taskbar left section, `to bottom`.
///
/// The glow sits near the top because XP's taskbar is lit from above; the tail
/// darkens sharply in the last 5% to meet the window border.
pub fn taskbar_left() -> [(f32, Color32); 16] {
    [
        (0.00, rgb(0x1f2f86)),
        (0.03, rgb(0x3165c4)),
        (0.06, rgb(0x3682e5)),
        (0.10, rgb(0x4490e6)),
        (0.12, rgb(0x3883e5)),
        (0.15, rgb(0x2b71e0)),
        (0.18, rgb(0x2663da)),
        (0.20, rgb(0x235bd6)),
        (0.23, rgb(0x2258d5)),
        (0.38, rgb(0x2157d6)),
        (0.54, rgb(0x245ddb)),
        (0.86, rgb(0x2562df)),
        (0.89, rgb(0x245fdc)),
        (0.92, rgb(0x2158d4)),
        (0.95, rgb(0x1d4ec0)),
        (0.98, rgb(0x1941a5)),
    ]
}

/// Taskbar system-tray section, `to bottom`.
///
/// Brighter and more cyan than the taskbar proper; XP uses this shift to make
/// the clock and tray icons read as a separate inset surface.
pub fn taskbar_tray() -> [(f32, Color32); 12] {
    [
        (0.01, rgb(0x0c59b9)),
        (0.06, rgb(0x139ee9)),
        (0.10, rgb(0x18b5f2)),
        (0.14, rgb(0x139beb)),
        (0.19, rgb(0x1290e8)),
        (0.63, rgb(0x0d8dea)),
        (0.81, rgb(0x0d9ff1)),
        (0.88, rgb(0x0f9eed)),
        (0.91, rgb(0x119be9)),
        (0.94, rgb(0x1392e2)),
        (0.97, rgb(0x137ed7)),
        (1.00, rgb(0x095bc9)),
    ]
}

/// Start-menu header, `to bottom`.
///
/// Runs dark at the top into a lighter blue at the bottom, behind the user's
/// name. Paired with [`startmenu_footer`], which mirrors it.
pub fn startmenu_header() -> [(f32, Color32); 13] {
    [
        (0.00, rgb(0x1868ce)),
        (0.12, rgb(0x0e60cb)),
        (0.20, rgb(0x0e60cb)),
        (0.32, rgb(0x1164cf)),
        (0.33, rgb(0x1667cf)),
        (0.47, rgb(0x1b6cd3)),
        (0.54, rgb(0x1e70d9)),
        (0.60, rgb(0x2476dc)),
        (0.65, rgb(0x297ae0)),
        (0.77, rgb(0x3482e3)),
        (0.79, rgb(0x3786e5)),
        (0.90, rgb(0x428ee9)),
        (1.00, rgb(0x4791eb)),
    ]
}

/// Start-menu footer, `to bottom`.
///
/// Carries Log Off and Shut Down; slightly cooler than the header so the two
/// ends of the menu do not read as one continuous block.
pub fn startmenu_footer() -> [(f32, Color32); 15] {
    [
        (0.00, rgb(0x4282d6)),
        (0.03, rgb(0x3b85e0)),
        (0.05, rgb(0x418ae3)),
        (0.17, rgb(0x418ae3)),
        (0.21, rgb(0x3c87e2)),
        (0.26, rgb(0x3786e4)),
        (0.29, rgb(0x3482e3)),
        (0.39, rgb(0x2e7ee1)),
        (0.49, rgb(0x2374df)),
        (0.57, rgb(0x2072db)),
        (0.62, rgb(0x196edb)),
        (0.72, rgb(0x176bd8)),
        (0.75, rgb(0x1468d5)),
        (0.83, rgb(0x1165d2)),
        (0.88, rgb(0x0f61cb)),
    ]
}

// ---- painting helpers ---------------------------------------------------------

/// One horizontal span of a gradient mesh: left edge, right edge and colour.
type GradientRow = (Pos2, Pos2, Color32);

/// Paints a (possibly multi-stop) linear gradient into `rect`.
///
/// Builds a triangle strip from the stops rather than drawing one quad per
/// pair, so overlapping translucent stops blend once instead of accumulating
/// seams. Stops outside `0..=1` are clamped; the ramp is extended to both ends
/// with the first and last colour so partial stop tables still fill the rect.
///
/// # Arguments
///
/// * `stops` - `(position, colour)` pairs with position in `0..=1`.
/// * `vertical` - top-to-bottom when true, left-to-right when false.
///
/// # Side effects
///
/// Submits one mesh to the painter. Does nothing for an empty or degenerate
/// rect.
pub fn gradient(painter: &Painter, rect: Rect, stops: &[(f32, Color32)], vertical: bool) {
    if stops.is_empty() || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let rows: Vec<GradientRow> = padded_stops(stops)
        .into_iter()
        .map(|(position, color)| gradient_row(rect, position, color, vertical))
        .collect();
    paint_gradient_rows(painter, &rows);
}

/// Extends a stop table to the full `0..=1` range.
///
/// Returns an empty vector for an empty table so callers never have to index
/// into it.
fn padded_stops(stops: &[(f32, Color32)]) -> Vec<(f32, Color32)> {
    let Some(first) = stops.first() else {
        return Vec::new();
    };
    let Some(last) = stops.last() else {
        return Vec::new();
    };
    let mut padded = Vec::with_capacity(stops.len() + 2);
    if first.0 > 0.0 {
        padded.push((0.0, first.1));
    }
    padded.extend_from_slice(stops);
    if last.0 < 1.0 {
        padded.push((1.0, last.1));
    }
    padded
}

/// Projects one gradient stop onto the rect, producing that stop's mesh row.
fn gradient_row(rect: Rect, position: f32, color: Color32, vertical: bool) -> GradientRow {
    let position = position.clamp(0.0, 1.0);
    if vertical {
        let y = rect.top() + position * rect.height();
        return (Pos2::new(rect.left(), y), Pos2::new(rect.right(), y), color);
    }
    let x = rect.left() + position * rect.width();
    (Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom()), color)
}

/// Triangulates consecutive gradient rows into one mesh and submits it.
///
/// Shared by [`gradient`] and [`round_top`]; both describe their output as a
/// stack of coloured spans, so neither needs its own mesh code.
fn paint_gradient_rows(painter: &Painter, rows: &[GradientRow]) {
    if rows.len() < 2 {
        return;
    }
    let mut mesh = Mesh::default();
    for (left, right, color) in rows {
        mesh.colored_vertex(*left, *color);
        mesh.colored_vertex(*right, *color);
    }
    for index in 1..rows.len() {
        let base = ((index - 1) * 2) as u32;
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base + 2, base + 1, base + 3);
    }
    painter.add(Shape::mesh(mesh));
}

/// Two-colour vertical gradient.
pub fn vgrad(painter: &Painter, rect: Rect, top: Color32, bottom: Color32) {
    gradient(painter, rect, &[(0.0, top), (1.0, bottom)], true);
}

/// Two-colour horizontal gradient.
pub fn hgrad(painter: &Painter, rect: Rect, left: Color32, right: Color32) {
    gradient(painter, rect, &[(0.0, left), (1.0, right)], false);
}

/// A 1px inset bevel around `rect` (classic XP 3D edge).
///
/// Light runs along the top and left, dark along the bottom and right, which is
/// the raised variant. Pass the colours reversed for a pressed inset.
pub fn bevel(painter: &Painter, rect: Rect, light: Color32, dark: Color32) {
    painter.line_segment([rect.left_top(), rect.right_top()], Stroke::new(1.0, light));
    painter.line_segment(
        [rect.left_top(), rect.left_bottom()],
        Stroke::new(1.0, light),
    );
    painter.line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        Stroke::new(1.0, dark),
    );
    painter.line_segment(
        [rect.right_top(), rect.right_bottom()],
        Stroke::new(1.0, dark),
    );
}

/// Truncates `value` with an ellipsis so it fits `max_width` at `font`.
///
/// Truncates by character rather than by measured binary search because XP
/// labels are short and the per-character loop keeps the result stable across
/// fonts. A value that already fits is returned unchanged.
///
/// # Returns
///
/// The original string, or a prefix followed by `…`.
pub fn ellipsize(painter: &Painter, value: &str, font: &FontId, max_width: f32) -> String {
    let full = painter.layout_no_wrap(value.to_owned(), font.clone(), Color32::WHITE);
    if full.size().x <= max_width {
        return value.to_owned();
    }

    let mut truncated = String::new();
    for ch in value.chars() {
        let candidate = format!("{truncated}{ch}…");
        let laid_out = painter.layout_no_wrap(candidate, font.clone(), Color32::WHITE);
        if laid_out.size().x > max_width {
            break;
        }
        truncated.push(ch);
    }
    format!("{truncated}…")
}

/// Linearly interpolates two colours; `t` is clamped to `0..=1`.
pub fn lerp_color(from: Color32, to: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t) as u8;
    Color32::from_rgb(
        mix(from.r(), to.r()),
        mix(from.g(), to.g()),
        mix(from.b(), to.b()),
    )
}

/// Evaluates a multi-stop gradient at position `t` in `0..=1`.
///
/// Used where a gradient must become a single colour (a solid border that
/// follows its background, for example). Empty tables yield transparent black.
pub fn color_at(stops: &[(f32, Color32)], t: f32) -> Color32 {
    let Some(first) = stops.first() else {
        return Color32::TRANSPARENT;
    };
    let t = t.clamp(0.0, 1.0);
    if t <= first.0 {
        return first.1;
    }
    for pair in stops.windows(2) {
        let (start_t, start_c) = pair[0];
        let (end_t, end_c) = pair[1];
        if t < start_t || t > end_t {
            continue;
        }
        let span = (end_t - start_t).max(f32::EPSILON);
        return lerp_color(start_c, end_c, (t - start_t) / span);
    }
    stops
        .last()
        .map_or(Color32::TRANSPARENT, |(_, color)| *color)
}

/// Four-corner bilinear fill.
///
/// Approximates the CSS radial gradients in XP's small title-bar buttons, where
/// a real radial mesh would cost more than it is worth at 22px.
pub fn bilinear(painter: &Painter, rect: Rect, tl: Color32, tr: Color32, bl: Color32, br: Color32) {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), tl);
    mesh.colored_vertex(rect.right_top(), tr);
    mesh.colored_vertex(rect.left_bottom(), bl);
    mesh.colored_vertex(rect.right_bottom(), br);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(2, 1, 3);
    painter.add(Shape::mesh(mesh));
}

/// A soft radial glow (`inner` at the centre fading to `outer`).
///
/// A 48-segment fan; the segment count is fixed because the glows are small
/// enough that more geometry is invisible and fewer are visibly polygonal.
pub fn radial(painter: &Painter, center: Pos2, radius: f32, inner: Color32, outer: Color32) {
    const SEGMENTS: usize = 48;
    let mut mesh = Mesh::default();
    mesh.colored_vertex(center, inner);
    for segment in 0..=SEGMENTS {
        let angle = segment as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
        let rim = Pos2::new(
            center.x + radius * angle.cos(),
            center.y + radius * angle.sin(),
        );
        mesh.colored_vertex(rim, outer);
    }
    for segment in 0..SEGMENTS {
        mesh.add_triangle(0, 1 + segment as u32, 2 + segment as u32);
    }
    painter.add(Shape::mesh(mesh));
}

/// Number of samples taken across a rounded corner, per side.
const CORNER_SAMPLES: usize = 6;

/// A vertical gradient masked to a rectangle with rounded *top* corners.
///
/// XP title bars and Start-menu headers round only their top corners; masking
/// the full rectangle would also clip the shadow underneath. Falls back to
/// [`gradient`] when the radius collapses to zero.
pub fn round_top(painter: &Painter, rect: Rect, stops: &[(f32, Color32)], radius: f32) {
    let radius = radius.min(rect.width() / 2.0).min(rect.height());
    if radius <= 0.0 || rect.height() <= 0.0 || rect.width() <= 0.0 {
        gradient(painter, rect, stops, true);
        return;
    }
    let rows: Vec<GradientRow> = corner_sample_positions(rect, radius, stops)
        .into_iter()
        .map(|position| rounded_top_row(rect, radius, stops, position))
        .collect();
    paint_gradient_rows(painter, &rows);
}

/// Chooses the gradient positions to sample down a rounded-top rect.
///
/// Samples the declared stops plus six extra points across the corner arc,
/// where the horizontal inset changes fastest; without those the curve reads
/// as a chamfer. `total_cmp` keeps the sort total even if a stop is not finite.
fn corner_sample_positions(rect: Rect, radius: f32, stops: &[(f32, Color32)]) -> Vec<f32> {
    let mut positions: Vec<f32> = stops
        .iter()
        .map(|(position, _)| position.clamp(0.0, 1.0))
        .collect();
    positions.push(0.0);
    positions.push(1.0);
    for step in 0..=CORNER_SAMPLES {
        let across_corner = step as f32 * radius / rect.height() / CORNER_SAMPLES as f32;
        positions.push(across_corner);
    }
    positions.sort_by(f32::total_cmp);
    positions.dedup();
    positions
}

/// Builds the mesh row at one gradient position, inset for the corner curve.
fn rounded_top_row(
    rect: Rect,
    radius: f32,
    stops: &[(f32, Color32)],
    position: f32,
) -> GradientRow {
    let y = rect.top() + position * rect.height();
    let inset = corner_inset(radius, y - rect.top());
    (
        Pos2::new(rect.left() + inset, y),
        Pos2::new(rect.right() - inset, y),
        color_at(stops, position),
    )
}

/// Horizontal inset of a circular corner of `radius` at depth `dy`.
///
/// Standard circle equation: the corner is centred at `(radius, radius)` from
/// the top edge, so the inset is `radius - sqrt(radius² - (radius - dy)²)`.
fn corner_inset(radius: f32, dy: f32) -> f32 {
    let dy = dy.min(radius);
    let rise = radius - dy;
    let remaining = (radius * radius - rise * rise).max(0.0);
    radius - remaining.sqrt()
}

#[cfg(test)]
mod dialog_tests {
    use super::*;

    /// Builds frame input with `events` and the given modifier state.
    fn input(mut events: Vec<egui::Event>, modifiers: egui::Modifiers) -> egui::RawInput {
        events.insert(0, egui::Event::ModifiersChanged(modifiers));
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                egui::Vec2::new(480.0, 320.0),
            )),
            events,
            ..Default::default()
        }
    }

    /// Runs one egui frame, discarding texture uploads (there is no renderer).
    fn frame(context: &egui::Context, input: egui::RawInput, draw: impl FnMut(&mut egui::Ui)) {
        let mut output = context.run_ui(input, draw);
        // These interaction tests have no GPU renderer. Explicitly discard
        // texture uploads after egui has processed the frame.
        output.textures_delta.clear();
    }

    /// Builds a key-pressed event with the given modifiers.
    fn key(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    /// Ctrl+Tab moves forward and Ctrl+Shift+Tab backward, wrapping at both ends.
    #[test]
    fn property_page_keyboard_cycles_and_wraps() {
        let context = egui::Context::default();
        let mut selected = 2;
        let ctrl = egui::Modifiers {
            ctrl: true,
            ..Default::default()
        };
        frame(
            &context,
            input(vec![key(egui::Key::Tab, ctrl)], ctrl),
            |ui| {
                dialog_tab_navigation(ui, &mut selected, 3);
            },
        );
        assert_eq!(selected, 0);

        let backwards = egui::Modifiers {
            ctrl: true,
            shift: true,
            ..Default::default()
        };
        frame(
            &context,
            input(vec![key(egui::Key::Tab, backwards)], backwards),
            |ui| {
                dialog_tab_navigation(ui, &mut selected, 3);
            },
        );
        assert_eq!(selected, 2);
    }

    /// A disabled dialog button swallows a pointer click.
    #[test]
    fn disabled_dialog_button_cannot_activate() {
        let context = egui::Context::default();
        let mut center = Pos2::ZERO;
        frame(&context, input(Vec::new(), egui::Modifiers::NONE), |ui| {
            center = dialog_button(ui, "Apply", false).rect.center();
        });

        let mut clicked = false;
        for pressed in [true, false] {
            let event = egui::Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(
                &context,
                input(
                    vec![egui::Event::PointerMoved(center), event],
                    egui::Modifiers::NONE,
                ),
                |ui| {
                    clicked |= dialog_button(ui, "Apply", false).clicked();
                },
            );
        }
        assert!(!clicked);
    }

    /// An enabled dialog button reports a click at its centre.
    #[test]
    fn enabled_dialog_button_activates_by_pointer() {
        let context = egui::Context::default();
        let mut center = Pos2::ZERO;
        frame(&context, input(Vec::new(), egui::Modifiers::NONE), |ui| {
            center = dialog_button(ui, "OK", true).rect.center();
        });

        let mut clicked = false;
        for pressed in [true, false] {
            let event = egui::Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(
                &context,
                input(
                    vec![egui::Event::PointerMoved(center), event],
                    egui::Modifiers::NONE,
                ),
                |ui| {
                    clicked |= dialog_button(ui, "OK", true).clicked();
                },
            );
        }
        assert!(clicked);
    }
}
