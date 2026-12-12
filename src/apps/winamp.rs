//! Winamp — a native recreation of the classic Winamp 2.x main window.
//!
//! The original app mounts the JavaScript `webamp` library (see
//! `.reference/winXP/src/WinXP/apps/Winamp/`). `webamp` cannot be embedded in a
//! native Rust binary, so this module recreates the classic Winamp main window
//! (metallic body, green LED display, spectrum, sliders and transport buttons)
//! as closely as the vector drawing allows.
//!
//! The module owns two kinds of state: the transport clock ([`Winamp`]) and the
//! purely visual placement of each control. Everything is painted from measured
//! constants copied off the 2.x skin, so the numbers below are load-bearing.

use egui::{Align2, Color32, FontId, Id, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui};

use crate::apps::{AppCtx, XpApp};
use crate::ui::fonts;
use crate::ui::theme;

/// Height of the title strip along the top of the window.
const BODY_TOP: f32 = 14.0;

/// Backdrop of every inset display, matching the skin's near-black panel.
const LED_BG: Color32 = theme::rgb(0x0f0f0f);

/// Lit LED colour used for text and readouts that are currently live.
const LED_GREEN: Color32 = theme::rgb(0x00ff3c);

/// Unlit LED colour, used while nothing is playing.
const LED_DIM: Color32 = theme::rgb(0x0a5a1a);

/// Track list from the original `config.js`.
///
/// Entries are `(title, artist, length_in_seconds)`; the durations drive the
/// transport clock, so they are the real track lengths rather than placeholders.
const TRACKS: [(&str, &str, f64); 4] = [
    ("Heroines", "Diablo Swing Orchestra", 322.612),
    ("We Are Going To Eclecfunk Your Ass", "Eclectek", 190.093),
    ("Seventeen", "Auto-Pilot", 214.622),
    ("Microphone", "Muha", 181.838),
];

/// Horizontal offsets of the six transport buttons, measured from the window's
/// left edge.
const TRANSPORT: [(Glyph, f32); 6] = [
    (Glyph::Prev, 14.0),
    (Glyph::Play, 41.0),
    (Glyph::Pause, 68.0),
    (Glyph::Stop, 95.0),
    (Glyph::Next, 122.0),
    (Glyph::Eject, 149.0),
];

/// Captions and offsets of the four toggle buttons; they are painted only, no
/// toggle owns state yet.
const TOGGLES: [(&str, f32); 4] = [
    ("SHUF", 190.0),
    ("REP", 214.0),
    ("EQ", 238.0),
    ("PL", 253.0),
];

/// Captions, values and vertical offsets of the two quality readouts.
const READOUTS: [(&str, &str, f32); 2] = [
    ("kbps", "128", BODY_TOP + 8.0),
    ("kHz", "44", BODY_TOP + 20.0),
];

/// The Winamp main window: transport clock plus the slider positions.
///
/// Playback is simulated — there is no audio device and no file is opened — but
/// the clock advances at real time while "playing" and rolls over to the next
/// track, so the display behaves like the original's.
pub struct Winamp {
    /// `None` = stopped, `Some(false)` = playing, `Some(true)` = paused.
    playing: Option<bool>,
    /// Seconds elapsed in the current track.
    elapsed: f64,
    /// Length of the current track in seconds, mirrored from [`TRACKS`].
    duration: f64,
    /// Volume slider position, 0..=1.
    volume: f32,
    /// Balance slider position, 0..=1, 0.5 being centre.
    balance: f32,
    /// Frame time of the previous update, used to integrate the clock.
    last_time: f64,
    /// Index into [`TRACKS`] of the track shown.
    track_index: usize,
}

impl Default for Winamp {
    /// Starts stopped at the first track with the skin's default positions.
    fn default() -> Self {
        Self {
            playing: None,
            elapsed: 0.0,
            duration: 322.612,
            volume: 0.72,
            balance: 0.5,
            last_time: 0.0,
            track_index: 0,
        }
    }
}

impl Winamp {
    /// Advances the transport clock by the time since the last frame.
    ///
    /// Exists because the app is repainted on demand rather than on a timer: the
    /// delta is clamped to half a second so a stalled frame (or a window that was
    /// hidden) cannot jump the track to its end in one step.
    ///
    /// # Arguments
    ///
    /// * `time` - the frame's monotonic time in seconds.
    fn advance(&mut self, time: f64) {
        let delta = (time - self.last_time).clamp(0.0, 0.5);
        self.last_time = time;
        if self.playing != Some(false) {
            return;
        }
        self.elapsed += delta;
        if self.elapsed >= self.duration {
            self.next_track();
        }
    }

    /// Starts playback from the current position.
    fn play(&mut self) {
        self.playing = Some(false);
    }

    /// Pauses playback when a track is playing; ignored when stopped or paused.
    fn pause(&mut self) {
        if self.playing == Some(false) {
            self.playing = Some(true);
        }
    }

    /// Stops playback and rewinds the clock to the start of the track.
    fn stop(&mut self) {
        self.playing = None;
        self.elapsed = 0.0;
    }

    /// Moves to the next track, wrapping past the end of the list.
    fn next_track(&mut self) {
        self.track_index = (self.track_index + 1) % TRACKS.len();
        self.duration = TRACKS[self.track_index].2;
        self.elapsed = 0.0;
    }

    /// Moves to the previous track, wrapping before the start of the list.
    fn prev_track(&mut self) {
        self.track_index = (self.track_index + TRACKS.len() - 1) % TRACKS.len();
        self.duration = TRACKS[self.track_index].2;
        self.elapsed = 0.0;
    }

    /// Applies one transport button press to the player.
    ///
    /// # Arguments
    ///
    /// * `glyph` - the button that was clicked.
    fn press(&mut self, glyph: Glyph) {
        match glyph {
            Glyph::Play => self.play(),
            Glyph::Pause => self.pause(),
            Glyph::Stop | Glyph::Eject => self.stop(),
            Glyph::Prev => self.prev_track(),
            Glyph::Next => self.next_track(),
            // Title-bar glyphs are handled by the title bar itself.
            Glyph::Minimize | Glyph::Close => {}
        }
    }

    /// Draws the seek bar and commits a drag as a new playback position.
    fn draw_seek(&mut self, ui: &mut Ui, painter: &egui::Painter, area: Rect) {
        let seek = Rect::from_min_size(
            Pos2::new(area.left() + 14.0, BODY_TOP + 56.0),
            egui::vec2(area.width() - 28.0, 12.0),
        );
        let mut progress = if self.duration > 0.0 {
            (self.elapsed / self.duration) as f32
        } else {
            0.0
        };
        if seek_bar(ui, painter, seek, Id::new("winamp-seek"), &mut progress) {
            self.elapsed = progress as f64 * self.duration;
        }
    }

    /// Draws the six transport buttons and applies whichever was clicked.
    fn draw_transport(&mut self, ui: &mut Ui, painter: &egui::Painter, area: Rect) {
        for (glyph, x) in TRANSPORT {
            let button = Rect::from_min_size(
                Pos2::new(area.left() + x, BODY_TOP + 76.0),
                egui::vec2(25.0, 22.0),
            );
            let response =
                ui.interact(button, Id::new(("winamp-btn", glyph as u8)), Sense::click());
            let pressed = response.is_pointer_button_down_on() || is_active(glyph, self.playing);
            draw_button(painter, button, response.hovered(), pressed);
            draw_glyph(painter, button, glyph);
            if response.clicked() {
                self.press(glyph);
            }
        }
    }
}

/// Whether a transport button should paint in its pressed state.
///
/// Play is lit while playing, Pause while paused, and Stop while stopped; the
/// remaining glyphs are momentary. Kept separate from the click handling because
/// the lit set and the command set deliberately differ.
fn is_active(glyph: Glyph, playing: Option<bool>) -> bool {
    match glyph {
        Glyph::Play => playing == Some(false),
        Glyph::Pause => playing == Some(true),
        Glyph::Stop => playing.is_none(),
        _ => false,
    }
}

impl XpApp for Winamp {
    /// The window is exactly the size of the classic main window.
    fn natural_size(&self) -> Option<egui::Vec2> {
        Some(egui::Vec2::new(275.0, 116.0))
    }

    /// Paints the window in skin order: body, title bar, display, sliders,
    /// transport, toggles.
    fn ui(&mut self, ui: &mut Ui, ctx: &mut AppCtx) {
        let time = ui.input(|input| input.time);
        self.advance(time);

        let area = ctx.content_rect;
        let painter = ui.painter().clone();
        let painter = &painter;

        draw_body(painter, area);
        draw_title_bar(ui, painter, title_bar_rect(area), ctx);
        draw_display(
            painter,
            led_rect(area),
            self.elapsed,
            self.playing.is_some(),
        );
        draw_spectrum(
            painter,
            spectrum_rect(area),
            time,
            self.playing == Some(false),
        );
        draw_readouts(painter, led_rect(area));
        draw_marquee(painter, marquee_rect(area), time, self.track_index);
        draw_sliders(ui, painter, area, &mut self.volume, &mut self.balance);
        self.draw_seek(ui, painter, area);
        self.draw_transport(ui, painter, area);
        draw_toggles(ui, painter, area);
    }
}

// ---- geometry ---------------------------------------------------------------

/// The title strip along the top of the window.
fn title_bar_rect(area: Rect) -> Rect {
    Rect::from_min_size(area.min, egui::vec2(area.width(), BODY_TOP))
}

/// The close button at the title bar's right edge.
fn close_button_rect(title: Rect) -> Rect {
    Rect::from_min_size(
        Pos2::new(title.right() - 11.0, title.top() + 3.0),
        egui::vec2(8.0, 8.0),
    )
}

/// The minimize button, immediately left of the close button.
fn minimize_button_rect(title: Rect) -> Rect {
    Rect::from_min_size(
        Pos2::new(title.right() - 22.0, title.top() + 3.0),
        egui::vec2(8.0, 8.0),
    )
}

/// The main time display.
fn led_rect(area: Rect) -> Rect {
    Rect::from_min_size(
        Pos2::new(area.left() + 44.0, BODY_TOP + 6.0),
        egui::vec2(72.0, 22.0),
    )
}

/// The spectrum analyser to the left of the time display.
fn spectrum_rect(area: Rect) -> Rect {
    Rect::from_min_size(
        Pos2::new(area.left() + 14.0, BODY_TOP + 6.0),
        egui::vec2(26.0, 22.0),
    )
}

/// The scrolling track caption to the right of the time display.
fn marquee_rect(area: Rect) -> Rect {
    Rect::from_min_size(
        Pos2::new(area.left() + 124.0, BODY_TOP + 5.0),
        egui::vec2(area.width() - 132.0, 12.0),
    )
}

/// The volume slider.
fn volume_rect(area: Rect) -> Rect {
    Rect::from_min_size(
        Pos2::new(area.left() + 14.0, BODY_TOP + 36.0),
        egui::vec2(76.0, 14.0),
    )
}

/// The balance slider, immediately right of the volume slider.
fn balance_rect(area: Rect) -> Rect {
    Rect::from_min_size(
        Pos2::new(area.left() + 98.0, BODY_TOP + 36.0),
        egui::vec2(76.0, 14.0),
    )
}

// ---- painting ---------------------------------------------------------------

/// Paints the metallic window body and its outer bevel.
fn draw_body(painter: &egui::Painter, area: Rect) {
    theme::gradient(
        painter,
        area,
        &[
            (0.0, theme::rgb(0x4c4c4c)),
            (0.4, theme::rgb(0x3a3a3a)),
            (1.0, theme::rgb(0x232323)),
        ],
        true,
    );
    theme::bevel(painter, area, theme::rgb(0x8f8f8f), theme::rgb(0x0a0a0a));
}

/// Paints the blue title strip, its caption, and the two window buttons.
fn draw_title_bar(ui: &mut Ui, painter: &egui::Painter, title: Rect, ctx: &mut AppCtx) {
    theme::gradient(
        painter,
        title,
        &[
            (0.0, theme::rgb(0x5a6c8e)),
            (0.45, theme::rgb(0x2c3c58)),
            (1.0, theme::rgb(0x0e1626)),
        ],
        true,
    );
    painter.line_segment(
        [title.left_top(), title.right_top()],
        Stroke::new(1.0, theme::rgb(0x9fb0cc)),
    );
    painter.text(
        Pos2::new(title.left() + 7.0, title.center().y),
        Align2::LEFT_CENTER,
        "WINAMP",
        fonts::bold(9.0),
        theme::rgb(0xc8d4e8),
    );

    let close = close_button_rect(title);
    let minimize = minimize_button_rect(title);
    for (rect, glyph) in [(minimize, Glyph::Minimize), (close, Glyph::Close)] {
        draw_button(painter, rect, false, false);
        draw_title_glyph(painter, rect, glyph);
    }

    if ui
        .interact(close, Id::new("winamp-close"), Sense::click())
        .clicked()
    {
        ctx.request_close();
    }
    // The minimize button is deliberately inert: the shell owns window
    // minimisation, so the click is consumed only to keep the hit area honest.
    let _ = ui.interact(minimize, Id::new("winamp-min"), Sense::click());
}

/// Paints the time display, lit while anything is loaded.
fn draw_display(painter: &egui::Painter, led: Rect, elapsed: f64, live: bool) {
    draw_inset(painter, led);
    let minutes = (elapsed / 60.0) as i64;
    let seconds = (elapsed % 60.0) as i64;
    let color = if live { LED_GREEN } else { LED_DIM };
    painter.text(
        Pos2::new(led.center().x - 2.0, led.center().y),
        Align2::CENTER_CENTER,
        format!("{minutes:02}:{seconds:02}"),
        FontId::monospace(16.0),
        color,
    );
}

/// Paints the eight spectrum bars, animated from the frame time while playing.
fn draw_spectrum(painter: &egui::Painter, spectrum: Rect, time: f64, live: bool) {
    draw_inset(painter, spectrum);
    for bar in 0..8 {
        let level = if live {
            ((time * 4.0 + bar as f64 * 1.9).sin().abs() * (1.0 - bar as f64 * 0.08)) as f32
        } else {
            0.0
        };
        let height = (spectrum.height() - 3.0) * level.max(0.05);
        let x = spectrum.left() + 2.0 + bar as f32 * 3.0;
        let bar_rect = Rect::from_min_max(
            Pos2::new(x, spectrum.bottom() - 2.0 - height),
            Pos2::new(x + 2.0, spectrum.bottom() - 2.0),
        );
        painter.rect_filled(bar_rect, 0.0, theme::rgb(0x00cc30));
    }
}

/// Paints the bitrate and sample-rate readouts beside the time display.
fn draw_readouts(painter: &egui::Painter, led: Rect) {
    for (label, value, y) in READOUTS {
        painter.text(
            Pos2::new(led.right() + 6.0, y),
            Align2::LEFT_BOTTOM,
            value,
            FontId::monospace(9.0),
            LED_GREEN,
        );
        painter.text(
            Pos2::new(led.right() + 30.0, y),
            Align2::LEFT_BOTTOM,
            label,
            FontId::proportional(8.0),
            theme::rgb(0x9a9a9a),
        );
    }
}

/// Paints the marquee and its scrolling track caption.
///
/// The text scrolls at 30 points per second and wraps around by one marquee
/// width plus 40 points, which reproduces the original's gap between passes.
fn draw_marquee(painter: &egui::Painter, marquee: Rect, time: f64, track_index: usize) {
    draw_inset(painter, marquee);
    let track = TRACKS[track_index];
    let title = format!("{}. {} - {}", track_index + 1, track.1, track.0);
    let scroll = ((time * 30.0) as f32) % (marquee.width() + 40.0);
    let clipped = painter.with_clip_rect(marquee.shrink(1.0));
    clipped.text(
        Pos2::new(marquee.left() + 3.0 - scroll, marquee.center().y),
        Align2::LEFT_CENTER,
        theme::ellipsize(&clipped, &title, &FontId::proportional(9.0), 2000.0),
        FontId::proportional(9.0),
        LED_GREEN,
    );
    painter.text(
        Pos2::new(marquee.right() + 6.0, marquee.center().y),
        Align2::LEFT_CENTER,
        "TIME",
        FontId::proportional(8.0),
        theme::rgb(0x9a9a9a),
    );
}

/// Paints the volume and balance sliders with their captions.
fn draw_sliders(
    ui: &mut Ui,
    painter: &egui::Painter,
    area: Rect,
    volume: &mut f32,
    balance: &mut f32,
) {
    let volume_bar = volume_rect(area);
    slider(ui, painter, volume_bar, Id::new("winamp-vol"), volume);
    slider_label(painter, volume_bar, "VOLUME");

    let balance_bar = balance_rect(area);
    slider(ui, painter, balance_bar, Id::new("winamp-bal"), balance);
    slider_label(painter, balance_bar, "BALANCE");
}

/// Paints the four toggle buttons. They are decoration until a toggle owns state.
fn draw_toggles(ui: &mut Ui, painter: &egui::Painter, area: Rect) {
    for (name, x) in TOGGLES {
        let rect = Rect::from_min_size(
            Pos2::new(area.left() + x, BODY_TOP + 76.0),
            egui::vec2(20.0, 12.0),
        );
        let response = ui.interact(rect, Id::new(("winamp-toggle", name)), Sense::click());
        draw_button(painter, rect, response.hovered(), false);
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            name,
            FontId::proportional(7.0),
            if response.hovered() {
                theme::rgb(0xffffff)
            } else {
                theme::rgb(0x8f8f8f)
            },
        );
    }
}

// ---- drawing helpers ---------------------------------------------------------

/// The transport and title-bar button shapes.
#[derive(Clone, Copy)]
enum Glyph {
    /// Skip to the previous track.
    Prev,
    /// Start playback.
    Play,
    /// Pause playback.
    Pause,
    /// Stop and rewind.
    Stop,
    /// Skip to the next track.
    Next,
    /// Stop and rewind, as Winamp's eject does without a disc tray.
    Eject,
    /// Title-bar minimise.
    Minimize,
    /// Title-bar close.
    Close,
}

/// Paints a sunken display well: black fill plus an inverted bevel.
fn draw_inset(painter: &egui::Painter, rect: Rect) {
    painter.rect_filled(rect, 0.0, LED_BG);
    theme::bevel(painter, rect, theme::rgb(0x0a0a0a), theme::rgb(0x5a5a5a));
}

/// Paints one beveled button in its pressed, hovered, or resting state.
fn draw_button(painter: &egui::Painter, rect: Rect, hovered: bool, pressed: bool) {
    let (top, mid, bottom) = if pressed {
        (
            theme::rgb(0x2a2a2a),
            theme::rgb(0x3a3a3a),
            theme::rgb(0x565656),
        )
    } else if hovered {
        (
            theme::rgb(0x8c8c8c),
            theme::rgb(0x6c6c6c),
            theme::rgb(0x4c4c4c),
        )
    } else {
        (
            theme::rgb(0x6a6a6a),
            theme::rgb(0x545454),
            theme::rgb(0x3e3e3e),
        )
    };
    theme::gradient(
        painter,
        rect,
        &[(0.0, top), (0.5, mid), (1.0, bottom)],
        true,
    );
    if pressed {
        theme::bevel(painter, rect, theme::rgb(0x141414), theme::rgb(0x8f8f8f));
    } else {
        theme::bevel(painter, rect, theme::rgb(0xb4b4b4), theme::rgb(0x141414));
    }
}

/// Paints one glyph centred in a button.
fn draw_glyph(painter: &egui::Painter, rect: Rect, glyph: Glyph) {
    let centre = rect.center();
    let foreground = theme::rgb(0x101010);
    let highlight = theme::rgb(0xd8d8d8);
    match glyph {
        Glyph::Play => {
            painter.add(Shape::convex_polygon(
                vec![
                    Pos2::new(centre.x - 4.0, centre.y - 6.0),
                    Pos2::new(centre.x + 5.0, centre.y),
                    Pos2::new(centre.x - 4.0, centre.y + 6.0),
                ],
                foreground,
                Stroke::new(1.0, highlight),
            ));
        }
        Glyph::Pause => {
            for offset in [-3.5, 1.5] {
                let bar = Rect::from_center_size(
                    Pos2::new(centre.x + offset, centre.y),
                    egui::vec2(3.0, 12.0),
                );
                painter.rect_filled(bar, 0.0, foreground);
                painter.rect_stroke(bar, 0.0, Stroke::new(1.0, highlight), StrokeKind::Outside);
            }
        }
        Glyph::Stop => {
            let square = Rect::from_center_size(centre, egui::vec2(9.0, 9.0));
            painter.rect_filled(square, 0.0, foreground);
            painter.rect_stroke(
                square,
                0.0,
                Stroke::new(1.0, highlight),
                StrokeKind::Outside,
            );
        }
        Glyph::Next => {
            for offset in [-4.0, 1.5] {
                painter.add(Shape::convex_polygon(
                    vec![
                        Pos2::new(centre.x + offset, centre.y - 6.0),
                        Pos2::new(centre.x + offset + 6.0, centre.y),
                        Pos2::new(centre.x + offset, centre.y + 6.0),
                    ],
                    foreground,
                    Stroke::new(1.0, highlight),
                ));
            }
            let bar =
                Rect::from_center_size(Pos2::new(centre.x + 8.0, centre.y), egui::vec2(2.0, 12.0));
            painter.rect_filled(bar, 0.0, foreground);
        }
        Glyph::Prev => {
            let bar =
                Rect::from_center_size(Pos2::new(centre.x - 8.0, centre.y), egui::vec2(2.0, 12.0));
            painter.rect_filled(bar, 0.0, foreground);
            for offset in [-1.5, 4.0] {
                painter.add(Shape::convex_polygon(
                    vec![
                        Pos2::new(centre.x + offset, centre.y - 6.0),
                        Pos2::new(centre.x + offset - 6.0, centre.y),
                        Pos2::new(centre.x + offset, centre.y + 6.0),
                    ],
                    foreground,
                    Stroke::new(1.0, highlight),
                ));
            }
        }
        Glyph::Eject => {
            painter.add(Shape::convex_polygon(
                vec![
                    Pos2::new(centre.x, centre.y - 6.0),
                    Pos2::new(centre.x + 6.0, centre.y + 1.0),
                    Pos2::new(centre.x - 6.0, centre.y + 1.0),
                ],
                foreground,
                Stroke::new(1.0, highlight),
            ));
            painter.rect_filled(
                Rect::from_center_size(Pos2::new(centre.x, centre.y + 5.0), egui::vec2(13.0, 3.0)),
                0.0,
                foreground,
            );
        }
        Glyph::Minimize => {
            painter.rect_filled(
                Rect::from_center_size(Pos2::new(centre.x, centre.y + 2.0), egui::vec2(6.0, 2.0)),
                0.0,
                theme::rgb(0xdfe6f2),
            );
        }
        Glyph::Close => {
            let pale = theme::rgb(0xdfe6f2);
            painter.line_segment(
                [
                    Pos2::new(centre.x - 3.0, centre.y - 3.0),
                    Pos2::new(centre.x + 3.0, centre.y + 3.0),
                ],
                Stroke::new(1.5, pale),
            );
            painter.line_segment(
                [
                    Pos2::new(centre.x + 3.0, centre.y - 3.0),
                    Pos2::new(centre.x - 3.0, centre.y + 3.0),
                ],
                Stroke::new(1.5, pale),
            );
        }
    }
}

/// Paints a title-bar glyph.
///
/// Exists as its own name because the title bar draws its buttons in a different
/// colour context from the transport strip; keeping the call site explicit makes
/// that difference visible when the two are restyled.
fn draw_title_glyph(painter: &egui::Painter, rect: Rect, glyph: Glyph) {
    draw_glyph(painter, rect, glyph);
}

/// Paints a slider's caption just above its track.
fn slider_label(painter: &egui::Painter, rect: Rect, label: &str) {
    painter.text(
        Pos2::new(rect.left() + 1.0, rect.top() - 1.0),
        Align2::LEFT_BOTTOM,
        label,
        FontId::proportional(7.0),
        theme::rgb(0x9a9a9a),
    );
}

/// Paints a horizontal slider and writes a drag back into `value`.
///
/// # Arguments
///
/// * `value` - position in 0..=1; the knob is inset by half its width so both
///   ends of the track reachable.
fn slider(ui: &mut Ui, painter: &egui::Painter, rect: Rect, id: Id, value: &mut f32) {
    let track = Rect::from_center_size(
        Pos2::new(rect.center().x, rect.bottom() - 3.0),
        egui::vec2(rect.width(), 6.0),
    );
    painter.rect_filled(track, 1.0, theme::rgb(0x151515));
    theme::bevel(painter, track, theme::rgb(0x0a0a0a), theme::rgb(0x565656));

    let filled = Rect::from_min_max(
        track.min,
        Pos2::new(track.left() + track.width() * *value, track.bottom()),
    );
    painter.rect_filled(filled, 1.0, theme::rgb(0x2f6d3a));

    let knob_width = 11.0;
    let knob = Rect::from_center_size(
        Pos2::new(
            rect.left() + knob_width / 2.0 + (rect.width() - knob_width) * *value,
            track.center().y,
        ),
        egui::vec2(knob_width, 11.0),
    );
    draw_button(painter, knob, false, false);

    let response = ui.interact(rect, id, Sense::click_and_drag());
    if !response.dragged() {
        return;
    }
    let Some(pointer) = response.interact_pointer_pos() else {
        return;
    };
    *value = ((pointer.x - rect.left() - knob_width / 2.0) / (rect.width() - knob_width))
        .clamp(0.0, 1.0);
}

/// Draws the seek bar; returns `true` when the user dragged it.
fn seek_bar(ui: &mut Ui, painter: &egui::Painter, rect: Rect, id: Id, value: &mut f32) -> bool {
    let track = Rect::from_center_size(rect.center(), egui::vec2(rect.width(), 6.0));
    painter.rect_filled(track, 1.0, theme::rgb(0x151515));
    theme::bevel(painter, track, theme::rgb(0x0a0a0a), theme::rgb(0x565656));
    let filled = Rect::from_min_max(
        track.min,
        Pos2::new(track.left() + track.width() * *value, track.bottom()),
    );
    painter.rect_filled(filled, 1.0, theme::rgb(0x2f6d3a));
    let knob_width = 9.0;
    let knob = Rect::from_center_size(
        Pos2::new(
            track.left() + knob_width / 2.0 + (track.width() - knob_width) * *value,
            track.center().y,
        ),
        egui::vec2(knob_width, 10.0),
    );
    draw_button(painter, knob, false, false);

    let response = ui.interact(rect, id, Sense::click_and_drag());
    if !response.dragged() {
        return false;
    }
    let Some(pointer) = response.interact_pointer_pos() else {
        return false;
    };
    *value = ((pointer.x - track.left() - knob_width / 2.0) / (track.width() - knob_width))
        .clamp(0.0, 1.0);
    true
}
