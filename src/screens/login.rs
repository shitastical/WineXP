//! XP Welcome / logon screens, ported from `Cyanoxide/react-xp` (`Login`) with
//! multi-user + password behaviour from Reborn XP / Alena0490.
//!
//! Colours/metrics from `Login.module.scss`: page `#24319f`, band `#627dd5`
//! with a `#9ab2ea` radial glow, `#bbcdf5` top rule, `#ea9b4c` bottom rule,
//! `#89a1e3` separator; user tile highlights `#2041a0` with a `#fae14b` avatar
//! border on hover.

use egui::{Align2, Color32, FontId, Id, Painter, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2};

use crate::core::accounts::Account;
use crate::ui::assets::Assets;
use crate::ui::fonts;
use crate::ui::theme;

/// Which logon sub-screen is showing.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LoginStage {
    /// Big centred "Welcome".
    Welcome,
    /// User list / password entry.
    Logon,
    /// "Loading your personal settings...".
    LoggingIn,
}

/// What the user did on the logon screen.
pub enum LoginEvent {
    /// Clicked the account at this index.
    Select(usize),
    /// Pressed the green arrow / Enter with a password typed.
    Submit,
    TurnOff,
}

/// The page behind the band, `#24319f`.
const PAGE_BG: Color32 = theme::rgb(0x24319f);

/// The lighter horizontal band that carries the whole logon composition.
const BAND_BG: Color32 = theme::rgb(0x627dd5);

/// The highlight behind a hovered or selected user tile.
const USER_HOVER: Color32 = theme::rgb(0x2041a0);

/// The pale rule along the band's top edge.
const RULE_TOP: Color32 = theme::rgb(0xbbcdf5);

/// The warm rule along the band's bottom edge.
const RULE_BOTTOM: Color32 = theme::rgb(0xea9b4c);

/// The vertical divider between the details column and the user list.
const SEPARATOR: Color32 = theme::rgb(0x89a1e3);

/// Width of one user tile in the list.
const TILE_W: f32 = 360.0;

/// Height of one user tile, including its avatar.
const TILE_H: f32 = 66.0;

/// Vertical gap between user tiles.
const TILE_GAP: f32 = 8.0;

/// Who the logon screen is acting for: the accounts, the chosen tile, and the
/// password entry that belongs to it.
///
/// Exists because every section of the screen reads the same four facts while
/// only the details column writes one of them; bundling them keeps the sections
/// from each threading six arguments through the caller.
pub struct LoginSubject<'a> {
    /// Which logon sub-screen is showing.
    pub stage: LoginStage,
    /// Every account tile, in list order.
    pub accounts: &'a [Account],
    /// The account whose password is being entered, if one is chosen.
    pub selected: Option<usize>,
    /// The password buffer, owned by the caller so it survives between frames.
    pub password: &'a mut String,
    /// Whether the last logon attempt was rejected.
    pub error: bool,
}

/// Renders the logon screen.
///
/// `subject` carries the account list, the chosen entry, and the password
/// buffer that entry edits. Returns the event the user produced this frame, or
/// `None` while they are still deciding.
pub fn render(
    ui: &mut Ui,
    assets: &mut Assets,
    screen: Rect,
    mut subject: LoginSubject<'_>,
) -> Option<LoginEvent> {
    let band = draw_backdrop(ui.painter(), screen);

    // XP shows nothing but the welcome word until a tile is chosen, so the
    // separator, list, and footer are all skipped on this stage.
    if subject.stage == LoginStage::Welcome {
        draw_welcome(ui, band);
        return None;
    }

    let mut event = draw_details(ui, assets, band, &mut subject);
    draw_separator(ui.painter(), band);

    event = draw_user_list(
        ui,
        assets,
        band,
        subject.stage,
        subject.accounts,
        subject.selected,
    )
    .or(event);
    event = draw_footer(ui, assets, screen, band).or(event);
    event
}

/// Paints the page colour, the band, its glow and its two rules.
///
/// Returns the band's rectangle, which every other section is positioned from.
fn draw_backdrop(painter: &Painter, screen: Rect) -> Rect {
    painter.rect_filled(screen, 0.0, PAGE_BG);

    let band_height = screen.height() * 6.0 / 7.0;
    let band = Rect::from_min_size(
        Pos2::new(screen.left(), screen.center().y - band_height / 2.0),
        Vec2::new(screen.width(), band_height),
    );
    painter.rect_filled(band, 0.0, BAND_BG);

    theme::radial(
        painter,
        Pos2::new(
            band.left() + band.width() * 0.12,
            band.top() + band.height() * 0.12,
        ),
        band.width() * 0.35,
        Color32::from_rgba_unmultiplied(0x9a, 0xb2, 0xea, 150),
        Color32::TRANSPARENT,
    );

    gradient_rule(
        painter,
        Rect::from_min_size(band.min, Vec2::new(band.width(), 3.0)),
        &[
            (0.0, Color32::TRANSPARENT),
            (0.4, RULE_TOP),
            (1.0, Color32::TRANSPARENT),
        ],
    );
    gradient_rule(
        painter,
        Rect::from_min_size(
            Pos2::new(band.left(), band.bottom()),
            Vec2::new(band.width(), 3.0),
        ),
        &[
            (0.0, Color32::TRANSPARENT),
            (0.2, RULE_BOTTOM),
            (1.0, Color32::TRANSPARENT),
        ],
    );

    band
}

/// Paints a horizontal edge rule from its colour stops.
fn gradient_rule(painter: &Painter, rect: Rect, stops: &[(f32, Color32)]) {
    theme::gradient(painter, rect, stops, false);
}

/// The oversized "Welcome" word shown before any account is chosen.
fn draw_welcome(ui: &Ui, band: Rect) {
    ui.painter().text(
        Pos2::new(band.left() + 64.0, band.center().y),
        Align2::LEFT_CENTER,
        "Welcome",
        fonts::bold(80.0),
        Color32::WHITE,
    );
}

/// Draws the left-hand column: the selected account, its password box, or the
/// XP logo prompt when nothing is selected.
fn draw_details(
    ui: &mut Ui,
    assets: &mut Assets,
    band: Rect,
    subject: &mut LoginSubject<'_>,
) -> Option<LoginEvent> {
    let details_right = band.center().x - 40.0;

    if subject.stage == LoginStage::LoggingIn {
        text_right(
            ui,
            details_right,
            band.center().y,
            "Welcome",
            fonts::bold(72.0),
        );
        return None;
    }

    let Some(index) = subject
        .selected
        .filter(|index| *index < subject.accounts.len())
    else {
        draw_logo_prompt(ui, assets, band, details_right);
        return None;
    };

    draw_password_entry(
        ui,
        band,
        details_right,
        &subject.accounts[index],
        &mut *subject.password,
        subject.error,
    )
}

/// The idle prompt: the XP logotype over "click your user name".
fn draw_logo_prompt(ui: &mut Ui, assets: &mut Assets, band: Rect, details_right: f32) {
    let logo = Rect::from_min_size(
        Pos2::new(details_right - 150.0, band.center().y - 150.0),
        Vec2::splat(150.0),
    );
    assets.image_fit(ui.painter(), "login/logo__windows_xp.png", logo);

    text_right(
        ui,
        details_right,
        band.center().y + 30.0,
        "To begin, click your user name",
        FontId::proportional(24.0),
    );
}

/// Draws the chosen account's name, password field, go button, and error hint.
///
/// The field requests focus every frame, matching XP's behaviour of placing the
/// caret in the password box as soon as the user is chosen.
fn draw_password_entry(
    ui: &mut Ui,
    band: Rect,
    details_right: f32,
    account: &Account,
    password: &mut String,
    error: bool,
) -> Option<LoginEvent> {
    text_right(
        ui,
        details_right,
        band.center().y - 60.0,
        &account.name,
        fonts::bold(30.0),
    );
    text_right(
        ui,
        details_right,
        band.center().y - 24.0,
        "Type your password",
        FontId::proportional(18.0),
    );

    let box_rect = password_box(band, details_right);
    draw_password_field(ui, box_rect, password, error);

    let arrow = Rect::from_center_size(
        Pos2::new(box_rect.right() + 22.0, box_rect.center().y),
        Vec2::splat(26.0),
    );
    let submitted = green_arrow(ui, arrow);
    if error {
        draw_password_error(ui, box_rect, details_right);
    }

    submitted.then_some(LoginEvent::Submit)
}

/// The white password field, positioned under the account name.
fn password_box(band: Rect, details_right: f32) -> Rect {
    Rect::from_min_size(
        Pos2::new(details_right - 220.0, band.center().y + 6.0),
        Vec2::new(190.0, 26.0),
    )
}

/// Paints the field's frame and hosts the masked text edit.
///
/// The border is red after a failed logon and blue otherwise, which is the only
/// visual difference between the two states in XP.
fn draw_password_field(ui: &mut Ui, box_rect: Rect, password: &mut String, error: bool) {
    ui.painter().rect_filled(box_rect, 0.0, Color32::WHITE);
    ui.painter().rect_stroke(
        box_rect,
        0.0,
        Stroke::new(
            1.0,
            if error {
                theme::rgb(0xc00000)
            } else {
                theme::rgb(0x7a7aff)
            },
        ),
        egui::StrokeKind::Inside,
    );

    let inner = box_rect.shrink(3.0);
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            let response = ui.add(
                egui::TextEdit::singleline(password)
                    .password(true)
                    .font(FontId::proportional(14.0))
                    .frame(egui::Frame::NONE)
                    .desired_width(inner.width()),
            );
            // XP focuses the password box as soon as the user is chosen.
            response.request_focus();
        },
    );
}

/// The "did you forget" hint under a rejected password.
fn draw_password_error(ui: &Ui, box_rect: Rect, details_right: f32) {
    ui.painter().text(
        Pos2::new(details_right, box_rect.bottom() + 18.0),
        Align2::RIGHT_CENTER,
        "Did you forget your password?",
        FontId::proportional(13.0),
        Color32::from_gray(220),
    );
}

/// The vertical hairline between the details column and the user list.
fn draw_separator(painter: &Painter, band: Rect) {
    theme::gradient(
        painter,
        Rect::from_min_size(
            Pos2::new(band.center().x, band.top() + band.height() * 0.15),
            Vec2::new(3.0, band.height() * 0.7),
        ),
        &[
            (0.0, Color32::TRANSPARENT),
            (0.5, SEPARATOR),
            (1.0, Color32::TRANSPARENT),
        ],
        true,
    );
}

/// Draws every account tile and reports the one the user clicked.
///
/// The tiles are vertically centred as a group, so an empty list still reserves
/// one row and keeps the composition from jumping.
fn draw_user_list(
    ui: &mut Ui,
    assets: &mut Assets,
    band: Rect,
    stage: LoginStage,
    accounts: &[Account],
    selected: Option<usize>,
) -> Option<LoginEvent> {
    let count = accounts.len().max(1);
    let pitch = TILE_H + TILE_GAP;
    let mut y = band.center().y - (count as f32 * pitch) / 2.0;
    let mut event = None;

    for (index, account) in accounts.iter().enumerate() {
        let tile = Rect::from_min_size(
            Pos2::new(band.center().x + 40.0, y),
            Vec2::new(TILE_W, TILE_H),
        );
        let clicked = draw_user_tile(
            ui,
            assets,
            TileSpec {
                tile,
                index,
                account,
                is_selected: selected == Some(index),
            },
            stage,
        );
        if clicked {
            event = Some(LoginEvent::Select(index));
        }
        y += pitch;
    }

    event
}

/// One tile in the user list: where it sits, which account it shows, and
/// whether that account is the current choice.
struct TileSpec<'a> {
    /// The tile's rectangle in the list.
    tile: Rect,
    /// The account's position in the list, also its widget id.
    index: usize,
    /// The account drawn inside the tile.
    account: &'a Account,
    /// Whether this is the account the user is logging on as.
    is_selected: bool,
}

/// Draws one account tile: avatar, border, name, and the loading caption.
///
/// Returns whether the tile was clicked. A tile is inert while the previous
/// logon is still completing, so a stray click cannot start a second one.
fn draw_user_tile(ui: &mut Ui, assets: &mut Assets, spec: TileSpec<'_>, stage: LoginStage) -> bool {
    let tile = spec.tile;
    let response = ui.interact(tile, Id::new(("logon-user", spec.index)), Sense::click());
    let hovered = response.hovered() && stage != LoginStage::LoggingIn;

    if hovered || spec.is_selected {
        ui.painter().rect_filled(tile, 12.0, USER_HOVER);
    }

    let avatar = Rect::from_min_size(
        Pos2::new(tile.left() + 9.0, tile.center().y - 22.0),
        Vec2::splat(44.0),
    );
    let border = if hovered || spec.is_selected {
        theme::rgb(0xfae14b)
    } else {
        theme::rgb(0xced6e9)
    };
    ui.painter().rect_filled(avatar.expand(3.5), 5.0, border);
    assets.image_fit(ui.painter(), &spec.account.avatar, avatar);

    ui.painter().text(
        Pos2::new(avatar.right() + 16.0, tile.center().y),
        Align2::LEFT_CENTER,
        &spec.account.name,
        fonts::bold(22.0),
        Color32::WHITE,
    );

    if stage == LoginStage::LoggingIn && spec.is_selected {
        draw_loading_caption(ui, avatar);
    }

    response.clicked() && stage != LoginStage::LoggingIn
}

/// The "Loading your personal settings..." line under the active tile's name.
fn draw_loading_caption(ui: &Ui, avatar: Rect) {
    ui.painter().text(
        Pos2::new(avatar.right() + 16.0, avatar.center().y + 20.0),
        Align2::LEFT_CENTER,
        "Loading your personal settings...",
        fonts::bold(13.0),
        theme::rgb(0x102f96),
    );
}

/// Draws the shutdown corner and the account-management hint.
///
/// The hint is fixed copy rather than a link: the logon screen in XP points to
/// Control Panel instead of offering account editing directly.
fn draw_footer(ui: &mut Ui, assets: &mut Assets, screen: Rect, band: Rect) -> Option<LoginEvent> {
    let y = band.bottom() + 44.0;
    let max_width = 900.0_f32.min(screen.width() - 80.0);
    let left = screen.center().x - max_width / 2.0;

    let icon = Rect::from_min_size(Pos2::new(left, y - 11.0), Vec2::splat(22.0));
    assets.image_fit(ui.painter(), "login/icon__shut_down--large.png", icon);

    let button = Rect::from_min_size(Pos2::new(left - 8.0, y - 20.0), Vec2::new(230.0, 40.0));
    let response = ui.interact(button, Id::new("login-shutoff"), Sense::click());

    ui.painter().text(
        Pos2::new(left + 30.0, y),
        Align2::LEFT_CENTER,
        "Turn off Computer",
        fonts::bold(24.0),
        Color32::WHITE,
    );
    ui.painter().text(
        Pos2::new(left + 300.0, y),
        Align2::LEFT_CENTER,
        "After you log on, you can add or change accounts. Just go to Control Panel and click User Accounts.",
        FontId::proportional(15.0),
        Color32::WHITE,
    );

    response.clicked().then_some(LoginEvent::TurnOff)
}

/// Draws right-aligned white text at `right`, on the band's baseline `y`.
fn text_right(ui: &Ui, right: f32, y: f32, text: &str, font: FontId) {
    ui.painter().text(
        Pos2::new(right, y),
        Align2::RIGHT_CENTER,
        text,
        font,
        Color32::WHITE,
    );
}

/// A glossy green "go" button with a white arrow (XP logon).
///
/// Returns whether it was clicked; the caller turns that into a logon attempt.
fn green_arrow(ui: &mut Ui, rect: Rect) -> bool {
    let center = rect.center();
    ui.painter()
        .circle_filled(center, rect.width() / 2.0, theme::rgb(0x0a7d2c));
    ui.painter()
        .circle_filled(center, rect.width() / 2.0 - 2.0, theme::rgb(0x3fae4a));
    ui.painter().add(Shape::convex_polygon(
        vec![
            Pos2::new(center.x + 6.0, center.y),
            Pos2::new(center.x - 4.0, center.y - 6.0),
            Pos2::new(center.x - 4.0, center.y + 6.0),
        ],
        Color32::WHITE,
        Stroke::NONE,
    ));

    ui.interact(rect, Id::new("logon-go"), Sense::click())
        .clicked()
}
