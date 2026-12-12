//! The window menu bar (`WindowDropDowns`) and nested sub-menus used by app
//! toolbars and the Start menu. Transcribed from
//! `components/WindowDropDowns` + `components/SubMenu`.
//!
//! The metrics below (18 px rows, 16 px check column, 15 px arrow column) come
//! from the original CSS and are load-bearing: changing one shifts every menu
//! in the shell at once.

use egui::{Align2, Color32, FontId, Id, Pos2, Rect, Sense, Ui, Vec2};

use crate::ui::assets::Assets;
use crate::ui::theme;

/// A leading symbol rendered in the check column.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Symbol {
    /// No glyph; the check column stays empty.
    #[default]
    None,
    /// A tick, used for toggled view options.
    Check,
    /// A filled dot, used for exclusive radio options.
    Circle,
    /// Internet Explorer's "page" marker.
    IePaper,
    /// Internet Explorer's "favourites" marker.
    IeBook,
}

/// One entry in a dropdown.
#[derive(Clone)]
pub enum MenuItem {
    /// A command row.
    Item {
        /// Asset path for the row glyph; empty for no glyph.
        icon: &'static str,
        /// The label shown to the user.
        text: String,
        /// Accelerator text drawn in the right-hand column.
        hotkey: String,
        /// Disabled rows are drawn greyed out and never report a click.
        disabled: bool,
        /// Optional leading symbol, see [`Symbol`].
        symbol: Symbol,
    },
    /// A one-pixel rule separating groups of commands.
    Separator,
    /// A row that opens a child list on hover.
    Submenu {
        /// Asset path for the row glyph; empty for no glyph.
        icon: &'static str,
        /// The label shown to the user.
        text: String,
        /// Entries of the child list.
        items: Vec<MenuItem>,
        /// `bottom: 'initial'` in the original -> align the child to the bottom.
        align_bottom: bool,
    },
}

/// A labelled dropdown in a window's menu bar.
pub struct DropdownMenu {
    /// The label drawn in the bar, e.g. `File`.
    pub label: &'static str,
    /// Entries revealed when the label is opened.
    pub items: Vec<MenuItem>,
}

/// Persistent open/hover state for a menu bar (one per window).
#[derive(Default)]
pub struct DropdownState {
    /// Index of the currently open dropdown, if any.
    open: Option<usize>,
    /// Index of the last hovered entry, used to keep submenus stable.
    hover: Option<usize>,
}

/// What a row reports after drawing: whether the pointer is over it, and what
/// the user chose there.
#[derive(Default)]
struct RowReport {
    /// True when the pointer is inside the row this frame.
    hovered: bool,
    /// The label of the command chosen in this row, if any.
    chosen: Option<String>,
}

/// Height of a command row in a menu bar popup.
const ROW_H: f32 = 18.0;
/// Width of the leading symbol column.
const CHECK_W: f32 = 16.0;
/// Width of the trailing arrow/hotkey column.
const ARROW_W: f32 = 15.0;
/// Vertical padding above and below a popup's rows.
const POPUP_PAD: f32 = 2.0;
/// Total vertical space taken by a separator row.
const SEPARATOR_H: f32 = 7.0;
/// Height of a Start-menu style row (taller than a popup row).
const LIST_ROW_H: f32 = 25.0;
/// Total vertical space taken by a Start-menu separator.
const LIST_SEPARATOR_H: f32 = 2.0;

/// Returns the 11 px proportional face XP uses for menu text.
fn menu_font() -> FontId {
    FontId::proportional(11.0)
}

/// Draws a window menu bar and returns the text of a clicked item, if any.
///
/// Owns no state beyond `state`: each window keeps one [`DropdownState`] across
/// frames, which is how an open menu survives the pointer leaving its label.
pub fn menu_bar(
    ui: &mut Ui,
    assets: &mut Assets,
    state: &mut DropdownState,
    menus: &[DropdownMenu],
    height: f32,
) -> Option<String> {
    let start = ui.cursor().min;
    let font = menu_font();
    let mut x = start.x;
    let mut result = None;

    for (index, menu) in menus.iter().enumerate() {
        let label_width = measure(ui, menu.label, &font) + 14.0;
        let rect = Rect::from_min_size(Pos2::new(x, start.y), Vec2::new(label_width, height));
        let id = Id::new(("ddm", index, menu.label, rect.left() as i32));
        let response = ui.interact(rect, id, Sense::click());

        draw_menu_label(
            ui,
            menu.label,
            rect,
            &font,
            state.open == Some(index),
            &response,
        );
        update_open_menu(state, index, &response);

        if state.open == Some(index) {
            let origin = Pos2::new(rect.left(), rect.bottom());
            let chosen = draw_items_popup(ui, assets, origin, &menu.items, &mut state.hover, None);
            result = take_choice(state, chosen).or(result);
        }

        x += label_width;
    }

    ui.advance_cursor_after_rect(Rect::from_min_size(start, Vec2::new(x - start.x, height)));
    result
}

/// Draws one menu-bar label, highlighted when its menu is open or hovered.
fn draw_menu_label(
    ui: &mut Ui,
    label: &str,
    rect: Rect,
    font: &FontId,
    active: bool,
    response: &egui::Response,
) {
    let hovered = response.hovered();
    if active || hovered {
        ui.painter().rect_filled(rect, 0.0, theme::DROPDOWN_ACTIVE);
    }

    let color = if active || hovered {
        Color32::WHITE
    } else {
        Color32::BLACK
    };
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        font.clone(),
        color,
    );
}

/// Applies the click/hover rules that decide which menu bar dropdown is open.
///
/// Click toggles the menu; hovering while any menu is open moves the open menu
/// to the hovered label, which is the XP "menu bar browsing" behaviour.
fn update_open_menu(state: &mut DropdownState, index: usize, response: &egui::Response) {
    if response.clicked() {
        state.open = if state.open == Some(index) {
            None
        } else {
            Some(index)
        };
        return;
    }
    if response.hovered() && state.open.is_some() {
        state.open = Some(index);
    }
}

/// Closes the open dropdown when the user chose something, and passes the
/// choice through so callers can keep one assignment.
fn take_choice(state: &mut DropdownState, chosen: Option<String>) -> Option<String> {
    if chosen.is_some() {
        state.open = None;
    }
    chosen
}

/// Records the hovered row index so child submenus stay open predictably.
fn note_hover(hover: &mut Option<usize>, index: usize, report: &RowReport) {
    if report.hovered {
        *hover = Some(index);
    }
}

/// Draws a popup list of items at `origin`, returning a clicked item's text.
pub fn draw_items_popup(
    ui: &mut Ui,
    assets: &mut Assets,
    origin: Pos2,
    items: &[MenuItem],
    hover: &mut Option<usize>,
    parent_width: Option<f32>,
) -> Option<String> {
    let size = popup_size(ui, items, parent_width);
    let rect = Rect::from_min_size(origin, size);
    paint_popup_frame(ui, rect);

    let mut y = rect.top() + POPUP_PAD;
    let mut result = None;

    for (index, item) in items.iter().enumerate() {
        let row = popup_row_rect(rect, y);
        let label = item_label(item);

        match item {
            MenuItem::Separator => draw_popup_separator(ui, rect, y),
            MenuItem::Item { .. } => {
                let id = row_id("ddi", origin, index, label);
                let report = draw_item_entry(ui, assets, row, id, item);
                note_hover(hover, index, &report);
                result = report.chosen.or(result);
            }
            MenuItem::Submenu { .. } => {
                let id = row_id("dds", origin, index, label);
                let report = draw_submenu_entry(ui, assets, row, id, item, rect);
                note_hover(hover, index, &report);
                result = report.chosen.or(result);
            }
        }

        y += entry_height(item);
    }

    result
}

/// Returns the popup width taken by the widest label and hotkey.
fn measure_popup_contents(ui: &Ui, items: &[MenuItem]) -> (f32, f32) {
    let font = menu_font();
    let mut text_width: f32 = 0.0;
    let mut hotkey_width: f32 = 0.0;

    for item in items {
        let MenuItem::Item { text, hotkey, .. } = item else {
            continue;
        };
        text_width = text_width.max(measure(ui, text, &font));
        if !hotkey.is_empty() {
            hotkey_width = hotkey_width.max(measure(ui, hotkey, &font));
        }
    }

    (text_width, hotkey_width)
}

/// Computes the popup box size, never narrower than the parent menu bar entry.
fn popup_size(ui: &Ui, items: &[MenuItem], parent_width: Option<f32>) -> Vec2 {
    let (text_width, hotkey_width) = measure_popup_contents(ui, items);
    let natural = CHECK_W + text_width + hotkey_width + ARROW_W + 12.0;
    let width = parent_width.map_or(natural, |parent| natural.max(parent));
    Vec2::new(width, popup_height(items))
}

/// Total height of a popup, including its two-pixel padding.
fn popup_height(items: &[MenuItem]) -> f32 {
    let rows: f32 = items.iter().map(entry_height).sum();
    rows + POPUP_PAD * 2.0
}

/// Vertical space one entry occupies in a popup.
fn entry_height(item: &MenuItem) -> f32 {
    match item {
        MenuItem::Separator => SEPARATOR_H,
        _ => ROW_H,
    }
}

/// The full-width hit area of a popup row starting at `y`.
fn popup_row_rect(popup: Rect, y: f32) -> Rect {
    Rect::from_min_size(
        Pos2::new(popup.left() + 1.0, y),
        Vec2::new(popup.width() - 2.0, ROW_H),
    )
}

/// Draws the popup's white body and grey hairline border.
fn paint_popup_frame(ui: &Ui, rect: Rect) {
    ui.painter().rect_filled(rect, 0.0, Color32::WHITE);
    ui.painter().rect_stroke(
        rect,
        0.0,
        egui::Stroke::new(1.0, Color32::GRAY),
        egui::StrokeKind::Inside,
    );
}

/// Draws a separator rule between groups of commands.
fn draw_popup_separator(ui: &Ui, popup: Rect, y: f32) {
    let separator = Rect::from_min_size(
        Pos2::new(popup.left() + 1.0, y + 3.0),
        Vec2::new(popup.width() - 2.0, 1.0),
    );
    ui.painter()
        .rect_filled(separator, 0.0, theme::rgba(0x000000, 51));
}

/// Builds the stable interaction id for one popup row.
///
/// The id includes the popup origin so identical labels in different submenus
/// do not share interaction state.
fn row_id(kind: &'static str, origin: Pos2, index: usize, label: &str) -> Id {
    Id::new((kind, origin.x as i32, origin.y as i32, index, label))
}

/// The display label of an entry, used for its id and click result.
fn item_label(item: &MenuItem) -> &str {
    match item {
        MenuItem::Item { text, .. } | MenuItem::Submenu { text, .. } => text,
        MenuItem::Separator => "",
    }
}

/// Draws a command row and reports hover plus any accepted click.
fn draw_item_entry(
    ui: &mut Ui,
    assets: &mut Assets,
    row: Rect,
    id: Id,
    item: &MenuItem,
) -> RowReport {
    let MenuItem::Item {
        icon,
        text,
        hotkey,
        disabled,
        symbol,
    } = item
    else {
        return RowReport::default();
    };

    let response = ui.interact(row, id, Sense::click());
    let hovered = response.hovered();

    if hovered && !*disabled {
        ui.painter().rect_filled(row, 0.0, theme::DROPDOWN_HOVER);
    }

    let text_color = if *disabled {
        theme::rgba(0x8c8c8c, 200)
    } else {
        Color32::BLACK
    };

    draw_symbol(ui, assets, symbol, row);
    draw_popup_icon(ui, assets, icon, row);
    ui.painter().text(
        Pos2::new(row.left() + CHECK_W, row.center().y),
        Align2::LEFT_CENTER,
        text,
        menu_font(),
        text_color,
    );
    draw_hotkey(ui, row, hotkey, text_color);

    let accepted = response.clicked() && !*disabled;
    RowReport {
        hovered,
        chosen: accepted.then(|| text.clone()),
    }
}

/// Draws a submenu row, opening its child list while the pointer rests on it.
fn draw_submenu_entry(
    ui: &mut Ui,
    assets: &mut Assets,
    row: Rect,
    id: Id,
    item: &MenuItem,
    popup: Rect,
) -> RowReport {
    let MenuItem::Submenu {
        icon,
        text,
        items,
        align_bottom,
    } = item
    else {
        return RowReport::default();
    };

    let response = ui.interact(row, id, Sense::click());
    let hovered = response.hovered();

    if hovered {
        ui.painter().rect_filled(row, 0.0, theme::DROPDOWN_HOVER);
    }

    draw_popup_icon(ui, assets, icon, row);
    ui.painter().text(
        Pos2::new(row.left() + CHECK_W, row.center().y),
        Align2::LEFT_CENTER,
        text,
        menu_font(),
        Color32::BLACK,
    );
    draw_triangle(
        ui.painter(),
        Pos2::new(row.right() - 9.0, row.center().y),
        Vec2::new(3.0, 4.0),
        Color32::BLACK,
    );

    let chosen = if hovered {
        draw_child_popup(ui, assets, row, items, *align_bottom, popup)
    } else {
        None
    };

    RowReport { hovered, chosen }
}

/// Draws the nested list that belongs to a hovered submenu row.
fn draw_child_popup(
    ui: &mut Ui,
    assets: &mut Assets,
    row: Rect,
    items: &[MenuItem],
    align_bottom: bool,
    popup: Rect,
) -> Option<String> {
    let origin = if align_bottom {
        Pos2::new(row.right() - 4.0, popup.bottom() - popup_height(items))
    } else {
        Pos2::new(row.right() - 4.0, popup.top() - 3.0)
    };

    // The child owns no hover tracking of its own: only one branch is visible
    // at a time, and the parent's hover index already identifies it.
    let mut ignored_hover = None;
    draw_items_popup(ui, assets, origin, items, &mut ignored_hover, None)
}

/// Draws a row glyph at the leading edge, tinted white for menu contrast.
fn draw_popup_icon(ui: &Ui, assets: &mut Assets, icon: &str, row: Rect) {
    if icon.is_empty() {
        return;
    }
    let image = Rect::from_min_size(
        Pos2::new(row.left() + 1.0, row.center().y - 6.5),
        Vec2::splat(13.0),
    );
    assets.image_tinted(ui.painter(), icon, image, Color32::WHITE);
}

/// Draws the accelerator text in the right-hand column, when present.
fn draw_hotkey(ui: &Ui, row: Rect, hotkey: &str, color: Color32) {
    if hotkey.is_empty() {
        return;
    }
    ui.painter().text(
        Pos2::new(row.right() - ARROW_W - 2.0, row.center().y),
        Align2::RIGHT_CENTER,
        hotkey,
        menu_font(),
        color,
    );
}

/// Draws the optional leading symbol (check mark, radio dot, IE marker).
fn draw_symbol(ui: &Ui, assets: &mut Assets, symbol: &Symbol, row: Rect) {
    let center = Pos2::new(row.left() + CHECK_W / 2.0, row.center().y);

    match symbol {
        Symbol::None => {}
        Symbol::Check => {
            let image = Rect::from_center_size(center, Vec2::splat(12.0));
            assets.image(ui.painter(), "windowsIcons/checked.png", image);
        }
        Symbol::Circle => {
            ui.painter().circle_filled(center, 3.0, Color32::BLACK);
        }
        Symbol::IePaper => {
            let image = Rect::from_center_size(center, Vec2::splat(13.0));
            assets.image(ui.painter(), "windowsIcons/ie-paper.png", image);
        }
        Symbol::IeBook => {
            let image = Rect::from_center_size(center, Vec2::splat(13.0));
            assets.image(ui.painter(), "windowsIcons/ie-book.png", image);
        }
    }
}

/// Draws a right-pointing triangle, the submenu affordance.
fn draw_triangle(painter: &egui::Painter, center: Pos2, half: Vec2, color: Color32) {
    painter.add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(center.x - half.x, center.y - half.y),
            Pos2::new(center.x + half.x, center.y),
            Pos2::new(center.x - half.x, center.y + half.y),
        ],
        color,
        egui::Stroke::NONE,
    ));
}

/// Measures the box a Start-menu sub-menu list will occupy (matches
/// [`draw_submenu_list`] exactly so hit-testing can use the same rect).
pub fn submenu_list_size(ui: &Ui, items: &[MenuItem]) -> Vec2 {
    let font = menu_font();
    let mut text_width: f32 = 0.0;

    for item in items {
        if let MenuItem::Item { text, .. } | MenuItem::Submenu { text, .. } = item {
            text_width = text_width.max(measure(ui, text, &font));
        }
    }

    let width = 1.0 + 10.0 + 16.0 + 6.0 + text_width + 22.0 + 2.0;
    let height: f32 = items.iter().map(list_entry_height).sum();
    Vec2::new(width, height)
}

/// Vertical space one entry occupies in a Start-menu list.
fn list_entry_height(item: &MenuItem) -> f32 {
    match item {
        MenuItem::Separator => LIST_SEPARATOR_H,
        _ => LIST_ROW_H,
    }
}

/// Draws a Start-menu style sub-menu list (taller rows, left accent bar).
pub fn draw_submenu_list(
    ui: &mut Ui,
    assets: &mut Assets,
    origin: Pos2,
    items: &[MenuItem],
    align_bottom: bool,
    parent_bottom: f32,
) -> Option<String> {
    let size = submenu_list_size(ui, items);
    let top = if align_bottom {
        parent_bottom - size.y
    } else {
        origin.y
    };
    let rect = Rect::from_min_size(Pos2::new(origin.x, top), size);
    paint_list_frame(ui, rect);

    let mut y = rect.top();
    let mut result = None;

    for (index, item) in items.iter().enumerate() {
        let row = list_row_rect(rect, y);
        let label = item_label(item);

        match item {
            MenuItem::Separator => draw_list_separator(ui, rect, y),
            MenuItem::Item { .. } => {
                let id = row_id("sm", origin, index, label);
                result = draw_list_item_entry(ui, assets, row, id, item).or(result);
            }
            MenuItem::Submenu { .. } => {
                let id = row_id("sms", origin, index, label);
                result = draw_list_submenu_entry(ui, assets, row, id, item, rect).or(result);
            }
        }

        y += list_entry_height(item);
    }

    result
}

/// Draws the list's white body and blue hairline border.
fn paint_list_frame(ui: &Ui, rect: Rect) {
    ui.painter().rect_filled(rect, 0.0, Color32::WHITE);
    ui.painter().rect_stroke(
        rect,
        0.0,
        egui::Stroke::new(1.0, theme::rgb(0x72ade9)),
        egui::StrokeKind::Inside,
    );
}

/// The full-width hit area of a Start-menu row starting at `y`.
fn list_row_rect(list: Rect, y: f32) -> Rect {
    Rect::from_min_size(
        Pos2::new(list.left(), y),
        Vec2::new(list.width(), LIST_ROW_H),
    )
}

/// Draws a separator rule inside a Start-menu list.
fn draw_list_separator(ui: &Ui, list: Rect, y: f32) {
    let separator = Rect::from_min_size(Pos2::new(list.left(), y), Vec2::new(list.width(), 2.0));
    ui.painter()
        .rect_filled(separator, 0.0, theme::rgba(0x000000, 26));
}

/// Draws a Start-menu command row and reports the label when clicked.
fn draw_list_item_entry(
    ui: &mut Ui,
    assets: &mut Assets,
    row: Rect,
    id: Id,
    item: &MenuItem,
) -> Option<String> {
    let MenuItem::Item { icon, text, .. } = item else {
        return None;
    };

    let response = ui.interact(row, id, Sense::click());
    let hovered = response.hovered();

    if hovered {
        ui.painter()
            .rect_filled(row, 0.0, theme::MENU_HIGHLIGHT_BLUE);
    }

    draw_list_icon(ui, assets, icon, row);
    let color = if hovered {
        Color32::WHITE
    } else {
        Color32::BLACK
    };
    ui.painter().text(
        Pos2::new(row.left() + 33.0, row.center().y),
        Align2::LEFT_CENTER,
        text,
        menu_font(),
        color,
    );

    response.clicked().then(|| text.clone())
}

/// Draws a Start-menu submenu row, including its arrow and nested list.
fn draw_list_submenu_entry(
    ui: &mut Ui,
    assets: &mut Assets,
    row: Rect,
    id: Id,
    item: &MenuItem,
    list: Rect,
) -> Option<String> {
    let MenuItem::Submenu {
        icon,
        text,
        items,
        align_bottom,
    } = item
    else {
        return None;
    };

    let response = ui.interact(row, id, Sense::click());
    let hovered = response.hovered();

    if hovered {
        ui.painter()
            .rect_filled(row, 0.0, theme::MENU_HIGHLIGHT_BLUE);
    }

    draw_list_icon(ui, assets, icon, row);
    let color = if hovered {
        Color32::WHITE
    } else {
        Color32::BLACK
    };
    ui.painter().text(
        Pos2::new(row.left() + 33.0, row.center().y),
        Align2::LEFT_CENTER,
        text,
        menu_font(),
        color,
    );
    draw_triangle(
        ui.painter(),
        Pos2::new(row.right() - 8.0, row.center().y),
        Vec2::new(3.5, 4.0),
        color,
    );

    if !hovered {
        return None;
    }
    let child_origin = Pos2::new(row.right(), list.top());
    draw_submenu_list(
        ui,
        assets,
        child_origin,
        items,
        *align_bottom,
        list.bottom(),
    )
}

/// Draws a list row glyph at 16 px, untinted.
fn draw_list_icon(ui: &Ui, assets: &mut Assets, icon: &str, row: Rect) {
    if icon.is_empty() {
        return;
    }
    let image = Rect::from_min_size(
        Pos2::new(row.left() + 11.0, row.center().y - 8.0),
        Vec2::splat(16.0),
    );
    assets.image(ui.painter(), icon, image);
}

/// Measures the advance width of `text` in `font`.
fn measure(ui: &Ui, text: &str, font: &FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), font.clone(), Color32::BLACK)
        .size()
        .x
}
