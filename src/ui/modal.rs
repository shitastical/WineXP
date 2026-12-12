//! The "Turn Off Computer" / "Log Off Windows" modal. Transcribed from
//! `WinXP/Modal`.
//!
//! The dialog is drawn as an overlay rather than an egui window: it dims the
//! whole screen behind it, owns keyboard focus by being painted last, and
//! reports one [`ModalAction`] when the user commits.

use egui::{Align2, Color32, FontId, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};

use crate::ui::assets::Assets;
use crate::ui::theme;

/// Which modal is being shown.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PowerState {
    /// The initial "what do you want to do" state.
    Start,
    /// "Log Off Windows": offers Switch User and Log Off.
    LogOff,
    /// "Turn off computer": offers Stand By, Turn Off and Restart.
    TurnOff,
}

/// What the user chose in the modal.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ModalAction {
    /// Dismiss the modal and return to the desktop.
    Cancel,
    /// Suspend the session.
    StandBy,
    /// Shut the machine down.
    TurnOff,
    /// Restart the session.
    Restart,
    /// End the current user's session.
    LogOff,
    /// Start the logon screen again for another user.
    SwitchUser,
}

/// One circular power button in the modal's content area.
struct PowerButton {
    /// Caption drawn under the circle.
    label: &'static str,
    /// Asset path; empty means "draw the fallback glyph".
    icon: &'static str,
    /// Action reported when the button is clicked.
    action: ModalAction,
    /// Base circle colour, warmed slightly on hover.
    colour: Color32,
}

/// Width of the modal panel in points, fixed by the original composition.
const PANEL_WIDTH: f32 = 310.0;
/// Height of the modal panel in points.
const PANEL_HEIGHT: f32 = 196.0;
/// Height of the blue header strip.
const HEADER_HEIGHT: f32 = 42.0;
/// Height of the blue footer strip holding Cancel.
const FOOTER_HEIGHT: f32 = 42.0;
/// Radius of a power button's circular bevel.
const BUTTON_RADIUS: f32 = 17.0;

/// Draws the darkened overlay + modal box. `progress` is 0..1 over the 5s fade.
///
/// Returns `None` while the user is still deciding, so the caller can keep the
/// modal on screen without extra state.
pub fn render(
    ui: &mut egui::Ui,
    assets: &mut Assets,
    screen: Rect,
    mode: PowerState,
    progress: f32,
) -> Option<ModalAction> {
    draw_backdrop(ui, screen, progress);

    let panel = panel_rect(screen);
    paint_panel(ui, panel);
    draw_header(ui, assets, panel, mode);

    let content = draw_content(ui, panel);
    let action = draw_power_buttons(ui, assets, content, mode);
    draw_footer(ui, panel, action)
}

/// Dims the desktop behind the modal.
///
/// The original applies `filter: brightness(0.6) grayscale(1)` over five
/// seconds. egui has no post-processing filter, so we approximate the effect
/// with a dark veil that fades in over the same interval.
fn draw_backdrop(ui: &egui::Ui, screen: Rect, progress: f32) {
    let alpha = (progress.clamp(0.0, 1.0) * 0.42 * 255.0) as u8;
    let veil = Color32::from_rgba_unmultiplied(60, 60, 60, alpha);
    ui.painter().rect_filled(screen, 0.0, veil);
}

/// Places the panel horizontally centred and a third of the way down.
fn panel_rect(screen: Rect) -> Rect {
    let x = screen.left() + (screen.width() - PANEL_WIDTH) / 2.0;
    let y = screen.top() + screen.height() * 0.3;
    Rect::from_min_size(Pos2::new(x, y), Vec2::new(PANEL_WIDTH, PANEL_HEIGHT))
}

/// Fills the panel body and draws its outer hairline.
fn paint_panel(ui: &egui::Ui, panel: Rect) {
    ui.painter().rect_filled(panel, 0.0, theme::rgb(0x092178));
    ui.painter().rect_stroke(
        panel,
        0.0,
        Stroke::new(1.0, Color32::BLACK),
        StrokeKind::Outside,
    );
}

/// Draws the blue title strip with its caption and Windows logo.
fn draw_header(ui: &egui::Ui, assets: &mut Assets, panel: Rect, mode: PowerState) {
    let header = Rect::from_min_size(panel.min, Vec2::new(PANEL_WIDTH, HEADER_HEIGHT));
    ui.painter().rect_filled(header, 0.0, theme::rgb(0x092178));
    ui.painter().text(
        Pos2::new(header.left() + 10.0, header.center().y),
        Align2::LEFT_CENTER,
        header_label(mode),
        FontId::proportional(17.0),
        Color32::WHITE,
    );

    let logo = Rect::from_min_size(
        Pos2::new(header.right() - 55.0, header.center().y - 15.0),
        Vec2::new(50.0, 30.0),
    );
    assets.image_fit(ui.painter(), "windowsIcons/windows-off.png", logo);
}

/// The caption shown in the header for each modal variant.
fn header_label(mode: PowerState) -> &'static str {
    if mode == PowerState::TurnOff {
        "Turn off computer"
    } else {
        "Log Off Windows"
    }
}

/// Draws the blue gradient body and returns its rect for button placement.
fn draw_content(ui: &egui::Ui, panel: Rect) -> Rect {
    let content = Rect::from_min_size(
        Pos2::new(panel.left(), panel.top() + HEADER_HEIGHT),
        Vec2::new(PANEL_WIDTH, PANEL_HEIGHT - HEADER_HEIGHT - FOOTER_HEIGHT),
    );
    let painter = ui.painter();

    // Two mirrored horizontal gradients give the body its XP blue sheen.
    theme::hgrad(painter, content, theme::rgb(0x3349e0), theme::rgb(0x617ee6));
    let right_half = Rect::from_min_size(
        Pos2::new(content.right() - PANEL_WIDTH / 2.0, content.top()),
        Vec2::new(PANEL_WIDTH / 2.0, content.height()),
    );
    theme::hgrad(
        painter,
        right_half,
        theme::rgb(0x617ee6),
        theme::rgb(0x3349e0),
    );

    painter.line_segment(
        [content.left_top(), content.right_top()],
        Stroke::new(2.0, Color32::from_rgba_unmultiplied(255, 255, 255, 77)),
    );
    content
}

/// The buttons shown for each modal variant, left to right.
///
/// Turn Off Computer offers Stand By / Turn Off / Restart; Log Off Windows
/// offers Switch User / Log Off. Colours follow XP's yellow, red and green
/// semantics rather than a theme token.
fn power_buttons(mode: PowerState) -> Vec<PowerButton> {
    if mode == PowerState::TurnOff {
        return vec![
            PowerButton {
                label: "Stand By",
                icon: "",
                action: ModalAction::StandBy,
                colour: theme::rgb(0xe5a00d),
            },
            PowerButton {
                label: "Turn Off",
                icon: "windowsIcons/310(32x32).png",
                action: ModalAction::TurnOff,
                colour: theme::rgb(0xdc382b),
            },
            PowerButton {
                label: "Restart",
                icon: "windowsIcons/restart.ico",
                action: ModalAction::Restart,
                colour: theme::rgb(0x32a832),
            },
        ];
    }

    vec![
        PowerButton {
            label: "Switch User",
            icon: "windowsIcons/290.png",
            action: ModalAction::SwitchUser,
            colour: theme::rgb(0x32a832),
        },
        PowerButton {
            label: "Log Off",
            icon: "windowsIcons/546(32x32).png",
            action: ModalAction::LogOff,
            colour: theme::rgb(0xe5a00d),
        },
    ]
}

/// Lays the buttons out evenly across the content area.
fn draw_power_buttons(
    ui: &mut egui::Ui,
    assets: &mut Assets,
    content: Rect,
    mode: PowerState,
) -> Option<ModalAction> {
    let buttons = power_buttons(mode);
    let count = buttons.len() as f32;
    let mut action = None;

    for (index, button) in buttons.iter().enumerate() {
        let fraction = (index as f32 + 0.5) / count;
        let x = content.left() + 25.0 + (content.width() - 50.0) * fraction;
        let center = Pos2::new(x, content.top() + 45.0);
        action = draw_power_button(ui, assets, button, center).or(action);
    }

    action
}

/// Draws one circular button and reports a click on it.
fn draw_power_button(
    ui: &mut egui::Ui,
    assets: &mut Assets,
    button: &PowerButton,
    center: Pos2,
) -> Option<ModalAction> {
    // The hit area is deliberately taller than the circle: XP lights the button
    // as soon as the pointer is near the icon.
    let hit = Rect::from_center_size(Pos2::new(center.x, center.y + 7.0), Vec2::new(72.0, 78.0));
    let response = ui.interact(hit, Id::new(("modal-btn", button.label)), Sense::click());
    let background = if response.hovered() {
        lighten(button.colour, 25)
    } else {
        button.colour
    };

    draw_bevel(ui, center, background);
    draw_button_glyph(ui, assets, button, center, background);
    ui.painter().text(
        Pos2::new(center.x, center.y + 24.0),
        Align2::CENTER_TOP,
        button.label,
        crate::ui::fonts::bold(11.0),
        Color32::WHITE,
    );

    response.clicked().then_some(button.action)
}

/// Draws the filled circle plus its light and dark bevel rings.
fn draw_bevel(ui: &egui::Ui, center: Pos2, background: Color32) {
    let painter = ui.painter();
    painter.circle_filled(center, BUTTON_RADIUS, background);
    painter.circle_stroke(
        center,
        BUTTON_RADIUS,
        Stroke::new(1.5, Color32::from_rgba_unmultiplied(255, 255, 255, 180)),
    );
    painter.circle_stroke(
        center,
        BUTTON_RADIUS + 1.0,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(0, 0, 0, 100)),
    );
}

/// Draws the icon inside a power button, or the Stand By crescent.
///
/// Stand By has no asset in the XP art set, so it is drawn: a white disc with
/// a second disc knocked out of it by the button's own colour.
fn draw_button_glyph(
    ui: &egui::Ui,
    assets: &mut Assets,
    button: &PowerButton,
    center: Pos2,
    background: Color32,
) {
    if !button.icon.is_empty() {
        let image = Rect::from_center_size(center, Vec2::splat(22.0));
        assets.image(ui.painter(), button.icon, image);
        return;
    }
    if button.action != ModalAction::StandBy {
        return;
    }

    let painter = ui.painter();
    painter.circle_filled(center, 8.0, Color32::WHITE);
    painter.circle_filled(Pos2::new(center.x + 4.0, center.y - 2.0), 7.0, background);
}

/// Brightens a colour by `delta` on every channel, saturating at 255.
fn lighten(colour: Color32, delta: u8) -> Color32 {
    Color32::from_rgb(
        colour.r().saturating_add(delta),
        colour.g().saturating_add(delta),
        colour.b().saturating_add(delta),
    )
}

/// Draws the blue footer and reports Cancel, which overrides any button click.
fn draw_footer(ui: &mut egui::Ui, panel: Rect, action: Option<ModalAction>) -> Option<ModalAction> {
    let footer = Rect::from_min_size(
        Pos2::new(panel.left(), panel.bottom() - FOOTER_HEIGHT),
        Vec2::new(PANEL_WIDTH, FOOTER_HEIGHT),
    );
    ui.painter().rect_filled(footer, 0.0, theme::rgb(0x092178));

    if draw_cancel_button(ui, footer) {
        return Some(ModalAction::Cancel);
    }
    action
}

/// Draws the small Cancel button at the right end of the footer.
fn draw_cancel_button(ui: &mut egui::Ui, footer: Rect) -> bool {
    let cancel = Rect::from_min_size(
        Pos2::new(footer.right() - 68.0, footer.center().y - 8.0),
        Vec2::new(58.0, 17.0),
    );
    let response = ui.interact(cancel, Id::new("modal-cancel"), Sense::click());

    ui.painter()
        .rect_filled(cancel, 1.0, Color32::from_rgb(0xf0, 0xf0, 0xf0));
    ui.painter().rect_stroke(
        cancel,
        1.0,
        Stroke::new(1.0, theme::rgb(0x87ceeb)),
        StrokeKind::Inside,
    );
    ui.painter().text(
        cancel.center(),
        Align2::CENTER_CENTER,
        "Cancel",
        FontId::proportional(11.0),
        Color32::BLACK,
    );

    response.clicked()
}
