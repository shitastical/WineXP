//! Window manager: XP title-bar chrome, dragging, resizing, and the
//! minimise/maximise/close buttons. Transcribed from `WinXP/Windows`.
//!
//! A [`Window`] owns one application and the geometry the user has given it.
//! The shell calls [`Window::render`] once per frame per window; everything the
//! window wants to happen as a result (raise, close, launch another app) is
//! returned or queued rather than performed here, so focus and z-order stay
//! owned by [`crate::core::app`].

use egui::{Align2, Color32, Id, Order, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};

use crate::apps::{AppCtx, LaunchSpec, XpApp};
use crate::ui::assets::Assets;
use crate::ui::fonts;
use crate::ui::theme;

/// One open application window and the geometry/focus state it carries.
pub struct Window {
    /// Stable identity, assigned by the shell when the window is opened.
    pub id: u32,
    /// The launch record the window was created from (title, icon, flags).
    pub spec: LaunchSpec,
    /// The application that paints the client area.
    pub app: Box<dyn XpApp>,
    /// Current outer bounds in screen coordinates.
    pub rect: Rect,
    /// True while the window is collapsed to the taskbar.
    pub minimized: bool,
    /// True while the window fills the work area.
    pub maximized: bool,
    /// Bounds to return to when a maximised window is restored.
    pub restore: Rect,
    /// Stacking order; higher paints later and above.
    pub z: u32,
    /// Whether this window is the active one (drives title-bar colour).
    pub focused: bool,
    /// App names this window asked to launch (drained by the shell).
    pub pending_launch: Vec<String>,
}

/// A state change requested while drawing a window.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WindowAction {
    /// Collapse the window with this id to the taskbar.
    Minimize(u32),
    /// Fill the work area, or restore to previous bounds if already filled.
    Maximize(u32),
    /// Close the window with this id.
    Close(u32),
}

/// How close to an edge a pointer may be and still grab the resize handle.
const RESIZE_THRESHOLD: f32 = 10.0;
/// Narrowest a window may be dragged, in points.
const MIN_W: f32 = 90.0;
/// Shortest a window may be dragged, in points.
const MIN_H: f32 = 50.0;
/// Inset between the outer frame and the client area, matching XP's 3px border.
const FRAME_BORDER: f32 = 3.0;

/// The layer id of a window's `Area`, used to raise it in the z-order.
pub fn layer_id(window_id: u32) -> egui::LayerId {
    egui::LayerId::new(Order::Middle, Id::new(("xpwin", window_id)))
}

/// Everything the shell lends a window for the duration of one frame.
///
/// Bundled so the drawing helpers take one context instead of six arguments;
/// the borrows are exactly what an `AppCtx` needs plus the assets the chrome
/// itself paints with.
struct FrameData<'a> {
    assets: &'a mut Assets,
    accounts: &'a mut crate::core::accounts::Accounts,
    vfs: &'a crate::platform::vfs::Vfs,
    user_name: &'a str,
    now: chrono::DateTime<chrono::Local>,
    focused: bool,
}

/// Geometry and requests accumulated while painting one frame.
struct WindowFrame {
    rect: Rect,
    action: Option<WindowAction>,
    launch: Vec<String>,
}

impl WindowFrame {
    /// Starts a frame at the window's current bounds.
    fn new(rect: Rect) -> Self {
        Self {
            rect,
            action: None,
            launch: Vec::new(),
        }
    }
}

/// Title-bar state that decides which buttons exist and how they look.
#[derive(Clone, Copy)]
struct TitleBarState {
    focused: bool,
    resizable: bool,
    only_close: bool,
    maximized: bool,
}

/// Hover/press/opacity state for one title-bar button.
#[derive(Clone, Copy)]
struct ButtonState {
    hovered: bool,
    pressed: bool,
    opacity: f32,
}

impl Window {
    /// Draws the window and reports the action its chrome requested.
    ///
    /// Exists as the single entry point the shell calls per frame: it owns the
    /// order in which chrome, input, and content are handled, then applies the
    /// resulting geometry and title once painting is finished.
    ///
    /// # Arguments
    ///
    /// * `screen` - the work area, used to keep the window reachable.
    /// * `now` - the desktop clock the content should render against.
    ///
    /// # Returns
    ///
    /// `Some(action)` when a title-bar button or the app asked to minimise,
    /// maximise, or close; `None` when the window should stay as it is.
    ///
    /// # Side effects
    ///
    /// Updates `rect`, `spec.title`, and `pending_launch`. Never opens or closes
    /// anything itself; the shell performs those actions.
    #[allow(clippy::too_many_arguments)] // signature is the shell's fixed call contract
    pub fn render(
        &mut self,
        ctx: &egui::Context,
        assets: &mut Assets,
        accounts: &mut crate::core::accounts::Accounts,
        user_name: &str,
        vfs: &crate::platform::vfs::Vfs,
        screen: Rect,
        now: chrono::DateTime<chrono::Local>,
    ) -> Option<WindowAction> {
        let rect = self.rect;
        let id = window_area_id(self.id);
        let mut data = FrameData {
            assets,
            accounts,
            vfs,
            user_name,
            now,
            focused: self.focused,
        };
        let mut frame = WindowFrame::new(rect);

        egui::Area::new(id)
            .order(Order::Middle)
            .fixed_pos(rect.min)
            .interactable(true)
            .show(ctx, |ui| {
                ui.set_min_size(rect.size());
                ui.set_max_size(rect.size());
                ui.set_clip_rect(rect);

                if self.spec.invisible_header {
                    self.draw_headerless(ui, id, &mut data, &mut frame);
                } else {
                    self.draw_standard(ui, id, &mut data, &mut frame);
                }
            });

        self.finish_frame(&mut frame, screen)
    }

    /// Applies the frame's results and clamps the window to the work area.
    fn finish_frame(&mut self, frame: &mut WindowFrame, screen: Rect) -> Option<WindowAction> {
        if let Some(caption) = self.app.title() {
            self.spec.title = caption;
        }
        self.pending_launch = std::mem::take(&mut frame.launch);
        self.rect = clamp_rect(frame.rect, screen);
        // Non-maximised bounds never escape the boundary used by the original.
        frame.action
    }

    /// A window with no chrome: the app paints the whole rect and drags anywhere.
    fn draw_headerless(
        &mut self,
        ui: &mut egui::Ui,
        id: Id,
        data: &mut FrameData<'_>,
        frame: &mut WindowFrame,
    ) {
        let rect = frame.rect;
        let drag = ui.interact(rect, id.with("drag"), Sense::click_and_drag());
        if drag.dragged() {
            frame.rect = frame.rect.translate(drag.drag_delta());
        }
        self.draw_content(ui, rect, data, frame);
    }

    /// A normal XP window: frame, title bar, buttons, resize handles, content.
    fn draw_standard(
        &mut self,
        ui: &mut egui::Ui,
        id: Id,
        data: &mut FrameData<'_>,
        frame: &mut WindowFrame,
    ) {
        let rect = frame.rect;
        let state = TitleBarState {
            focused: data.focused,
            resizable: self.spec.resizable && !self.maximized,
            only_close: self.spec.only_close,
            maximized: self.maximized,
        };

        self.draw_chrome(ui, rect, &mut *data.assets, state);
        self.handle_header_input(ui, id, rect, state, frame);
        self.handle_title_buttons(ui, rect, state, frame);
        self.handle_resize(ui, id, rect, state, frame);

        let client_rect = content_rect(rect);
        self.draw_content(ui, client_rect, data, frame);
        self.apply_natural_size(frame, state.maximized);
    }

    /// Paints the outer frame and title bar without reading input.
    fn draw_chrome(
        &mut self,
        ui: &egui::Ui,
        rect: Rect,
        assets: &mut Assets,
        state: TitleBarState,
    ) {
        draw_frame(ui, rect, state.focused);
        let title = self.app.title().unwrap_or_else(|| self.spec.title.clone());
        draw_title_bar(ui, assets, rect, self.spec.icon, &title, state);
    }

    /// Drags the window by its title bar; double-clicking toggles maximise.
    fn handle_header_input(
        &mut self,
        ui: &mut egui::Ui,
        id: Id,
        rect: Rect,
        state: TitleBarState,
        frame: &mut WindowFrame,
    ) {
        let header = header_rect(rect);
        let drag = ui.interact(header, id.with("title"), Sense::click_and_drag());
        if drag.dragged() && !state.maximized {
            frame.rect = frame.rect.translate(drag.drag_delta());
        }
        if drag.double_clicked() && state.resizable {
            frame.action = Some(WindowAction::Maximize(self.id));
        }

        let icon_rect = Rect::from_min_size(
            Pos2::new(header.left() + 1.0, header.center().y - 7.5),
            Vec2::splat(15.0),
        );
        let icon_response = ui.interact(icon_rect, id.with("icon"), Sense::click());
        if icon_response.double_clicked() {
            frame.action = Some(WindowAction::Close(self.id));
        }
    }

    /// Draws the minimise/maximise/close buttons and records any press.
    fn handle_title_buttons(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        state: TitleBarState,
        frame: &mut WindowFrame,
    ) {
        let Some(press) = draw_buttons(ui, rect, state) else {
            return;
        };
        frame.action = Some(match press {
            BtnPress::Minimize => WindowAction::Minimize(self.id),
            BtnPress::Maximize => WindowAction::Maximize(self.id),
            BtnPress::Close => WindowAction::Close(self.id),
        });
    }

    /// Lets the user drag any of the eight resize handles.
    fn handle_resize(
        &mut self,
        ui: &mut egui::Ui,
        id: Id,
        rect: Rect,
        state: TitleBarState,
        frame: &mut WindowFrame,
    ) {
        if !state.resizable {
            return;
        }
        if let Some(resized) = draw_resize(ui, rect, id) {
            frame.rect = resized;
        }
    }

    /// Runs the application inside `content_rect` and drains its requests.
    fn draw_content(
        &mut self,
        ui: &mut egui::Ui,
        content_rect: Rect,
        data: &mut FrameData<'_>,
        frame: &mut WindowFrame,
    ) {
        let mut app_ctx = AppCtx {
            assets: &mut *data.assets,
            accounts: &mut *data.accounts,
            vfs: data.vfs,
            user_name: data.user_name.to_owned(),
            content_rect,
            focused: data.focused,
            now: data.now,
            close: false,
            launch: Vec::new(),
        };

        let app = &mut self.app;
        crate::apps::place(ui, content_rect, |ui| app.ui(ui, &mut app_ctx));

        frame.launch = std::mem::take(&mut app_ctx.launch);
        if app_ctx.close {
            frame.action = Some(WindowAction::Close(self.id));
        }
    }

    /// Grows or shrinks an auto-sized window to the size its app asks for.
    fn apply_natural_size(&mut self, frame: &mut WindowFrame, maximized: bool) {
        let spec_size = self.spec.size;
        let auto_size = spec_size.x == 0.0 || spec_size.y == 0.0;
        if !auto_size || maximized {
            return;
        }
        let Some(natural) = self.app.natural_size() else {
            return;
        };
        let width = if spec_size.x == 0.0 {
            natural.x
        } else {
            spec_size.x
        };
        let height = if spec_size.y == 0.0 {
            natural.y
        } else {
            spec_size.y
        };
        frame.rect = Rect::from_min_size(frame.rect.min, Vec2::new(width, height));
    }
}

/// The `Area` id for a window, matching [`layer_id`]'s identity scheme.
fn window_area_id(window_id: u32) -> Id {
    Id::new(("xpwin", window_id))
}

/// The clickable header strip, inset by the frame border.
fn header_rect(rect: Rect) -> Rect {
    Rect::from_min_size(
        Pos2::new(rect.left() + FRAME_BORDER, rect.top() + FRAME_BORDER),
        Vec2::new(rect.width() - 2.0 * FRAME_BORDER, theme::HEADER_H),
    )
}

/// The client area inside the frame and below the title bar.
fn content_rect(rect: Rect) -> Rect {
    Rect::from_min_max(
        Pos2::new(rect.left() + FRAME_BORDER, rect.top() + theme::TITLEBAR_H),
        Pos2::new(rect.right() - FRAME_BORDER, rect.bottom() - FRAME_BORDER),
    )
}

/// Keeps a window's origin on screen so it can always be grabbed again.
fn clamp_rect(rect: Rect, screen: Rect) -> Rect {
    let max_x = (screen.width() - 20.0).max(0.0);
    let max_y = (screen.height() - theme::FOOTER_H - 10.0).max(0.0);
    let x = rect.left().min(max_x).max(1.0);
    let y = rect.top().min(max_y).max(1.0);
    Rect::from_min_size(Pos2::new(x, y), rect.size())
}

/// Fills the window background, using the blurred palette when unfocused.
fn draw_frame(ui: &egui::Ui, rect: Rect, focused: bool) {
    let background = if focused {
        theme::WINDOW_FOCUS_BG
    } else {
        theme::WINDOW_BLUR_BG
    };
    theme::round_top(
        ui.painter(),
        rect,
        &[(0.0, background), (1.0, background)],
        8.0,
    );
}

/// Paints the title bar: gradient, side fades, icon, and ellipsised caption.
fn draw_title_bar(
    ui: &egui::Ui,
    assets: &mut Assets,
    rect: Rect,
    icon: &'static str,
    title: &str,
    state: TitleBarState,
) {
    let bar = Rect::from_min_size(rect.min, Vec2::new(rect.width(), theme::TITLEBAR_H));
    let stops: Vec<(f32, Color32)> = if state.focused {
        theme::titlebar_active().to_vec()
    } else {
        theme::titlebar_inactive().to_vec()
    };
    theme::round_top(ui.painter(), bar, &stops, 8.0);

    draw_title_fades(ui, bar, state.focused);

    // Icon (15x15), double-click closes.
    let icon_rect = Rect::from_min_size(
        Pos2::new(bar.left() + 4.0, bar.top() + 8.0),
        Vec2::splat(15.0),
    );
    assets.image(ui.painter(), icon, icon_rect);

    let buttons_width = if state.only_close { 24.0 } else { 70.0 };
    let title_left = icon_rect.right() + 3.0;
    let title_right = bar.right() - buttons_width - 6.0;
    draw_title_text(ui, bar, title, title_left, title_right, state.focused);
}

/// Draws the two blue fades that frame the caption, weaker when unfocused.
fn draw_title_fades(ui: &egui::Ui, bar: Rect, focused: bool) {
    let left_alpha = if focused { 255 } else { 76 };
    let right_alpha = if focused { 255 } else { 102 };
    let left_fade = Rect::from_min_size(bar.min, Vec2::new(15.0, bar.height()));
    theme::hgrad(
        ui.painter(),
        left_fade,
        Color32::from_rgba_unmultiplied(0x16, 0x38, 0xe6, left_alpha),
        Color32::TRANSPARENT,
    );
    let right_fade = Rect::from_min_size(
        Pos2::new(bar.right() - 15.0, bar.top()),
        Vec2::new(15.0, bar.height()),
    );
    theme::hgrad(
        ui.painter(),
        right_fade,
        Color32::TRANSPARENT,
        Color32::from_rgba_unmultiplied(0x16, 0x38, 0xe6, right_alpha),
    );
}

/// Draws the caption with its 1px black shadow, truncated to the free width.
fn draw_title_text(
    ui: &egui::Ui,
    bar: Rect,
    title: &str,
    title_left: f32,
    title_right: f32,
    focused: bool,
) {
    let font = fonts::bold(12.0);
    let colour = if focused {
        Color32::WHITE
    } else {
        Color32::from_rgb(0xd8, 0xdc, 0xe8)
    };
    let max_width = (title_right - title_left).max(0.0);
    let shown = theme::ellipsize(ui.painter(), title, &font, max_width);

    ui.painter().text(
        Pos2::new(title_left + 1.0, bar.center().y + 1.0),
        Align2::LEFT_CENTER,
        &shown,
        font.clone(),
        Color32::from_rgb(0x10, 0x10, 0x10),
    );
    ui.painter().text(
        Pos2::new(title_left, bar.center().y),
        Align2::LEFT_CENTER,
        shown,
        font,
        colour,
    );
}

/// A title-bar button press (the window id is added by the caller).
#[derive(Clone, Copy, PartialEq, Eq)]
enum BtnPress {
    /// Collapse to the taskbar.
    Minimize,
    /// Fill the work area.
    Maximize,
    /// Close the window.
    Close,
}

/// Draws the button cluster right-to-left and reports a press.
fn draw_buttons(ui: &mut egui::Ui, rect: Rect, state: TitleBarState) -> Option<BtnPress> {
    let top = rect.top() + 2.0;
    let opacity = if state.focused { 1.0 } else { 0.6 };
    let mut left_edge = rect.right() - theme::BUTTON_SIZE - 4.0;

    if state.only_close {
        let pressed = draw_one_button(ui, &mut left_edge, top, BtnKind::Close, state, opacity);
        return pressed.then_some(BtnPress::Close);
    }

    // Every button is painted each frame; only one press is reported.
    let mut press = None;
    if draw_one_button(ui, &mut left_edge, top, BtnKind::Close, state, opacity) {
        press = Some(BtnPress::Close);
    }
    let kind = if state.maximized {
        BtnKind::Restore
    } else {
        BtnKind::Maximize
    };
    if draw_one_button(ui, &mut left_edge, top, kind, state, opacity) {
        press = Some(BtnPress::Maximize);
    }
    if draw_one_button(ui, &mut left_edge, top, BtnKind::Minimize, state, opacity) {
        press = Some(BtnPress::Minimize);
    }
    press
}

/// Draws one button, advances `left_edge`, and reports whether it was clicked.
fn draw_one_button(
    ui: &mut egui::Ui,
    left_edge: &mut f32,
    top: f32,
    kind: BtnKind,
    window: TitleBarState,
    opacity: f32,
) -> bool {
    let rect = Rect::from_min_size(Pos2::new(*left_edge, top), Vec2::splat(theme::BUTTON_SIZE));
    *left_edge -= theme::BUTTON_SIZE + 1.0;

    let response = ui.interact(
        rect,
        Id::new(("hbtn", kind as u8, rect.left() as i32)),
        Sense::click(),
    );
    // A window that cannot be resized cannot be maximised either.
    let is_disabled = kind == BtnKind::Maximize && !window.resizable;
    let state = ButtonState {
        hovered: response.hovered() && !is_disabled,
        pressed: response.is_pointer_button_down_on(),
        opacity,
    };
    draw_button_face(ui, rect, kind, state);
    response.clicked() && !is_disabled
}

/// Visual variants of the three title-bar glyphs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BtnKind {
    /// The underscore glyph.
    Minimize,
    /// The single box glyph.
    Maximize,
    /// The overlapping-boxes glyph.
    Restore,
    /// The cross glyph, on the red face.
    Close,
}

/// The five fills of a title-bar button, already tinted for its state.
struct ButtonPalette {
    top_left: Color32,
    top_right: Color32,
    bottom_left: Color32,
    bottom_right: Color32,
    shadow: Color32,
    white: Color32,
}

/// Paints one title-bar button face and its glyph.
fn draw_button_face(ui: &egui::Ui, rect: Rect, kind: BtnKind, state: ButtonState) {
    let palette = button_palette(kind, state);
    let painter = ui.painter();

    theme::bilinear(
        painter,
        rect,
        palette.top_left,
        palette.top_right,
        palette.bottom_left,
        palette.bottom_right,
    );
    draw_button_shadow(painter, rect, &palette);
    draw_button_glyph(painter, rect, kind, palette.white);
}

/// Builds the gradient and glyph colours for the button's current state.
fn button_palette(kind: BtnKind, state: ButtonState) -> ButtonPalette {
    let opacity = state.opacity;
    let brighten = if state.hovered { 1.12 } else { 1.0 };
    let dim = if state.pressed { 0.9 } else { 1.0 };
    let tint = |channel: u8| ((channel as f32 * brighten * dim).min(255.0)) as u8;
    let alpha = |value: u8| (value as f32 * opacity) as u8;

    if kind == BtnKind::Close {
        return ButtonPalette {
            top_left: Color32::from_rgba_unmultiplied(
                tint(0xcc),
                tint(0x46),
                tint(0x00),
                alpha(255),
            ),
            top_right: Color32::from_rgba_unmultiplied(
                tint(0xcd),
                tint(0x75),
                tint(0x46),
                alpha(255),
            ),
            bottom_left: Color32::from_rgba_unmultiplied(
                tint(0xdc),
                tint(0x65),
                tint(0x27),
                alpha(255),
            ),
            bottom_right: Color32::from_rgba_unmultiplied(255, 255, 255, alpha(255)),
            shadow: Color32::from_rgba_unmultiplied(0xda, 0x46, 0x00, alpha(255)),
            white: Color32::from_rgba_unmultiplied(255, 255, 255, alpha(255)),
        };
    }

    ButtonPalette {
        top_left: Color32::from_rgba_unmultiplied(tint(0x00), tint(0x54), tint(0xe9), alpha(255)),
        top_right: Color32::from_rgba_unmultiplied(tint(0x44), tint(0x79), tint(0xe4), alpha(255)),
        bottom_left: Color32::from_rgba_unmultiplied(
            tint(0x22),
            tint(0x63),
            tint(0xd5),
            alpha(255),
        ),
        bottom_right: Color32::from_rgba_unmultiplied(255, 255, 255, alpha(255)),
        shadow: Color32::from_rgba_unmultiplied(0x46, 0x46, 0xff, alpha(255)),
        white: Color32::from_rgba_unmultiplied(255, 255, 255, alpha(255)),
    }
}

/// Draws the inset shadow along the bottom edge of a button.
fn draw_button_shadow(painter: &egui::Painter, rect: Rect, palette: &ButtonPalette) {
    let shadow_line = Rect::from_min_max(
        Pos2::new(rect.left() + 1.0, rect.bottom() - 2.5),
        Pos2::new(rect.right() - 1.0, rect.bottom() - 1.0),
    );
    painter.rect_filled(shadow_line, 1.0, palette.shadow);
    painter.rect_stroke(
        rect,
        3.0,
        Stroke::new(1.0, palette.white),
        StrokeKind::Inside,
    );
}

/// Draws the glyph for `kind` centred in `rect`.
fn draw_button_glyph(painter: &egui::Painter, rect: Rect, kind: BtnKind, white: Color32) {
    match kind {
        BtnKind::Minimize => draw_minimize_glyph(painter, rect, white),
        BtnKind::Maximize => draw_maximize_glyph(painter, rect, white),
        BtnKind::Restore => draw_restore_glyph(painter, rect, white),
        BtnKind::Close => draw_close_glyph(painter, rect, white),
    }
}

/// The underscore of the Minimise button.
fn draw_minimize_glyph(painter: &egui::Painter, rect: Rect, white: Color32) {
    let bar = Rect::from_min_size(
        Pos2::new(rect.left() + 4.0, rect.top() + 13.0),
        Vec2::new(8.0, 3.0),
    );
    painter.rect_filled(bar, 0.0, white);
}

/// The outlined square of the Maximise button.
fn draw_maximize_glyph(painter: &egui::Painter, rect: Rect, white: Color32) {
    let box_rect = Rect::from_min_size(
        Pos2::new(rect.left() + 4.0, rect.top() + 4.0),
        Vec2::new(12.0, 12.0),
    );
    painter.rect_stroke(box_rect, 0.0, Stroke::new(1.0, white), StrokeKind::Inside);
    let top_bar = Rect::from_min_size(box_rect.min, Vec2::new(box_rect.width(), 3.0));
    painter.rect_filled(top_bar, 0.0, white);
}

/// The two offset squares of the Restore button.
fn draw_restore_glyph(painter: &egui::Painter, rect: Rect, white: Color32) {
    let front = Rect::from_min_size(
        Pos2::new(rect.left() + 7.0, rect.top() + 4.0),
        Vec2::new(8.0, 8.0),
    );
    painter.rect_stroke(front, 0.0, Stroke::new(1.0, white), StrokeKind::Inside);
    painter.rect_filled(
        Rect::from_min_size(front.min, Vec2::new(front.width(), 2.0)),
        0.0,
        white,
    );

    let back = Rect::from_min_size(
        Pos2::new(rect.left() + 4.0, rect.top() + 7.0),
        Vec2::new(8.0, 8.0),
    );
    painter.rect_filled(
        back,
        0.0,
        Color32::from_rgba_unmultiplied(0x13, 0x6d, 0xff, white.a()),
    );
    painter.rect_stroke(back, 0.0, Stroke::new(1.0, white), StrokeKind::Inside);
    painter.rect_filled(
        Rect::from_min_size(back.min, Vec2::new(back.width(), 2.0)),
        0.0,
        white,
    );
}

/// The two crossed strokes of the Close button.
fn draw_close_glyph(painter: &egui::Painter, rect: Rect, white: Color32) {
    let centre = rect.center();
    let reach = 7.0;
    painter.line_segment(
        [
            Pos2::new(centre.x - reach, centre.y - reach),
            Pos2::new(centre.x + reach, centre.y + reach),
        ],
        Stroke::new(2.0, white),
    );
    painter.line_segment(
        [
            Pos2::new(centre.x + reach, centre.y - reach),
            Pos2::new(centre.x - reach, centre.y + reach),
        ],
        Stroke::new(2.0, white),
    );
}

/// Draws all eight resize handles and returns the new bounds if one moved.
fn draw_resize(ui: &mut egui::Ui, rect: Rect, id: Id) -> Option<Rect> {
    let mut new_rect = rect;
    for (handle, hit) in handle_rects(rect) {
        let response = ui.interact(hit, id.with(("resize", handle as u8)), Sense::drag());
        if response.hovered() || response.dragged() {
            ui.ctx().set_cursor_icon(cursor_for(handle));
        }
        if response.dragged() {
            new_rect = resized_bounds(handle, new_rect, response.drag_delta());
        }
    }
    (new_rect != rect).then_some(new_rect)
}

/// The eight hit rectangles around a window, in painting order.
fn handle_rects(rect: Rect) -> [(Handle, Rect); 8] {
    let t = RESIZE_THRESHOLD;
    [
        (
            Handle::N,
            Rect::from_min_max(rect.left_top(), Pos2::new(rect.right(), rect.top() + t)),
        ),
        (
            Handle::S,
            Rect::from_min_max(
                Pos2::new(rect.left(), rect.bottom() - t),
                rect.right_bottom(),
            ),
        ),
        (
            Handle::W,
            Rect::from_min_max(rect.left_top(), Pos2::new(rect.left() + t, rect.bottom())),
        ),
        (
            Handle::E,
            Rect::from_min_max(Pos2::new(rect.right() - t, rect.top()), rect.right_bottom()),
        ),
        (
            Handle::NW,
            Rect::from_min_max(rect.left_top(), Pos2::new(rect.left() + t, rect.top() + t)),
        ),
        (
            Handle::NE,
            Rect::from_min_max(
                Pos2::new(rect.right() - t, rect.top()),
                Pos2::new(rect.right(), rect.top() + t),
            ),
        ),
        (
            Handle::SW,
            Rect::from_min_max(
                Pos2::new(rect.left(), rect.bottom() - t),
                Pos2::new(rect.left() + t, rect.bottom()),
            ),
        ),
        (
            Handle::SE,
            Rect::from_min_max(
                Pos2::new(rect.right() - t, rect.bottom() - t),
                rect.right_bottom(),
            ),
        ),
    ]
}

/// Applies a drag of `delta` on `handle`, honouring the minimum window size.
fn resized_bounds(handle: Handle, rect: Rect, delta: Vec2) -> Rect {
    let mut min = rect.min;
    let mut max = rect.max;
    if handle.west() {
        min.x = (min.x + delta.x).min(max.x - MIN_W);
    }
    if handle.east() {
        max.x = (max.x + delta.x).max(min.x + MIN_W);
    }
    if handle.north() {
        min.y = (min.y + delta.y).min(max.y - MIN_H);
    }
    if handle.south() {
        max.y = (max.y + delta.y).max(min.y + MIN_H);
    }
    Rect::from_min_max(min, max)
}

/// The pointer icon that matches a resize direction.
fn cursor_for(handle: Handle) -> egui::CursorIcon {
    match handle {
        Handle::N | Handle::S => egui::CursorIcon::ResizeVertical,
        Handle::E | Handle::W => egui::CursorIcon::ResizeHorizontal,
        Handle::NW | Handle::SE => egui::CursorIcon::ResizeNwSe,
        Handle::NE | Handle::SW => egui::CursorIcon::ResizeNeSw,
    }
}

/// Which edge or corner a resize handle grabs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Handle {
    /// Top edge.
    N,
    /// Bottom edge.
    S,
    /// Right edge.
    E,
    /// Left edge.
    W,
    /// Top-left corner.
    NW,
    /// Top-right corner.
    NE,
    /// Bottom-left corner.
    SW,
    /// Bottom-right corner.
    SE,
}

impl Handle {
    /// True when this handle moves the left edge.
    fn west(self) -> bool {
        matches!(self, Handle::W | Handle::NW | Handle::SW)
    }

    /// True when this handle moves the right edge.
    fn east(self) -> bool {
        matches!(self, Handle::E | Handle::NE | Handle::SE)
    }

    /// True when this handle moves the top edge.
    fn north(self) -> bool {
        matches!(self, Handle::N | Handle::NW | Handle::NE)
    }

    /// True when this handle moves the bottom edge.
    fn south(self) -> bool {
        matches!(self, Handle::S | Handle::SW | Handle::SE)
    }
}
