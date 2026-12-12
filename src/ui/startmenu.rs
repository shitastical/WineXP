//! The Start menu.
//!
//! Transcribed from `WinXP/Footer/FooterMenu(.Data)`. The panel has a user
//! header, two columns of shortcuts — everyday programs on the left, places on
//! the right — and a footer with the log-off and shut-down commands. Three rows
//! open flyout submenus, which XP hangs off the row's right edge and aligns to
//! its bottom, opening upwards.
//!
//! The module owns no application state beyond which flyout is open: it returns
//! a [`StartEvent`] and lets the shell decide what a pick means.

use egui::{Align2, Color32, FontId, Id, Pos2, Rect, Sense, Vec2};

use crate::ui::assets::Assets;
use crate::ui::fonts;
use crate::ui::menu::{self, MenuItem, Symbol};
use crate::ui::theme;

/// What the user picked in the Start menu.
pub enum StartEvent {
    /// Start a program by its XP display name.
    Launch(String),
    /// Log the current account off.
    LogOff,
    /// Shut the session down.
    TurnOff,
}

/// Which nested submenu a row opens.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Sub {
    /// An ordinary row that launches something instead of opening a flyout.
    None,
    /// The `All Programs` hierarchy.
    AllPrograms,
    /// The `My Recent Documents` list.
    Recent,
    /// The `Connect To` network shortcuts.
    ConnectTo,
}

/// One row of either column.
struct Row {
    /// Asset path of the row icon; empty for separators.
    icon: &'static str,
    /// Caption, or empty to render a separator.
    text: &'static str,
    /// Optional second line, as used by E-mail and Internet.
    subtext: Option<&'static str>,
    /// Whether the caption is drawn in the bold face.
    bold: bool,
    /// Which flyout the row opens, if any.
    sub: Sub,
}

impl Row {
    /// Creates a plain row with no subtext and no flyout.
    const fn item(icon: &'static str, text: &'static str) -> Self {
        Self {
            icon,
            text,
            subtext: None,
            bold: false,
            sub: Sub::None,
        }
    }

    /// Marks the row's caption bold, as XP does for the frequent entries.
    const fn bold(mut self) -> Self {
        self.bold = true;
        self
    }

    /// Adds the second caption line.
    const fn subtext(mut self, value: &'static str) -> Self {
        self.subtext = Some(value);
        self
    }

    /// Makes the row open the given flyout.
    const fn sub(mut self, sub: Sub) -> Self {
        self.sub = sub;
        self
    }

    /// True when this row paints as a separator rather than a shortcut.
    const fn is_separator(&self) -> bool {
        self.text.is_empty()
    }
}

/// Persistent Start-menu state: which flyout is open and where it was drawn.
///
/// The rectangle is cached across frames so the *previous* frame's flyout can
/// be hit-tested before the new one is laid out. That is what lets the pointer
/// travel from a row into its flyout without the menu closing underneath it.
#[derive(Default)]
pub struct StartMenuState {
    /// The flyout currently open, if any.
    open: Option<Sub>,
    /// Last frame's flyout bounds, in screen coordinates.
    submenu_rect: Option<Rect>,
}

impl StartMenuState {
    /// Forgets the open flyout; called when the menu itself closes.
    pub fn close(&mut self) {
        self.open = None;
        self.submenu_rect = None;
    }
}

/// Width of the whole Start panel.
pub const PANEL_W: f32 = 384.0;

/// Width of the white left column.
const LEFT_W: f32 = 190.0;

/// Width of the blue right column.
const RIGHT_W: f32 = 190.0;

/// Height of the user header.
const HEADER_H: f32 = 54.0;

/// Height of the footer strip with the power commands.
const FOOTER_H: f32 = 36.0;

/// Top and bottom padding inside a column, above the first row.
const COLUMN_PAD: f32 = 6.0;

/// Vertical pitch of a separator row, including the gap after it.
const SEPARATOR_PITCH: f32 = 12.0;

/// Vertical pitch of a normal left-column row, including its gap.
const LEFT_ROW_PITCH: f32 = 38.0;

/// Vertical pitch of the shorter `All Programs` row, including its gap.
const ALL_PROGRAMS_PITCH: f32 = 28.0;

/// Drawn height of a normal left-column row.
const LEFT_ROW_H: f32 = 34.0;

/// Drawn height of the `All Programs` row, which XP renders more compactly.
const ALL_PROGRAMS_H: f32 = 24.0;

/// Vertical pitch of a right-column row, including its gap.
const RIGHT_ROW_PITCH: f32 = 30.0;

/// Drawn height of a right-column row.
const RIGHT_ROW_H: f32 = 26.0;

/// Icon size in the left column.
const LEFT_ICON: f32 = 30.0;

/// Icon size in the right column.
const RIGHT_ICON: f32 = 22.0;

/// The footer shortcuts, in the order XP lays them out from the right edge.
const FOOTER_BUTTONS: [FooterButton; 2] = [
    FooterButton {
        label: "Turn Off Computer",
        icon: "windowsIcons/310(32x32).png",
        action: FooterAction::TurnOff,
    },
    FooterButton {
        label: "Log Off",
        icon: "windowsIcons/546(32x32).png",
        action: FooterAction::LogOff,
    },
];

/// One footer shortcut.
struct FooterButton {
    /// Caption shown beside the icon.
    label: &'static str,
    /// Asset path of the 22px icon.
    icon: &'static str,
    /// Event the button raises.
    action: FooterAction,
}

/// What a footer shortcut means to the shell.
#[derive(Clone, Copy)]
enum FooterAction {
    /// Log the account off.
    LogOff,
    /// Shut the session down.
    TurnOff,
}

impl FooterAction {
    /// Converts the table entry into the event the shell understands.
    fn event(self) -> StartEvent {
        match self {
            Self::LogOff => StartEvent::LogOff,
            Self::TurnOff => StartEvent::TurnOff,
        }
    }
}

/// Rows whose flyout is open, keyed by the submenu they belong to.
///
/// XP anchors each flyout to the row that opened it, so the columns hand their
/// row rectangles to the flyout painter instead of recomputing them.
#[derive(Default)]
struct FlyoutAnchors {
    /// Row that opens `All Programs`.
    all_programs: Option<Rect>,
    /// Row that opens `My Recent Documents`.
    recent: Option<Rect>,
    /// Row that opens `Connect To`.
    connect_to: Option<Rect>,
}

impl FlyoutAnchors {
    /// Records the rectangle of the row that opens `sub`.
    fn record(&mut self, sub: Sub, rect: Rect) {
        match sub {
            Sub::AllPrograms => self.all_programs = Some(rect),
            Sub::Recent => self.recent = Some(rect),
            Sub::ConnectTo => self.connect_to = Some(rect),
            Sub::None => {}
        }
    }

    /// Returns the rectangle recorded for `sub`, if that row was drawn.
    fn get(&self, sub: Sub) -> Option<Rect> {
        match sub {
            Sub::AllPrograms => self.all_programs,
            Sub::Recent => self.recent,
            Sub::ConnectTo => self.connect_to,
            Sub::None => None,
        }
    }
}

/// What the submenu pass wants the caller to do next.
enum FlyoutOutcome {
    /// Keep drawing the rest of the menu this frame.
    Continue(Option<StartEvent>),
    /// The pointer left the menu; the caller must stop this frame.
    Dismissed(Option<StartEvent>),
}

/// Borrowed state shared by the two column painters.
///
/// Grouped into one struct because both columns need the same five things and
/// threading them individually would put every helper over the parameter limit.
struct ColumnCtx<'a> {
    /// Painter and interaction host.
    ui: &'a mut egui::Ui,
    /// Icon source.
    assets: &'a mut Assets,
    /// Which flyout is open; updated by hovering.
    state: &'a mut StartMenuState,
    /// Pointer position in screen coordinates, when it is over the window.
    pointer: Option<Pos2>,
    /// True while the pointer is inside an open flyout, which suppresses the
    /// row's "pointer left, close the submenu" rule.
    pointer_in_flyout: bool,
}

/// Draws the Start menu above the taskbar and reports the picked entry.
///
/// # Arguments
///
/// * `screen` - the whole window rectangle; the panel is bottom-left aligned.
/// * `state` - which flyout is open, carried across frames.
/// * `user` - caption shown next to the user avatar.
///
/// # Returns
///
/// The event the user triggered this frame, or `None` while they are only
/// moving the pointer.
///
/// # Side effects
///
/// Paints into `ui` and updates `state.open` / `state.submenu_rect`.
pub fn render(
    ui: &mut egui::Ui,
    assets: &mut Assets,
    screen: Rect,
    state: &mut StartMenuState,
    user: &str,
) -> Option<StartEvent> {
    let left_rows = left_rows();
    let right_rows = right_rows();
    let panel = panel_rect(screen, &left_rows, &right_rows);

    paint_panel(ui, panel);
    let header = header_rect(panel);
    draw_header(ui, assets, header, user);
    draw_header_divider(ui, header);

    let menu = menu_rect(panel, header, &left_rows, &right_rows);
    let (left_column, right_column) = column_rects(menu);
    paint_columns(ui, left_column, right_column);

    let pointer = ui.ctx().input(|input| input.pointer.hover_pos());
    let pointer_in_flyout = pointer.is_some_and(|position| {
        state
            .submenu_rect
            .is_some_and(|flyout| flyout.contains(position))
    });

    let mut anchors = FlyoutAnchors::default();
    let mut columns = ColumnCtx {
        ui,
        assets,
        state,
        pointer,
        pointer_in_flyout,
    };

    let mut event = draw_left_column(&mut columns, left_column, &left_rows, &mut anchors);
    event = event.or(draw_right_column(
        &mut columns,
        right_column,
        &right_rows,
        &mut anchors,
    ));

    let flyout = draw_submenu(&mut columns, screen, panel, &anchors);
    match flyout {
        FlyoutOutcome::Dismissed(dismissed) => return event.or(dismissed),
        FlyoutOutcome::Continue(picked) => event = event.or(picked),
    }

    event.or(draw_footer(columns.ui, columns.assets, panel))
}

/// Computes the panel rectangle from the height its rows require.
fn panel_rect(screen: Rect, left_rows: &[Row], right_rows: &[Row]) -> Rect {
    let height = HEADER_H + max_column_height(left_rows, right_rows) + FOOTER_H;
    let bottom = screen.bottom() - theme::FOOTER_H;
    let origin = Pos2::new(screen.left(), bottom - height);
    Rect::from_min_size(origin, Vec2::new(PANEL_W, height))
}

/// Returns the height of the taller column, in pixels.
fn max_column_height(left_rows: &[Row], right_rows: &[Row]) -> f32 {
    left_column_height(left_rows).max(right_column_height(right_rows))
}

/// Sums the left column's row pitches, including its bottom padding.
fn left_column_height(rows: &[Row]) -> f32 {
    let mut height = COLUMN_PAD + COLUMN_PAD;
    for row in rows {
        height += left_row_pitch(row);
    }
    height
}

/// Sums the right column's row pitches, including its bottom padding.
fn right_column_height(rows: &[Row]) -> f32 {
    let mut height = COLUMN_PAD + COLUMN_PAD;
    for row in rows {
        height += if row.is_separator() {
            SEPARATOR_PITCH
        } else {
            RIGHT_ROW_PITCH
        };
    }
    height
}

/// Reservation for one left-column row: separators are thin, `All Programs`
/// is compact, and ordinary shortcuts get the full pitch.
fn left_row_pitch(row: &Row) -> f32 {
    if row.is_separator() {
        return SEPARATOR_PITCH;
    }
    if row.sub == Sub::AllPrograms {
        return ALL_PROGRAMS_PITCH;
    }
    LEFT_ROW_PITCH
}

/// Drawn height of one left-column row.
fn left_row_height(row: &Row) -> f32 {
    if row.sub == Sub::AllPrograms {
        return ALL_PROGRAMS_H;
    }
    LEFT_ROW_H
}

/// Paints the panel's base fill; the header and columns cover most of it.
fn paint_panel(ui: &egui::Ui, panel: Rect) {
    let corners = egui::CornerRadius {
        nw: 5,
        ne: 5,
        sw: 0,
        se: 0,
    };
    ui.painter()
        .rect_filled(panel, corners, theme::rgb(0x4282d6));
}

/// Returns the user header rectangle at the top of the panel.
fn header_rect(panel: Rect) -> Rect {
    Rect::from_min_size(panel.min, Vec2::new(PANEL_W, HEADER_H))
}

/// Draws the user header: blue gradient, avatar, and account name.
fn draw_header(ui: &mut egui::Ui, assets: &mut Assets, header: Rect, user: &str) {
    theme::gradient(ui.painter(), header, &theme::startmenu_header(), true);

    // A soft white sheen along the very top edge.
    ui.painter().line_segment(
        [
            Pos2::new(header.left(), header.top() + 1.0),
            Pos2::new(header.right(), header.top() + 1.0),
        ],
        egui::Stroke::new(3.0, Color32::from_rgba_unmultiplied(255, 255, 255, 90)),
    );

    let avatar = avatar_rect(header);
    assets.image_fit(ui.painter(), "windowsIcons/user.png", avatar);
    ui.painter().rect_stroke(
        avatar,
        3.0,
        egui::Stroke::new(2.0, Color32::from_rgba_unmultiplied(222, 222, 222, 204)),
        egui::StrokeKind::Outside,
    );
    ui.painter().text(
        Pos2::new(avatar.right() + 5.0, header.center().y),
        Align2::LEFT_CENTER,
        user,
        fonts::bold(14.0),
        Color32::WHITE,
    );
}

/// Returns the avatar square, inset from the header's top-left corner.
fn avatar_rect(header: Rect) -> Rect {
    Rect::from_min_size(
        Pos2::new(header.left() + 5.0, header.top() + 6.0),
        Vec2::splat(42.0),
    )
}

/// Draws the two-sided orange divider under the header.
fn draw_header_divider(ui: &egui::Ui, header: Rect) {
    let divider = Rect::from_min_size(
        Pos2::new(header.left(), header.bottom()),
        Vec2::new(PANEL_W, 2.0),
    );
    theme::hgrad(
        ui.painter(),
        divider,
        Color32::TRANSPARENT,
        theme::rgb(0xda884a),
    );
    theme::hgrad(
        ui.painter(),
        divider,
        theme::rgb(0xda884a),
        Color32::TRANSPARENT,
    );
}

/// Returns the two-column area below the header divider.
fn menu_rect(panel: Rect, header: Rect, left_rows: &[Row], right_rows: &[Row]) -> Rect {
    let height = max_column_height(left_rows, right_rows);
    let origin = Pos2::new(panel.left(), header.bottom() + 2.0);
    Rect::from_min_size(origin, Vec2::new(PANEL_W, height))
}

/// Splits the menu area into the white left column and the blue right column.
fn column_rects(menu: Rect) -> (Rect, Rect) {
    let left = Rect::from_min_size(
        Pos2::new(menu.left() + 2.0, menu.top()),
        Vec2::new(LEFT_W, menu.height()),
    );
    let right = Rect::from_min_size(
        Pos2::new(left.right(), menu.top()),
        Vec2::new(RIGHT_W, menu.height()),
    );
    (left, right)
}

/// Fills the two column backgrounds.
fn paint_columns(ui: &egui::Ui, left: Rect, right: Rect) {
    ui.painter().rect_filled(left, 0.0, Color32::WHITE);
    ui.painter().rect_filled(right, 0.0, theme::rgb(0xcbe3ff));
}

/// Draws the everyday-program shortcuts and reports a pick.
fn draw_left_column(
    ctx: &mut ColumnCtx,
    column: Rect,
    rows: &[Row],
    anchors: &mut FlyoutAnchors,
) -> Option<StartEvent> {
    let mut y = column.top() + COLUMN_PAD;
    let mut event = None;

    for row in rows {
        if row.is_separator() {
            separator(ctx.ui, column, y);
            y += SEPARATOR_PITCH;
            continue;
        }

        let rect = left_row_rect(column, y, row);
        anchors.record(row.sub, rect);
        let hover = left_row_hover(row, rect, ctx);
        paint_row_hover(ctx.ui, rect, hover.highlighted);

        // A row switches the open flyout only while the pointer is directly
        // over it; travelling into the flyout must never count as leaving.
        if hover.directly_over && !ctx.pointer_in_flyout {
            ctx.state.open = open_submenu(row.sub);
        }

        let response = ctx
            .ui
            .interact(rect, Id::new(("sm-left", row.text)), Sense::click());
        draw_row(ctx.ui, ctx.assets, rect, row, hover.highlighted, LEFT_ICON);
        if row.sub == Sub::AllPrograms {
            draw_all_programs_arrow(ctx.ui, ctx.assets, rect);
        }
        if row.sub == Sub::None && response.clicked() {
            event = Some(StartEvent::Launch(row.text.to_owned()));
        }

        y += left_row_height(row) + 4.0;
    }

    event
}

/// Hover state for one left-column row.
struct RowHover {
    /// Pointer is over the row's own rectangle.
    directly_over: bool,
    /// Row should be drawn highlighted, which also covers "flyout is open".
    highlighted: bool,
}

/// Decides whether a left row is hovered, and whether to keep it highlighted
/// while its flyout is open even though the pointer has moved off it.
fn left_row_hover(row: &Row, rect: Rect, ctx: &ColumnCtx) -> RowHover {
    let directly_over = ctx.pointer.is_some_and(|position| rect.contains(position));
    let keep_open =
        row.sub != Sub::None && ctx.state.open == Some(row.sub) && ctx.pointer_in_flyout;
    RowHover {
        directly_over,
        highlighted: directly_over || keep_open,
    }
}

/// Returns the row rectangle for the left column at vertical offset `y`.
fn left_row_rect(column: Rect, y: f32, row: &Row) -> Rect {
    Rect::from_min_size(
        Pos2::new(column.left() + 5.0, y),
        Vec2::new(LEFT_W - 10.0, left_row_height(row)),
    )
}

/// Fills a row rectangle with the XP selection wash, when highlighted.
fn paint_row_hover(ui: &egui::Ui, rect: Rect, highlighted: bool) {
    if highlighted {
        ui.painter().rect_filled(rect, 0.0, theme::MENU_HIGHLIGHT);
    }
}

/// Maps a row's submenu marker to the state value it should set.
fn open_submenu(sub: Sub) -> Option<Sub> {
    if sub == Sub::None {
        return None;
    }
    Some(sub)
}

/// Draws the green double-arrow XP shows at the end of `All Programs`.
fn draw_all_programs_arrow(ui: &mut egui::Ui, assets: &mut Assets, row: Rect) {
    let arrow = Rect::from_min_size(
        Pos2::new(row.right() - 24.0, row.center().y - 9.0),
        Vec2::splat(18.0),
    );
    assets.image_fit(ui.painter(), "windowsIcons/all-programs.ico", arrow);
}

/// Draws the place shortcuts in the right column and reports a pick.
fn draw_right_column(
    ctx: &mut ColumnCtx,
    column: Rect,
    rows: &[Row],
    anchors: &mut FlyoutAnchors,
) -> Option<StartEvent> {
    let mut y = column.top() + COLUMN_PAD;
    let mut event = None;

    for row in rows {
        if row.is_separator() {
            separator(ctx.ui, column, y);
            y += SEPARATOR_PITCH;
            continue;
        }

        let rect = right_row_rect(column, y);
        anchors.record(row.sub, rect);
        let response = ctx
            .ui
            .interact(rect, Id::new(("sm-right", row.text)), Sense::click());

        let directly_over = ctx.pointer.is_some_and(|position| rect.contains(position));
        if directly_over && !ctx.pointer_in_flyout {
            ctx.state.open = open_submenu(row.sub);
        }

        let selected = row.sub != Sub::None && ctx.state.open == Some(row.sub);
        let highlighted = (directly_over && !ctx.pointer_in_flyout) || selected;
        paint_row_hover(ctx.ui, rect, highlighted);
        draw_row(ctx.ui, ctx.assets, rect, row, highlighted, RIGHT_ICON);

        if response.clicked() {
            event = Some(StartEvent::Launch(row.text.to_owned()));
        }
        y += RIGHT_ROW_PITCH;
    }

    event
}

/// Returns the row rectangle for the right column at vertical offset `y`.
fn right_row_rect(column: Rect, y: f32) -> Rect {
    Rect::from_min_size(
        Pos2::new(column.left() + 5.0, y),
        Vec2::new(RIGHT_W - 10.0, RIGHT_ROW_H),
    )
}

/// Resolved caption styling for one row.
struct RowText {
    /// Face used for the caption, bold for the frequent entries.
    font: FontId,
    /// Caption colour: white on the selection wash, black otherwise.
    color: Color32,
    /// Secondary-line colour: dimmed grey, or white while highlighted.
    subtext_color: Color32,
}

impl RowText {
    /// Resolves the styling for `row` from its bold flag and hover state.
    fn for_row(row: &Row, highlighted: bool) -> Self {
        let font = if row.bold {
            fonts::bold(11.0)
        } else {
            FontId::proportional(11.0)
        };
        let color = if highlighted {
            Color32::WHITE
        } else {
            Color32::BLACK
        };
        let subtext_color = if highlighted {
            Color32::WHITE
        } else {
            theme::rgba(0x000000, 102)
        };
        Self {
            font,
            color,
            subtext_color,
        }
    }
}

/// Draws one row: optional icon, caption, and optional second line.
fn draw_row(
    ui: &egui::Ui,
    assets: &mut Assets,
    rect: Rect,
    row: &Row,
    highlighted: bool,
    icon_size: f32,
) {
    let icon = Rect::from_min_size(
        Pos2::new(rect.left() + 3.0, rect.center().y - icon_size / 2.0),
        Vec2::splat(icon_size),
    );
    if !row.icon.is_empty() {
        assets.image_fit(ui.painter(), row.icon, icon);
    }

    let text_x = icon.right() + 3.0;
    let text = RowText::for_row(row, highlighted);

    match row.subtext {
        Some(subtext) => draw_two_line_caption(ui, rect, text_x, row.text, subtext, &text),
        None => {
            ui.painter().text(
                Pos2::new(text_x, rect.center().y),
                Align2::LEFT_CENTER,
                row.text,
                text.font,
                text.color,
            );
        }
    }
}

/// Draws a row whose caption has a secondary line, stacked around the centre.
fn draw_two_line_caption(
    ui: &egui::Ui,
    rect: Rect,
    text_x: f32,
    caption: &str,
    subtext: &str,
    text: &RowText,
) {
    ui.painter().text(
        Pos2::new(text_x, rect.center().y - 6.0),
        Align2::LEFT_CENTER,
        caption,
        text.font.clone(),
        text.color,
    );
    ui.painter().text(
        Pos2::new(text_x, rect.center().y + 7.0),
        Align2::LEFT_CENTER,
        subtext,
        FontId::proportional(11.0),
        text.subtext_color,
    );
}

/// Draws a separator: two mirrored gradients forming a soft groove.
fn separator(ui: &egui::Ui, column: Rect, y: f32) {
    let rect = Rect::from_min_size(
        Pos2::new(column.left() + 5.0, y + 4.0),
        Vec2::new(column.width() - 10.0, 2.0),
    );
    let shadow = Color32::from_rgba_unmultiplied(0, 0, 0, 40);
    theme::hgrad(ui.painter(), rect, Color32::TRANSPARENT, shadow);
    theme::hgrad(ui.painter(), rect, shadow, Color32::TRANSPARENT);
}

/// Draws the open flyout, if any, and reports a pick or a dismissal.
///
/// XP hangs each flyout off the right edge of its row and aligns the flyout's
/// bottom with the row's bottom, opening upward. It never rises past the top of
/// the screen.
fn draw_submenu(
    ctx: &mut ColumnCtx,
    screen: Rect,
    panel: Rect,
    anchors: &FlyoutAnchors,
) -> FlyoutOutcome {
    ctx.state.submenu_rect = None;

    let Some(open) = ctx.state.open else {
        return FlyoutOutcome::Continue(None);
    };
    let Some(anchor) = anchors.get(open) else {
        return FlyoutOutcome::Continue(None);
    };

    let items = submenu_items(open);
    if items.is_empty() {
        return FlyoutOutcome::Continue(None);
    }

    let size = menu::submenu_list_size(ctx.ui, &items);
    let top = (anchor.bottom() - size.y).max(screen.top());
    let origin = Pos2::new(anchor.right(), top);
    let flyout = Rect::from_min_size(origin, size);
    ctx.state.submenu_rect = Some(flyout);

    // With the pointer outside both the panel and the flyout, no row is
    // hovered and the menu must close. Without this the flyout survived
    // leaving the Start menu and reappeared on the next open.
    if pointer_left_menu(panel, flyout, ctx.pointer) {
        ctx.state.open = None;
        ctx.state.submenu_rect = None;
        return FlyoutOutcome::Dismissed(None);
    }

    let picked = menu::draw_submenu_list(ctx.ui, ctx.assets, origin, &items, false, 0.0);
    FlyoutOutcome::Continue(picked.map(StartEvent::Launch))
}

/// True when the pointer is over neither the panel nor the open flyout.
fn pointer_left_menu(panel: Rect, flyout: Rect, pointer: Option<Pos2>) -> bool {
    !pointer.is_some_and(|position| panel.contains(position) || flyout.contains(position))
}

/// Returns the entries of the flyout a row opens.
fn submenu_items(sub: Sub) -> Vec<MenuItem> {
    match sub {
        Sub::AllPrograms => all_programs(),
        Sub::Recent => recent_documents(),
        Sub::ConnectTo => connect_to(),
        Sub::None => Vec::new(),
    }
}

/// Draws the log-off and shut-down shortcuts and reports a pick.
fn draw_footer(ui: &mut egui::Ui, assets: &mut Assets, panel: Rect) -> Option<StartEvent> {
    let footer = Rect::from_min_size(
        Pos2::new(panel.left(), panel.bottom() - FOOTER_H),
        Vec2::new(PANEL_W, FOOTER_H),
    );
    theme::gradient(ui.painter(), footer, &theme::startmenu_footer(), true);

    let mut right = footer.right() - 10.0;
    let mut event = None;
    for button in FOOTER_BUTTONS {
        let width = footer_button_width(ui, button.label);
        let rect = Rect::from_min_size(
            Pos2::new(right - width, footer.top() + 3.0),
            Vec2::new(width, 30.0),
        );
        paint_footer_button(ui, assets, rect, button, &mut event);
        right -= width + 4.0;
    }
    event
}

/// Returns the width a footer shortcut needs for its icon plus caption.
fn footer_button_width(ui: &egui::Ui, label: &str) -> f32 {
    let caption = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(11.0), Color32::WHITE)
        .size()
        .x;
    22.0 + 2.0 + caption + 6.0
}

/// Draws one footer shortcut and records a press in `event`.
fn paint_footer_button(
    ui: &mut egui::Ui,
    assets: &mut Assets,
    rect: Rect,
    button: FooterButton,
    event: &mut Option<StartEvent>,
) {
    let response = ui.interact(rect, Id::new(("sm-footer", button.label)), Sense::click());
    if response.hovered() {
        let wash = Color32::from_rgba_unmultiplied(60, 80, 210, 128);
        ui.painter().rect_filled(rect, 0.0, wash);
    }

    let icon = Rect::from_min_size(
        Pos2::new(rect.left() + 3.0, rect.center().y - 11.0),
        Vec2::splat(22.0),
    );
    assets.image_fit(ui.painter(), button.icon, icon);
    ui.painter().text(
        Pos2::new(rect.left() + 28.0, rect.center().y),
        Align2::LEFT_CENTER,
        button.label,
        FontId::proportional(11.0),
        Color32::WHITE,
    );

    if response.clicked() {
        *event = Some(button.action.event());
    }
}

/// The left column: programs a user reaches for every day.
fn left_rows() -> Vec<Row> {
    vec![
        Row::item("windowsIcons/ie.png", "Internet")
            .subtext("Internet Explorer")
            .bold(),
        Row::item("windowsIcons/887(32x32).png", "E-mail")
            .subtext("Outlook Express")
            .bold(),
        Row::item("", ""),
        Row::item("minesweeper/mine-icon.png", "Minesweeper"),
        Row::item("windowsIcons/327(32x32).png", "Notepad"),
        Row::item("windowsIcons/winamp.png", "Winamp"),
        Row::item("windowsIcons/680(32x32).png", "Paint"),
        Row::item("windowsIcons/846(32x32).png", "Windows Media Player"),
        Row::item("windowsIcons/msn.png", "Windows Messenger"),
        Row::item("", ""),
        Row::item("empty.png", "All Programs")
            .sub(Sub::AllPrograms)
            .bold(),
    ]
}

/// The right column: places in the shell and system destinations.
fn right_rows() -> Vec<Row> {
    vec![
        Row::item("windowsIcons/308(32x32).png", "My Documents").bold(),
        Row::item("windowsIcons/301(32x32).png", "My Recent Documents")
            .sub(Sub::Recent)
            .bold(),
        Row::item("windowsIcons/307(32x32).png", "My Pictures"),
        Row::item("windowsIcons/550(32x32).png", "My Music"),
        Row::item("windowsIcons/676(32x32).png", "My Computer"),
        Row::item("", ""),
        Row::item("windowsIcons/300(32x32).png", "Control Panel"),
        Row::item(
            "windowsIcons/227(32x32).png",
            "Set Program Access and Defaults",
        ),
        Row::item("windowsIcons/309(32x32).png", "Connect To").sub(Sub::ConnectTo),
        Row::item("windowsIcons/549(32x32).png", "Printers and Faxes"),
        Row::item("", ""),
        Row::item("windowsIcons/747(32x32).png", "Help and Support"),
        Row::item("windowsIcons/299(32x32).png", "Search"),
        Row::item("windowsIcons/743(32x32).png", "Run..."),
    ]
}

/// Builds a plain flyout entry.
fn item(icon: &'static str, text: &'static str) -> MenuItem {
    MenuItem::Item {
        icon,
        text: text.to_owned(),
        hotkey: String::new(),
        disabled: false,
        symbol: Symbol::None,
    }
}

/// Builds a flyout entry that opens another list, aligned to its parent's bottom.
fn submenu(icon: &'static str, text: &'static str, items: Vec<MenuItem>) -> MenuItem {
    MenuItem::Submenu {
        icon,
        text: text.to_owned(),
        items,
        align_bottom: true,
    }
}

/// The `All Programs` hierarchy, transcribed from XP SP3's default install.
///
/// Entries are kept even where the app is not implemented: a missing program
/// is a launch failure the shell can report, whereas a missing menu entry would
/// misrepresent XP's own contents.
fn all_programs() -> Vec<MenuItem> {
    let mut items = vec![
        item(
            "windowsIcons/227(16x16).png",
            "Set Program Access and Defaults",
        ),
        item("windowsIcons/392(16x16).png", "Windows Catalog"),
        item("windowsIcons/322(16x16).png", "Windows Update"),
        MenuItem::Separator,
    ];
    items.push(submenu(
        "windowsIcons/358(16x16).png",
        "Accessories",
        accessories_programs(),
    ));
    items.push(submenu(
        "windowsIcons/358(16x16).png",
        "Games",
        games_programs(),
    ));
    items.push(submenu(
        "windowsIcons/358(16x16).png",
        "Startup",
        vec![item("empty.png", "(Empty)")],
    ));
    items.extend(bundled_programs());
    items
}

/// The `Accessories` folder: four categories followed by single programs.
fn accessories_programs() -> Vec<MenuItem> {
    vec![
        submenu(
            "windowsIcons/358(16x16).png",
            "Accessibility",
            vec![
                item("windowsIcons/238(16x16).png", "Accessibility Wizard"),
                item("windowsIcons/817(16x16).png", "Magnifier"),
                item("windowsIcons/narrator.ico", "Narrator"),
                item("windowsIcons/58(16x16).png", "On-Screen Keyboard"),
                item("windowsIcons/119(16x16).png", "Utility Manager"),
            ],
        ),
        submenu(
            "windowsIcons/358(16x16).png",
            "Communications",
            communications_programs(),
        ),
        submenu(
            "windowsIcons/358(16x16).png",
            "Entertainment",
            vec![
                item("windowsIcons/690(16x16).png", "Sound Recorder"),
                item("windowsIcons/120(16x16).png", "Volume Control"),
                item("windowsIcons/846(16x16).png", "Windows Media Player"),
            ],
        ),
        submenu(
            "windowsIcons/358(16x16).png",
            "System Tools",
            system_tools_programs(),
        ),
        item("windowsIcons/554(16x16).png", "Address Book"),
        item("windowsIcons/56(16x16).png", "Command Prompt"),
        item("windowsIcons/327(16x16).png", "Notepad"),
        item("windowsIcons/680(16x16).png", "Paint"),
        item("windowsIcons/74(32x32).png", "Calculator"),
        item(
            "windowsIcons/747(16x16).png",
            "Program Compatibility Wizard",
        ),
        item("windowsIcons/rdp.png", "Remote Desktop Connection"),
        item("windowsIcons/182(16x16).png", "Synchronize"),
        item("windowsIcons/853(32x32).png", "Tour Windows XP"),
        item("windowsIcons/156(16x16).png", "Windows Explorer"),
        item("windowsIcons/153(16x16).png", "WordPad"),
    ]
}

/// The `Accessories > Communications` folder.
fn communications_programs() -> Vec<MenuItem> {
    vec![
        item("windowsIcons/669(16x16).png", "HyperTerminal"),
        item("windowsIcons/404(16x16).png", "Network Connections"),
        item("windowsIcons/664(16x16).png", "Network Setup Wizard"),
        item("windowsIcons/663(16x16).png", "New Connection Wizard"),
        item(
            "windowsIcons/234(16x16).png",
            "Wireless Network Setup Wizard",
        ),
    ]
}

/// The `Accessories > System Tools` folder.
fn system_tools_programs() -> Vec<MenuItem> {
    vec![
        item("windowsIcons/23(16x16).png", "Backup"),
        item("windowsIcons/127(16x16).png", "Character Map"),
        item("windowsIcons/128(16x16).png", "Disk Cleanup"),
        item("windowsIcons/374(16x16).png", "Disk Defragmenter"),
        item(
            "windowsIcons/367(16x16).png",
            "Files and Settings Transfer Wizard",
        ),
        item("windowsIcons/716(16x16).png", "Scheduled Tasks"),
        item("windowsIcons/214(16x16).png", "Security Center"),
        item("windowsIcons/view-info.ico", "System Information"),
        item("windowsIcons/restore.ico", "System Restore"),
    ]
}

/// The `Games` folder.
fn games_programs() -> Vec<MenuItem> {
    vec![
        item("windowsIcons/freecell.png", "FreeCell"),
        item("windowsIcons/heart.png", "Hearts"),
        item("windowsIcons/892(16x16).png", "Internet Backgammon"),
        item("windowsIcons/891(16x16).png", "Internet Checkers"),
        item("windowsIcons/890(16x16).png", "Internet Hearts"),
        item("windowsIcons/889(16x16).png", "Internet Reversi"),
        item("windowsIcons/888(16x16).png", "Internet Spades"),
        item("minesweeper/mine-icon.png", "Minesweeper"),
        item("windowsIcons/pinball.png", "Pinball"),
        item("windowsIcons/solitaire.png", "Solitaire"),
        item("windowsIcons/spider.png", "Spider Solitaire"),
    ]
}

/// The programs XP lists directly under `All Programs`, after the folders.
fn bundled_programs() -> Vec<MenuItem> {
    vec![
        item("windowsIcons/896(16x16).png", "Internet Explorer"),
        item("windowsIcons/887(16x16).png", "Outlook Express"),
        item("windowsIcons/357(16x16).png", "Remote Assistance"),
        item("windowsIcons/846(16x16).png", "Windows Media Player"),
        item("windowsIcons/msn.png", "Windows Messenger"),
        item("windowsIcons/894(16x16).png", "Windows Movie Maker"),
    ]
}

/// The `My Recent Documents` list; this recreation keeps no MRU history yet, so
/// it mirrors a fresh XP profile that has never opened a document.
fn recent_documents() -> Vec<MenuItem> {
    vec![item("empty.png", "(Empty)")]
}

/// The `Connect To` list: the messenger shortcut and the connections folder.
fn connect_to() -> Vec<MenuItem> {
    vec![
        item("windowsIcons/msn.png", "MSN"),
        item("windowsIcons/309(16x16).png", "Show all connections"),
    ]
}

#[cfg(test)]
mod travel_tests {
    use super::*;
    use egui::{Event, RawInput};

    /// The window rectangle every test frame is rendered into.
    fn screen() -> Rect {
        Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 768.0))
    }

    // The shared egui context and texture cache for every test frame.
    //
    // Building a fresh `Context` and re-parsing the embedded fonts per frame
    // made the pointer sweep below take minutes; one context for the whole
    // test module keeps the suite runnable without weakening the assertions.
    thread_local! {
        static HARNESS: std::cell::RefCell<Option<(egui::Context, Assets)>> =
            const { std::cell::RefCell::new(None) };
    }

    /// Renders one frame with the pointer at `pointer` (if any), advancing `state`.
    ///
    /// Reuses the module-wide context so the sweep measures menu behaviour,
    /// not font loading.
    fn frame(state: &mut StartMenuState, pointer: Option<Pos2>) {
        HARNESS.with(|slot| {
            let mut slot = slot.borrow_mut();
            let (context, assets) = slot.get_or_insert_with(|| {
                let context = egui::Context::default();
                // The menu paints text, and the project swaps in its own fonts.
                crate::ui::fonts::install(&context);
                (context, Assets::new())
            });

            let mut events = Vec::new();
            if let Some(position) = pointer {
                events.push(Event::PointerMoved(position));
                events.push(Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let input = RawInput {
                screen_rect: Some(screen()),
                events,
                ..Default::default()
            };

            let rect = screen();
            let mut output = context.run_ui(input, |ui| {
                render(ui, assets, rect, state, "Test");
            });
            output.textures_delta.clear();
        });
    }

    /// The Start panel is bottom-left and `PANEL_W` wide, so sweeping just that
    /// box finds every submenu row. One sweep serves all three, because a full
    /// frame per point is not cheap.
    fn row_points() -> Vec<(Sub, Pos2)> {
        let mut found: Vec<(Sub, Pos2)> = Vec::new();
        for y in (300..768).step_by(8) {
            for x in (0..PANEL_W as i32).step_by(8) {
                let position = Pos2::new(x as f32, y as f32);
                let mut state = StartMenuState::default();
                frame(&mut state, Some(position));
                record_open_submenu(&mut found, state.open, position);
            }
        }
        found
    }

    /// Records the submenu one frame opened, keeping the first point per row.
    fn record_open_submenu(found: &mut Vec<(Sub, Pos2)>, opened: Option<Sub>, position: Pos2) {
        let Some(sub) = opened else {
            return;
        };
        if found.iter().any(|(known, _)| *known == sub) {
            return;
        }
        found.push((sub, position));
    }

    /// Returns a pointer position known to open `wanted`, failing loudly when
    /// the sweep found none (which means the rows moved and this test is stale).
    fn point_that_opens(rows: &[(Sub, Pos2)], wanted: Sub) -> Pos2 {
        rows.iter()
            .find(|(sub, _)| *sub == wanted)
            .map(|(_, point)| *point)
            .unwrap_or_else(|| panic!("no point opens {wanted:?}; found {rows:?}"))
    }

    /// The bug: hovering a row opened its submenu, but the instant the pointer
    /// left that row's own rect on the way into the flyout, the submenu closed
    /// and the user could never reach "Accessories > Accessibility".
    #[test]
    fn the_submenu_survives_travelling_from_its_row_into_its_flyout() {
        let rows = row_points();
        let mut state = StartMenuState::default();
        let row = point_that_opens(&rows, Sub::AllPrograms);
        frame(&mut state, Some(row));
        assert_eq!(
            state.open,
            Some(Sub::AllPrograms),
            "hovering the row must open it"
        );

        // The pointer leaves the row and crosses into the flyout.
        let flyout = state
            .submenu_rect
            .expect("an open All Programs has a flyout");
        assert!(
            !flyout.contains(row),
            "the flyout must be beside the row, not under the cursor"
        );
        let gap = Pos2::new((row.x + flyout.left()) / 2.0, flyout.center().y);
        frame(&mut state, Some(gap));
        assert_eq!(
            state.open,
            Some(Sub::AllPrograms),
            "the gap between row and flyout must not close it"
        );

        // Now inside the flyout, hovering a nested subcategory row.
        let nested = Pos2::new(flyout.center().x, flyout.top() + 60.0);
        frame(&mut state, Some(nested));
        assert_eq!(
            state.open,
            Some(Sub::AllPrograms),
            "hovering inside the flyout must not close it"
        );

        // And one more frame still inside: the flyout is stable.
        frame(&mut state, Some(nested));
        assert_eq!(
            state.open,
            Some(Sub::AllPrograms),
            "the flyout must stay open while the pointer stays inside"
        );
    }

    /// Leaving for somewhere unrelated still closes it, so the fix did not turn
    /// the submenu into something you cannot dismiss.
    #[test]
    fn moving_away_closes_the_submenu() {
        let rows = row_points();
        let mut state = StartMenuState::default();
        let row = point_that_opens(&rows, Sub::AllPrograms);
        frame(&mut state, Some(row));
        assert_eq!(state.open, Some(Sub::AllPrograms));

        // Far away on the desktop: over neither the panel nor the flyout.
        frame(&mut state, Some(Pos2::new(900.0, 100.0)));
        assert_eq!(state.open, None, "leaving the menu must close the submenu");
    }

    /// The other rows keep working: the fix is about travel, not about one row.
    #[test]
    fn every_submenu_row_opens_and_closes_on_its_own() {
        let rows = row_points();
        for wanted in [Sub::AllPrograms, Sub::Recent, Sub::ConnectTo] {
            let mut state = StartMenuState::default();
            let point = point_that_opens(&rows, wanted);
            frame(&mut state, Some(point));
            assert_eq!(state.open, Some(wanted));
            frame(&mut state, Some(Pos2::new(950.0, 60.0)));
            assert_eq!(state.open, None, "{wanted:?} did not close");
        }
    }
}
