//! Help and Support Center (`helpctr.exe`).
//!
//! Ported directly from Reborn XP's `js/apps/help.js` and
//! `res/sites/helpUI/index.html`: the navigation bar (Back, Forward, Home), the
//! gradient header with its Search box, and the two-column body
//! ("Pick a Help topic" beside the selected topic and "Did you know?" trivia).
//!
//! The module owns only the presented text and which topic is selected. It
//! reads no files and spawns nothing; every topic body is a constant here.

use egui::{Align2, Color32, FontId, Id, Pos2, Rect, Sense, Stroke, Vec2};

use crate::apps::{AppCtx, XpApp};
use crate::ui::fonts;
use crate::ui::theme;

/// Height of the navigation strip along the top.
const NAV_H: f32 = 32.0;
/// Height of the green-to-blue header banner.
const BANNER_H: f32 = 60.0;
/// Width of the Search field inside the banner.
const SEARCH_W: f32 = 160.0;
/// Width of the topic column on the left.
const LEFT_W: f32 = 260.0;

/// The Help and Support Center's window state.
pub struct HelpCenter {
    /// Live contents of the banner's Search field.
    pub search_query: String,
    /// Index into [`TOPICS`] of the topic shown on the right.
    pub selected_topic: usize,
}

impl Default for HelpCenter {
    /// Opens on the first topic with an empty search field.
    fn default() -> Self {
        Self {
            search_query: String::new(),
            selected_topic: 0,
        }
    }
}

/// The help topics, as `(title, one-line description)` pairs, in list order.
///
/// The order is the visible order of the left column, and indexes into it are
/// what [`HelpCenter::selected_topic`] stores, so it must not be reshuffled.
const TOPICS: [(&str, &str); 5] = [
    (
        "What's new in WineXP",
        "Learn about native Rust WineXP features, self-updater, and updates.",
    ),
    (
        "Using Files and Folders (Wine C:\\)",
        "How C:\\ maps to your actual ~/.wine/drive_c prefix.",
    ),
    (
        "Customizing Your Desktop",
        "Change themes, wallpaper, desktop icons, and resolution.",
    ),
    (
        "Running Windows Applications",
        "Launch Windows .exe executables and configure Wine settings.",
    ),
    (
        "Included Applications",
        "Overview of stock XP apps: Command Prompt, Notepad, Paint, Regedit, and more.",
    ),
];

/// The rotating "Did you know?" tips under every topic body.
const DID_YOU_KNOW: [&str; 4] = [
    "Right-click the desktop to change wallpaper and settings in Display Properties.",
    "Your C:\\ drive directly accesses your host Wine prefix with full read/write access.",
    "The Command Prompt includes Wine passthrough for running real Windows commands like ipconfig.",
    "Press Alt+Tab at any time to switch between running windows.",
];

impl XpApp for HelpCenter {
    /// The center's default window size.
    fn natural_size(&self) -> Option<Vec2> {
        Some(Vec2::new(800.0, 550.0))
    }

    /// Draws the four bands of the window in paint order.
    ///
    /// The body columns are derived from the banner's bottom edge, so the
    /// banner has to be measured before the columns can be split.
    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        let area = ctx.content_rect;
        let nav_rect = draw_navigation(ui, area);
        let banner_rect = draw_banner(ui, area, nav_rect);
        self.draw_search(ui, banner_rect);

        let body = Rect::from_min_max(Pos2::new(area.left(), banner_rect.bottom()), area.max);
        let left = Rect::from_min_max(body.min, Pos2::new(body.left() + LEFT_W, body.bottom()));
        let right = Rect::from_min_max(Pos2::new(left.right(), body.top()), body.max);
        self.draw_left_pane(ui, left);
        self.draw_right_pane(ui, right);
    }
}

impl HelpCenter {
    /// Draws the banner's Search field, with its placeholder while empty.
    fn draw_search(&mut self, ui: &mut egui::Ui, banner: Rect) {
        let rect = Rect::from_min_size(
            Pos2::new(banner.right() - SEARCH_W - 20.0, banner.center().y - 11.0),
            Vec2::new(SEARCH_W, 22.0),
        );
        ui.painter().rect_filled(rect, 0.0, Color32::WHITE);
        theme::bevel(
            ui.painter(),
            rect,
            theme::rgb(0x808080),
            theme::rgb(0xffffff),
        );
        if self.search_query.is_empty() {
            ui.painter().text(
                Pos2::new(rect.left() + 6.0, rect.center().y),
                Align2::LEFT_CENTER,
                "Search...",
                FontId::proportional(11.0),
                theme::rgb(0x888888),
            );
        }
        ui.put(
            rect.shrink2(Vec2::new(3.0, 2.0)),
            egui::TextEdit::singleline(&mut self.search_query)
                .font(FontId::proportional(11.0))
                .frame(egui::Frame::NONE)
                .desired_width(rect.width()),
        );
    }

    /// Draws the topic column and records the row the user picked.
    fn draw_left_pane(&mut self, ui: &mut egui::Ui, left: Rect) {
        theme::vgrad(
            ui.painter(),
            left,
            theme::rgb(0xddebf9),
            theme::rgb(0xc5daf2),
        );
        ui.painter().line_segment(
            [left.right_top(), left.right_bottom()],
            Stroke::new(1.0, theme::rgb(0x90a8c8)),
        );
        let mut y = left.top() + 16.0;
        ui.painter().text(
            Pos2::new(left.left() + 16.0, y),
            Align2::LEFT_TOP,
            "Pick a Help topic",
            fonts::bold(13.0),
            theme::rgb(0x003399),
        );
        y += 26.0;

        for (index, (title, _)) in TOPICS.iter().enumerate() {
            let row = Rect::from_min_size(
                Pos2::new(left.left() + 12.0, y),
                Vec2::new(left.width() - 24.0, 24.0),
            );
            if self.draw_topic_row(ui, row, index, title) {
                self.selected_topic = index;
            }
            y += 26.0;
        }
    }

    /// Draws one topic row and reports whether it was clicked.
    fn draw_topic_row(&self, ui: &mut egui::Ui, row: Rect, index: usize, title: &str) -> bool {
        let response = ui.interact(row, Id::new(("help-topic", index)), Sense::click());
        let selected = self.selected_topic == index;
        if selected {
            ui.painter().rect_filled(row, 2.0, theme::rgb(0x316ac5));
        } else if response.hovered() {
            ui.painter().rect_filled(row, 2.0, theme::rgb(0xeef5fc));
        }
        let color = if selected {
            Color32::WHITE
        } else {
            theme::rgb(0x002060)
        };
        ui.painter().text(
            Pos2::new(row.left() + 6.0, row.center().y),
            Align2::LEFT_CENTER,
            format!("\u{2022} {}", title),
            FontId::proportional(11.0),
            color,
        );
        response.clicked()
    }

    /// Draws the selected topic and the tips beneath it.
    fn draw_right_pane(&self, ui: &mut egui::Ui, right: Rect) {
        ui.painter().rect_filled(right, 0.0, Color32::WHITE);
        let mut y = right.top() + 20.0;
        let x = right.left() + 24.0;
        let (title, description) = TOPICS[self.selected_topic];

        ui.painter().text(
            Pos2::new(x, y),
            Align2::LEFT_TOP,
            title,
            fonts::bold(16.0),
            theme::rgb(0x003399),
        );
        y += 30.0;
        ui.painter().text(
            Pos2::new(x, y),
            Align2::LEFT_TOP,
            description,
            FontId::proportional(12.0),
            Color32::BLACK,
        );
        y += 40.0;

        ui.painter().line_segment(
            [Pos2::new(x, y), Pos2::new(right.right() - 24.0, y)],
            Stroke::new(1.0, theme::rgb(0xe0e0e0)),
        );
        y += 16.0;

        ui.painter().text(
            Pos2::new(x, y),
            Align2::LEFT_TOP,
            "Did you know?",
            fonts::bold(14.0),
            theme::rgb(0x003399),
        );
        y += 24.0;
        for tip in DID_YOU_KNOW {
            ui.painter().text(
                Pos2::new(x + 8.0, y),
                Align2::LEFT_TOP,
                format!("\u{25aa} {}", tip),
                FontId::proportional(11.0),
                theme::rgb(0x333333),
            );
            y += 22.0;
        }
    }
}

/// Draws the Back/Forward/Home strip and returns its rectangle.
fn draw_navigation(ui: &mut egui::Ui, area: Rect) -> Rect {
    let nav = Rect::from_min_size(area.min, Vec2::new(area.width(), NAV_H));
    ui.painter().rect_filled(nav, 0.0, theme::rgb(0xece9d8));
    ui.painter().line_segment(
        [nav.left_bottom(), nav.right_bottom()],
        Stroke::new(1.0, theme::rgb(0xa0a0a0)),
    );
    let mut x = nav.left() + 8.0;
    for (label, disabled) in [
        ("\u{25c0} Back", false),
        ("Forward \u{25b6}", true),
        ("\u{1f3e0} Home", false),
    ] {
        let rect = Rect::from_min_size(Pos2::new(x, nav.top() + 4.0), Vec2::new(65.0, 24.0));
        draw_nav_button(ui, rect, label, disabled);
        x += 70.0;
    }
    nav
}

/// Draws one navigation button, greying it out when it is disabled.
fn draw_nav_button(ui: &mut egui::Ui, rect: Rect, label: &str, disabled: bool) {
    let response = ui.interact(rect, Id::new(("help-nav", label)), Sense::click());
    if !disabled && response.hovered() {
        ui.painter().rect_filled(rect, 2.0, theme::rgb(0xffffff));
        theme::bevel(
            ui.painter(),
            rect,
            theme::rgb(0xffffff),
            theme::rgb(0x808080),
        );
    }
    let color = if disabled {
        theme::rgb(0x888888)
    } else {
        Color32::BLACK
    };
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(11.0),
        color,
    );
}

/// Draws the green-to-blue header banner and returns its rectangle.
fn draw_banner(ui: &mut egui::Ui, area: Rect, nav: Rect) -> Rect {
    let banner = Rect::from_min_size(
        Pos2::new(area.left(), nav.bottom()),
        Vec2::new(area.width(), BANNER_H),
    );
    // Authentic XP Help gradient: olive green fading into XP blue.
    theme::hgrad(
        ui.painter(),
        banner,
        theme::rgb(0x6ca36a),
        theme::rgb(0x3868a8),
    );
    ui.painter().text(
        Pos2::new(banner.left() + 20.0, banner.top() + 14.0),
        Align2::LEFT_TOP,
        "Help and Support Center",
        fonts::bold(18.0),
        Color32::WHITE,
    );
    ui.painter().text(
        Pos2::new(banner.left() + 20.0, banner.top() + 38.0),
        Align2::LEFT_TOP,
        "WineXP Professional Edition",
        FontId::proportional(11.0),
        theme::rgb(0xd2e4f8),
    );
    banner
}
