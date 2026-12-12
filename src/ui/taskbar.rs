//! The taskbar, notification tray, and clock.
//!
//! Transcribed from `WinXP/Footer`. The bar is a gradient strip whose left part
//! holds the Start button, the Quick Launch strip, and one button per open
//! shell window; its right part is the notification tray with decorative icons
//! and the clock.
//!
//! The module only reports the interaction it saw. It never moves windows,
//! launches programs, or opens the Start menu — [`crate::core::app`] owns that
//! state. Keeping the drawing side effect free is what lets any screen draw the
//! same taskbar from a plain list of [`TaskButton`]s.

use egui::{Align2, Color32, FontId, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};

use crate::ui::assets::Assets;
use crate::ui::theme;

/// One shell window, as the taskbar needs to draw it.
pub struct TaskButton {
    /// Stable window identifier, echoed back in [`TaskbarEvent::WindowButton`].
    pub id: u32,
    /// Asset path of the window's icon.
    pub icon: &'static str,
    /// Caption shown (and ellipsized) inside the button.
    pub title: String,
    /// Whether this window is the active one; draws the pressed gradient.
    pub focused: bool,
}

/// Everything the user can do to the taskbar in a single frame.
pub enum TaskbarEvent {
    /// The Start button was pressed.
    ToggleStart,
    /// A window button was pressed; carries the window id.
    WindowButton(u32),
    /// Empty taskbar was pressed, which clears window focus.
    Background,
    /// Quick Launch "Show Desktop" was pressed.
    ShowDesktop,
    /// A Quick Launch application button was pressed.
    Launch(&'static str),
}

/// Height of the taskbar in pixels.
pub const HEIGHT: f32 = theme::FOOTER_H;

/// Width of the notification tray: three 15px icons, padding, and the clock.
const TRAY_W: f32 = 10.0 + 15.0 * 3.0 + 5.0 + 10.0 + 5.0 + 60.0 + 10.0;

/// Width of each Quick Launch button, which is also its horizontal pitch.
const QUICK_LAUNCH_W: f32 = 20.0;

/// What a Quick Launch button does when pressed.
#[derive(Clone, Copy)]
enum QuickAction {
    /// Minimize every window and show the desktop.
    ShowDesktop,
    /// Start the named application.
    Launch(&'static str),
}

impl QuickAction {
    /// Converts the table entry into the event the shell understands.
    fn event(self) -> TaskbarEvent {
        match self {
            Self::ShowDesktop => TaskbarEvent::ShowDesktop,
            Self::Launch(name) => TaskbarEvent::Launch(name),
        }
    }
}

/// The Quick Launch buttons, left to right: icon, accessible label, action.
const QUICK_LAUNCH: [(&str, &str, QuickAction); 4] = [
    (
        "windowsIcons/desktop.png",
        "Show Desktop",
        QuickAction::ShowDesktop,
    ),
    (
        "windowsIcons/ie.png",
        "Internet Explorer",
        QuickAction::Launch("Internet Explorer"),
    ),
    (
        "windowsIcons/156(16x16).png",
        "Windows Explorer",
        QuickAction::Launch("Windows Explorer"),
    ),
    (
        "windowsIcons/846(16x16).png",
        "Windows Media Player",
        QuickAction::Launch("Windows Media Player"),
    ),
];

/// The tray's decorative status icons: volume, USB device, security shield.
const TRAY_ICONS: [&str; 3] = [
    "windowsIcons/690(16x16).png",
    "windowsIcons/394(16x16).png",
    "windowsIcons/229(16x16).png",
];

/// Draws the taskbar into `screen` and reports the interaction it saw.
///
/// This is the only public entry point. It computes the bar rectangle, paints
/// the two gradients, then delegates each region to its own function so the
/// reading order matches the left-to-right painting order.
///
/// # Arguments
///
/// * `buttons` - the shell windows to show, in task-button order.
/// * `time` - the clock text, already formatted by the caller.
///
/// # Returns
///
/// The single interaction of this frame, or `None` when the user only moved
/// the pointer or did nothing.
///
/// # Side effects
///
/// Paints into `ui` and registers egui interaction regions.
pub fn render(
    ui: &mut egui::Ui,
    assets: &mut Assets,
    screen: Rect,
    buttons: &[TaskButton],
    time: &str,
) -> Option<TaskbarEvent> {
    let bar = bar_rect(screen);

    // A window shorter than the bar itself leaves nothing to draw or click.
    if bar.height() <= 0.0 {
        return None;
    }

    let (left, tray) = split_regions(bar);
    paint_background(ui, left, tray);

    // Registered before every other widget on the bar: egui prefers the most
    // recently registered widget, so registering the backdrop first lets the
    // Start button and task buttons win when they overlap it.
    let background = ui.interact(left, Id::new("taskbar-bg"), Sense::click());

    let start = start_button_rect(ui, assets, bar);
    let mut event = draw_start_button(ui, assets, start);

    let quick_launch = draw_quick_launch(ui, assets, bar, start.right() + 4.0);
    event = event.or(quick_launch.event);

    let tasks_left = quick_launch.tasks_left;
    event = event.or(draw_task_buttons(ui, assets, left, buttons, tasks_left));

    draw_tray(ui, assets, tray, time);

    // Only an otherwise idle click counts as "clear focus", so pressing a
    // button never also deselects the window it just activated.
    if event.is_none() && background.clicked() {
        return Some(TaskbarEvent::Background);
    }

    event
}

/// Returns the full-width taskbar strip anchored to the bottom of `screen`.
fn bar_rect(screen: Rect) -> Rect {
    Rect::from_min_max(
        Pos2::new(screen.left(), screen.bottom() - HEIGHT),
        Pos2::new(screen.right(), screen.bottom()),
    )
}

/// Splits the bar into the stretchable left section and the fixed tray.
fn split_regions(bar: Rect) -> (Rect, Rect) {
    let split = bar.right() - TRAY_W;
    let left = Rect::from_min_max(bar.min, Pos2::new(split, bar.bottom()));
    let tray = Rect::from_min_max(Pos2::new(split, bar.top()), bar.max);
    (left, tray)
}

/// Paints both gradients and the tray's two vertical edge lines.
fn paint_background(ui: &egui::Ui, left: Rect, tray: Rect) {
    let painter = ui.painter();
    theme::gradient(painter, left, &theme::taskbar_left(), true);
    theme::gradient(painter, tray, &theme::taskbar_tray(), true);

    painter.line_segment(
        [tray.left_top(), tray.left_bottom()],
        Stroke::new(1.0, theme::rgb(0x1042af)),
    );
    let highlight_x = tray.left() + 1.0;
    painter.line_segment(
        [
            Pos2::new(highlight_x, tray.top()),
            Pos2::new(highlight_x, tray.bottom()),
        ],
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(0x18, 0xbb, 0xff, 255)),
    );
}

/// Computes the Start button rectangle from the size of its bitmap.
///
/// XP's Start bitmap is wider than it is tall, and the button keeps that aspect
/// ratio at the taskbar's height rather than a fixed pixel width.
fn start_button_rect(ui: &egui::Ui, assets: &mut Assets, bar: Rect) -> Rect {
    let fallback = Vec2::new(100.0, 30.0);
    let art = assets
        .size(ui.ctx(), "windowsIcons/start.png")
        .unwrap_or(fallback);
    let width = art.x * (HEIGHT / art.y.max(1.0));
    Rect::from_min_size(bar.min, Vec2::new(width, HEIGHT))
}

/// Draws the Start button and reports a press.
///
/// The bitmap is tinted rather than swapped for separate hover art, matching
/// how XP lightens and then presses the button with a single image.
fn draw_start_button(ui: &mut egui::Ui, assets: &mut Assets, rect: Rect) -> Option<TaskbarEvent> {
    let response = ui.interact(rect, Id::new("start-button"), Sense::click());
    let tint = if response.is_pointer_button_down_on() {
        Color32::from_gray(230)
    } else if response.hovered() {
        Color32::from_gray(255)
    } else {
        Color32::WHITE
    };

    assets.image_tinted(ui.painter(), "windowsIcons/start.png", rect, tint);

    if response.clicked() {
        return Some(TaskbarEvent::ToggleStart);
    }
    None
}

/// What the Quick Launch strip produced this frame.
struct QuickLaunch {
    /// Left edge where task buttons may begin, after the strip's separator.
    tasks_left: f32,
    /// The button the user pressed, if any.
    event: Option<TaskbarEvent>,
}

/// Draws the drag grip, the four launcher buttons, and the closing separator.
///
/// # Arguments
///
/// * `start_x` - the left edge of the strip, just right of the Start button.
///
/// # Returns
///
/// The strip's event (if any) and the x coordinate at which task buttons may
/// start. That value is returned rather than recomputed because the separator
/// position depends on the number of launcher buttons.
fn draw_quick_launch(
    ui: &mut egui::Ui,
    assets: &mut Assets,
    bar: Rect,
    start_x: f32,
) -> QuickLaunch {
    let mut x = start_x;
    draw_quick_launch_grip(ui, bar, x);
    x += 8.0;

    let mut event = None;
    for (icon, label, action) in QUICK_LAUNCH {
        let rect = Rect::from_min_size(
            Pos2::new(x, bar.top() + 3.0),
            Vec2::new(QUICK_LAUNCH_W, HEIGHT - 6.0),
        );
        let response = ui.interact(rect, Id::new(("ql", label)), Sense::click());
        paint_quick_launch_button(ui, assets, rect, icon, &response);
        if response.clicked() {
            event = Some(action.event());
        }
        x += QUICK_LAUNCH_W;
    }

    // Separator between Quick Launch and the task buttons.
    ui.painter().line_segment(
        [
            Pos2::new(x + 3.0, bar.top() + 5.0),
            Pos2::new(x + 3.0, bar.bottom() - 5.0),
        ],
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(0, 0, 0, 64)),
    );

    QuickLaunch {
        tasks_left: x + 7.0,
        event,
    }
}

/// Draws the two-line grip that XP shows to the left of Quick Launch.
fn draw_quick_launch_grip(ui: &egui::Ui, bar: Rect, x: f32) {
    let grip = Rect::from_min_size(Pos2::new(x, bar.top() + 3.0), Vec2::new(6.0, HEIGHT - 6.0));
    let stroke = Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 60));
    for offset in [0.0, 3.0] {
        let line_x = grip.center().x - 2.0 + offset;
        ui.painter().line_segment(
            [
                Pos2::new(line_x, grip.top() + 5.0),
                Pos2::new(line_x, grip.bottom() - 5.0),
            ],
            stroke,
        );
    }
}

/// Paints one Quick Launch button: hover wash plus a centred 16px icon.
fn paint_quick_launch_button(
    ui: &mut egui::Ui,
    assets: &mut Assets,
    rect: Rect,
    icon: &str,
    response: &egui::Response,
) {
    if response.hovered() {
        let wash = Color32::from_rgba_unmultiplied(255, 255, 255, 46);
        ui.painter().rect_filled(rect, 3.0, wash);
    }
    let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(16.0));
    assets.image_fit(ui.painter(), icon, icon_rect);
}

/// Draws one button per open window, starting at `start_x`.
///
/// Buttons are capped at 150px and stop early rather than overflow into the
/// tray, so a long window list simply hides its tail instead of painting over
/// the clock.
fn draw_task_buttons(
    ui: &mut egui::Ui,
    assets: &mut Assets,
    left: Rect,
    buttons: &[TaskButton],
    start_x: f32,
) -> Option<TaskbarEvent> {
    let mut x = start_x;
    let available = (left.right() - x).max(0.0);
    let mut event = None;

    for button in buttons {
        if x >= left.right() {
            break;
        }

        let width = 150.0f32.min(available.max(0.0)).max(0.0);
        let rect = Rect::from_min_size(Pos2::new(x, left.top() + 2.0), Vec2::new(width, 22.0));
        if rect.right() > left.right() {
            break;
        }

        let response = ui.interact(rect, Id::new(("task", button.id)), Sense::click());
        paint_task_button(ui, assets, rect, button, &response);
        if response.clicked() {
            event = Some(TaskbarEvent::WindowButton(button.id));
        }

        x += width;
    }

    event
}

/// Paints a single task button: gradient body, bevels, icon, and caption.
fn paint_task_button(
    ui: &mut egui::Ui,
    assets: &mut Assets,
    rect: Rect,
    button: &TaskButton,
    response: &egui::Response,
) {
    let background = if button.focused {
        theme::rgb(0x1e52b7)
    } else if response.hovered() {
        theme::rgb(0x53a3ff)
    } else {
        theme::rgb(0x3c81f3)
    };
    ui.painter().rect_filled(rect, 2.0, background);

    // Mirrors XP's `inset -1px 0 rgba(0,0,0,.3)` plus a white inner bevel.
    ui.painter().line_segment(
        [rect.right_top(), rect.right_bottom()],
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(0, 0, 0, 76)),
    );
    ui.painter().rect_stroke(
        rect,
        2.0,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 51)),
        StrokeKind::Inside,
    );

    let icon_rect = Rect::from_min_size(
        Pos2::new(rect.left() + 3.0, rect.center().y - 7.5),
        Vec2::splat(15.0),
    );
    assets.image_fit(ui.painter(), button.icon, icon_rect);
    draw_task_caption(ui, rect, &button.title);
}

/// Draws the ellipsized window caption to the right of a task button's icon.
fn draw_task_caption(ui: &egui::Ui, rect: Rect, title: &str) {
    let font = FontId::proportional(11.0);
    let text_left = rect.left() + 27.0;
    let text_right = rect.right() - 8.0;
    let room = (text_right - text_left).max(0.0);
    let shown = theme::ellipsize(ui.painter(), title, &font, room);

    ui.painter().text(
        Pos2::new(text_left, rect.center().y),
        Align2::LEFT_CENTER,
        shown,
        font,
        Color32::WHITE,
    );
}

/// Draws the notification icons and the clock.
///
/// These icons are decorative in this recreation: XP shows them for volume,
/// an attached device and the security shield, and none of them is clickable
/// yet. The clock is text only.
fn draw_tray(ui: &mut egui::Ui, assets: &mut Assets, tray: Rect, time: &str) {
    let mut x = tray.left() + 10.0;
    for icon in TRAY_ICONS {
        let rect = Rect::from_min_size(Pos2::new(x, tray.center().y - 7.5), Vec2::splat(15.0));
        assets.image_fit(ui.painter(), icon, rect);
        x += 15.0;
    }

    ui.painter().text(
        Pos2::new(tray.right() - 10.0, tray.center().y),
        Align2::RIGHT_CENTER,
        time,
        FontId::proportional(11.0),
        Color32::WHITE,
    );
}
