//! Paint — a working Microsoft Paint clone.
//!
//! The original WinXP app embeds `https://jspaint.app` in an `<iframe>`; this is
//! a native equivalent with the classic tool box, colour palette, zoom, undo /
//! redo and real PNG / BMP / JPEG open + save.
//!
//! The module is laid out like the app itself:
//!
//! 1. **State** — [`Paint`], its tools, dialogs and selection.
//! 2. **Raster primitives** — pixel, line and shape plotting into the canvas.
//! 3. **Editing** — undo, clipboard, selection and file I/O.
//! 4. **Painting** — layout, chrome, canvas and status bar.
//! 5. **Input** — one handler per tool, dispatched from [`Paint::handle_canvas_input`].
//! 6. **Menus and dialogs** — the command surface.
//!
//! Every canvas coordinate is in image space; conversion to screen space
//! happens through [`Paint::screen_of`] and [`Paint::canvas_of`] so zoom and
//! scroll are applied in exactly one place.

use ab_glyph::{Font, FontRef, PxScale, ScaleFont};
use egui::{
    Align2, Color32, FontId, Id, Pos2, Rect, Sense, Stroke, StrokeKind, TextureHandle,
    TextureOptions, Ui, Vec2,
};

use crate::apps::{AppCtx, XpApp};
use crate::ui::fonts;
use crate::ui::menu::{self, DropdownMenu, DropdownState, MenuItem, Symbol};
use crate::ui::theme;

// ---------------------------------------------------------------------------
// Layout constants
// ---------------------------------------------------------------------------

/// Height of the menu bar strip, matching XP's menu font metrics.
const MENU_H: f32 = 20.0;

/// Width of the left-hand tool box column.
const TOOLBOX_W: f32 = 56.0;

/// Edge length of one tool button, including its bevel.
const TOOL_BTN: f32 = 25.0;

/// Height of the colour palette strip above the status bar.
const PALETTE_H: f32 = 42.0;

/// Height of the status bar along the bottom edge.
const STATUS_H: f32 = 20.0;

/// Edge length of one palette swatch.
const SWATCH: f32 = 15.0;

/// Maximum number of canvas snapshots kept for Undo.
const UNDO_LIMIT: usize = 40;

/// The classic 28-colour Paint palette (two rows of fourteen).
const PALETTE: [[u32; 14]; 2] = [
    [
        0x000000, 0x808080, 0x800000, 0x808000, 0x008000, 0x008080, 0x000080, 0x800080, 0x808040,
        0x004040, 0x0080FF, 0x004080, 0x8000FF, 0x804000,
    ],
    [
        0xFFFFFF, 0xC0C0C0, 0xFF0000, 0xFFFF00, 0x00FF00, 0x00FFFF, 0x0000FF, 0xFF00FF, 0xFFFF80,
        0x00FF80, 0x80FFFF, 0x8080FF, 0xFF0080, 0xFF8040,
    ],
];

/// The thirty-two pixels of the ribbon underneath a selected tool.
const TOOL_SELECTED_FILL: Color32 = Color32::from_rgb(0xb4, 0xb4, 0xb4);

/// Hover wash used by tool buttons, size rows and fill rows.
const TOOL_HOVER_FILL: Color32 = Color32::from_rgb(0xd8, 0xd8, 0xd8);

/// Face colour of every XP control surface in this window.
const FACE: Color32 = Color32::from_rgb(0xc0, 0xc0, 0xc0);

/// Dark edge used by the bevels and the canvas well.
const SHADE: Color32 = Color32::from_rgb(0x80, 0x80, 0x80);

// ---------------------------------------------------------------------------
// Window layout
// ---------------------------------------------------------------------------

/// The five regions Paint divides its content area into.
///
/// Computed once per frame so the paint order and the hit-testing code agree on
/// the same geometry instead of each recomputing offsets.
struct Layout {
    /// The tool box column on the left.
    toolbox: Rect,
    /// The palette strip above the status bar.
    palette: Rect,
    /// The status bar along the bottom.
    status: Rect,
    /// The canvas viewport between the tool box and the palette.
    view: Rect,
}

impl Layout {
    /// Splits the content area into Paint's five regions.
    ///
    /// The status bar is anchored to the bottom, the palette sits directly
    /// above it, and the view takes everything left over beside the tool box.
    fn for_area(area: Rect) -> Self {
        let menu = Rect::from_min_size(area.min, Vec2::new(area.width(), MENU_H));
        let status = Rect::from_min_max(Pos2::new(area.left(), area.bottom() - STATUS_H), area.max);
        let palette = Rect::from_min_max(
            Pos2::new(area.left(), status.top() - PALETTE_H),
            Pos2::new(area.right(), status.top()),
        );
        let toolbox = Rect::from_min_max(
            Pos2::new(area.left(), menu.bottom()),
            Pos2::new(area.left() + TOOLBOX_W, palette.top()),
        );
        let view = Rect::from_min_max(
            Pos2::new(toolbox.right(), menu.bottom()),
            Pos2::new(area.right(), palette.top()),
        );
        Self {
            toolbox,
            palette,
            status,
            view,
        }
    }
}

/// Where the pointer is on the canvas, in image coordinates.
///
/// Stored as a plain `Pos2` because every tool works in image space; the
/// screen-space position is recomputed only for painting.
type CanvasPoint = Pos2;

// ---------------------------------------------------------------------------
// Tools
// ---------------------------------------------------------------------------

/// One entry of the XP tool box.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    /// Free-form lasso selection.
    FreeSelect,
    /// Rectangular selection.
    Select,
    /// Eraser, which paints the background colour.
    Eraser,
    /// Flood fill.
    Fill,
    /// Colour picker (eyedropper).
    Picker,
    /// Zoom control.
    Magnifier,
    /// One-pixel pencil.
    Pencil,
    /// Multi-pixel brush.
    Brush,
    /// Airbrush spray.
    Airbrush,
    /// Text insertion.
    Text,
    /// Straight line.
    Line,
    /// Two-control-point curve.
    Curve,
    /// Rectangle.
    Rect,
    /// Multi-click polygon.
    Polygon,
    /// Ellipse.
    Ellipse,
    /// Rounded rectangle.
    RoundRect,
}

impl Tool {
    /// The tool box contents, in painting order (two columns, top to bottom).
    const ALL: [Tool; 16] = [
        Tool::FreeSelect,
        Tool::Select,
        Tool::Eraser,
        Tool::Fill,
        Tool::Picker,
        Tool::Magnifier,
        Tool::Pencil,
        Tool::Brush,
        Tool::Airbrush,
        Tool::Text,
        Tool::Line,
        Tool::Curve,
        Tool::Rect,
        Tool::Polygon,
        Tool::Ellipse,
        Tool::RoundRect,
    ];

    /// Whether the tool drags out a shape with an optional fill.
    fn is_shape(self) -> bool {
        matches!(
            self,
            Tool::Line | Tool::Curve | Tool::Rect | Tool::Polygon | Tool::Ellipse | Tool::RoundRect
        )
    }

    /// Whether the tool paints continuously while the pointer is down.
    fn is_freehand(self) -> bool {
        matches!(
            self,
            Tool::Pencil | Tool::Brush | Tool::Airbrush | Tool::Eraser
        )
    }

    /// Whether the tool box shows the line-width picker for this tool.
    ///
    /// Polygons are excluded because XP draws them with the thinnest line even
    /// when a width was chosen.
    fn has_size(self) -> bool {
        (self.is_shape() || self.is_freehand()) && self != Tool::Polygon
    }
}

// ---------------------------------------------------------------------------
// Document state
// ---------------------------------------------------------------------------

/// A rectangular selection that can be dragged before being stamped down.
struct Selection {
    /// The original region in image space, used for width and height.
    rect: Rect,
    /// The captured pixels, row-major.
    pixels: Vec<Color32>,
    /// Where the floating pixels currently sit in image space.
    pos: Pos2,
}

/// A pending text insertion.
struct TextState {
    /// Baseline origin of the text in image space.
    pos: Pos2,
    /// What the user has typed so far.
    buffer: String,
    /// Point size of the rendered glyphs.
    size: f32,
}

/// The modal dialog currently blocking the canvas, if any.
enum Dialog {
    /// No dialog; the canvas is interactive.
    None,
    /// Ask for a path to open.
    Open {
        /// Path typed by the user.
        path: String,
        /// Last open error, shown under the field.
        error: Option<String>,
    },
    /// Ask for a path to save to.
    SaveAs {
        /// Path typed by the user.
        path: String,
        /// Last save error, shown under the field.
        error: Option<String>,
    },
    /// Ask for a new canvas size.
    Attributes {
        /// Width field contents.
        w: String,
        /// Height field contents.
        h: String,
        /// Validation message, if the last OK was rejected.
        error: Option<String>,
    },
    /// The About box.
    About,
    /// The foreground/background colour editor.
    Colors,
}

/// A Microsoft Paint window.
///
/// The canvas is a flat `width * height` pixel buffer, row-major, and is
/// uploaded to a GPU texture only when `dirty` is set. All editing operations
/// mutate the buffer directly; the texture mirrors it at end of frame.
pub struct Paint {
    /// Currently selected tool.
    tool: Tool,
    /// Left-click colour.
    primary: Color32,
    /// Right-click colour, and the eraser's paint.
    secondary: Color32,
    /// Width of the selected tool in pixels.
    line_size: usize,
    /// Whether shape tools fill their interior.
    fill_shape: bool,
    /// Integer zoom factor (1, 2, 4 or 8).
    zoom: u32,
    /// The document pixels, row-major.
    canvas: Vec<Color32>,
    /// Document width in pixels.
    width: usize,
    /// Document height in pixels.
    height: usize,
    /// GPU copy of `canvas`, rebuilt when `dirty` is set.
    texture: Option<TextureHandle>,
    /// Set when the canvas changed and the texture needs re-uploading.
    dirty: bool,
    /// Scroll offset of the viewport, in screen points.
    view: Vec2,
    /// Image-space point where the current drag started.
    drag_start: Option<Pos2>,
    /// Most recent image-space point of the current drag.
    drag_last: Option<Pos2>,
    /// Snapshot of the canvas before the current drag, restored each frame so
    /// shape previews do not accumulate.
    preview: Option<Vec<Color32>>,
    /// Image-space pointer position, when the pointer is over the canvas.
    cursor: Option<CanvasPoint>,
    /// Points placed so far for the polygon tool.
    polygon: Vec<Pos2>,
    /// Endpoints of a curve awaiting its bend control point.
    curve_base: Option<(Pos2, Pos2)>,
    /// Floating selection, if one is being dragged.
    selection: Option<Selection>,
    /// Copied pixels plus their width and height.
    clipboard: Option<(Vec<Color32>, usize, usize)>,
    /// Pending text insertion.
    text: Option<TextState>,
    /// Undo stack, oldest first; capped at [`UNDO_LIMIT`].
    undo: Vec<Vec<Color32>>,
    /// Redo stack, newest first.
    redo: Vec<Vec<Color32>>,
    /// Path of the open document, when it has one.
    path: Option<String>,
    /// The modal dialog blocking the canvas, if any.
    dialog: Dialog,
    /// Open dropdown state for the menu bar.
    menu: DropdownState,
    /// One-line message shown in the status bar.
    status: String,
    /// xorshift state for the airbrush's random spray.
    rng: u32,
}

impl Default for Paint {
    /// A new 640×480 white document with the pencil selected.
    fn default() -> Self {
        Self {
            tool: Tool::Pencil,
            primary: Color32::BLACK,
            secondary: Color32::WHITE,
            line_size: 1,
            fill_shape: false,
            zoom: 1,
            canvas: vec![Color32::WHITE; 640 * 480],
            width: 640,
            height: 480,
            texture: None,
            dirty: true,
            view: Vec2::ZERO,
            drag_start: None,
            drag_last: None,
            preview: None,
            cursor: None,
            polygon: Vec::new(),
            curve_base: None,
            selection: None,
            clipboard: None,
            text: None,
            undo: Vec::new(),
            redo: Vec::new(),
            path: None,
            dialog: Dialog::None,
            menu: DropdownState::default(),
            status: String::new(),
            rng: 0x1234_5678,
        }
    }
}

// ---------------------------------------------------------------------------
// Raster primitives
// ---------------------------------------------------------------------------

impl Paint {
    /// Converts an image point to a linear index, or `None` when off-canvas.
    ///
    /// Every write to `canvas` goes through this so out-of-bounds drawing during
    /// a drag is silently clipped instead of panicking.
    fn idx(&self, x: i32, y: i32) -> Option<usize> {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return None;
        }
        Some(y as usize * self.width + x as usize)
    }

    /// Paints one pixel with a square brush of `size` pixels.
    ///
    /// The brush is centred on `(x, y)`; even sizes therefore bias up-left, as
    /// XP's own round brush does at these widths.
    fn plot(&mut self, x: i32, y: i32, color: Color32, size: usize) {
        let radius = (size as i32 - 1) / 2;
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                if let Some(index) = self.idx(x + dx, y + dy) {
                    self.canvas[index] = color;
                }
            }
        }
    }

    /// Draws a Bresenham line with the square brush.
    ///
    /// Used for every freehand stroke and shape edge; keeping one line routine
    /// means the preview and the committed pixels are identical.
    fn line(&mut self, a: Pos2, b: Pos2, color: Color32, size: usize) {
        let (x0, y0) = (a.x.round() as i32, a.y.round() as i32);
        let (x1, y1) = (b.x.round() as i32, b.y.round() as i32);
        let (dx, dy) = ((x1 - x0).abs(), -(y1 - y0).abs());
        let (sx, sy) = (if x0 < x1 { 1 } else { -1 }, if y0 < y1 { 1 } else { -1 });
        let mut err = dx + dy;
        let (mut x, mut y) = (x0, y0);
        loop {
            self.plot(x, y, color, size);
            if x == x1 && y == y1 {
                break;
            }
            let doubled = 2 * err;
            if doubled >= dy {
                err += dy;
                x += sx;
            }
            if doubled <= dx {
                err += dx;
                y += sy;
            }
        }
    }

    /// Draws an axis-aligned rectangle, optionally filling its interior first.
    fn rect(&mut self, a: Pos2, b: Pos2, color: Color32, size: usize, fill: Option<Color32>) {
        let bounds = Rect::from_two_pos(a, b);
        let (x0, y0) = (bounds.left().round() as i32, bounds.top().round() as i32);
        let (x1, y1) = (
            bounds.right().round() as i32,
            bounds.bottom().round() as i32,
        );
        if let Some(fill_color) = fill {
            self.fill_rect_pixels(x0, y0, x1, y1, fill_color);
        }
        for x in x0..=x1 {
            self.plot(x, y0, color, size);
            self.plot(x, y1, color, size);
        }
        for y in y0..=y1 {
            self.plot(x0, y, color, size);
            self.plot(x1, y, color, size);
        }
    }

    /// Fills a closed integer rectangle with single pixels.
    fn fill_rect_pixels(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: Color32) {
        for y in y0..=y1 {
            for x in x0..=x1 {
                self.plot(x, y, color, 1);
            }
        }
    }

    /// Draws a rectangle with elliptical corners and an optional fill.
    fn round_rect(&mut self, a: Pos2, b: Pos2, color: Color32, size: usize, fill: Option<Color32>) {
        let bounds = Rect::from_two_pos(a, b);
        let radius = (bounds.width().min(bounds.height()) / 5.0).max(2.0);
        self.paint_masked_shape(
            bounds,
            |x, y| rounded_rect_contains(bounds, radius, x, y),
            color,
            size,
            fill,
        );
    }

    /// Draws an ellipse inscribed in the drag rectangle, with an optional fill.
    fn ellipse(&mut self, a: Pos2, b: Pos2, color: Color32, size: usize, fill: Option<Color32>) {
        let bounds = Rect::from_two_pos(a, b);
        self.paint_masked_shape(
            bounds,
            |x, y| ellipse_contains(bounds, x, y),
            color,
            size,
            fill,
        );
    }

    /// Paints a shape described by a pixel mask.
    ///
    /// A pixel is an edge when it is inside the mask but at least one of its
    /// four neighbours is not; edges take the tool colour, interiors take the
    /// fill colour. This is the single place that decides what "outline" means
    /// for rounded rectangles and ellipses.
    fn paint_masked_shape(
        &mut self,
        bounds: Rect,
        inside: impl Fn(i32, i32) -> bool,
        color: Color32,
        size: usize,
        fill: Option<Color32>,
    ) {
        let (x0, y0) = (bounds.left().round() as i32, bounds.top().round() as i32);
        let (x1, y1) = (
            bounds.right().round() as i32,
            bounds.bottom().round() as i32,
        );
        for y in y0..=y1 {
            for x in x0..=x1 {
                self.paint_masked_pixel(
                    &inside,
                    MaskedPixel {
                        x,
                        y,
                        color,
                        size,
                        fill,
                    },
                );
            }
        }
    }

    /// Paints one pixel of a masked shape, with edge detection.
    fn paint_masked_pixel(&mut self, inside: &impl Fn(i32, i32) -> bool, pixel: MaskedPixel) {
        let MaskedPixel {
            x,
            y,
            color,
            size,
            fill,
        } = pixel;
        if !inside(x, y) {
            return;
        }
        let edge = !(inside(x - 1, y) && inside(x + 1, y) && inside(x, y - 1) && inside(x, y + 1));
        if edge {
            self.plot(x, y, color, size);
        } else if let Some(fill_color) = fill {
            self.plot(x, y, fill_color, 1);
        }
    }

    /// Draws a closed polygon through `points`, optionally filling it.
    fn polygon_shape(
        &mut self,
        points: &[Pos2],
        color: Color32,
        size: usize,
        fill: Option<Color32>,
    ) {
        if points.len() < 2 {
            return;
        }
        if let Some(fill_color) = fill {
            self.fill_polygon(points, fill_color);
        }
        let mut previous = points[0];
        for &point in points.iter().skip(1) {
            self.line(previous, point, color, size);
            previous = point;
        }
        self.line(previous, points[0], color, size);
    }

    /// Floods the interior of a polygon with `color`.
    fn fill_polygon(&mut self, points: &[Pos2], color: Color32) {
        let bounds = Rect::from_points(points);
        for y in bounds.top().floor() as i32..=bounds.bottom().ceil() as i32 {
            for x in bounds.left().floor() as i32..=bounds.right().ceil() as i32 {
                if point_in_polygon(Pos2::new(x as f32 + 0.5, y as f32 + 0.5), points) {
                    self.plot(x, y, color, 1);
                }
            }
        }
    }

    /// Draws a quadratic Bézier curve flattened into short line segments.
    ///
    /// 64 segments is enough for a 640-pixel document at 8× zoom; fewer shows
    /// facets on long curves.
    fn curve(&mut self, a: Pos2, b: Pos2, control: Pos2, color: Color32, size: usize) {
        const STEPS: u32 = 64;
        let mut previous = a;
        for step in 1..=STEPS {
            let t = step as f32 / STEPS as f32;
            let mt = 1.0 - t;
            let point = Pos2::new(
                mt * mt * a.x + 2.0 * mt * t * control.x + t * t * b.x,
                mt * mt * a.y + 2.0 * mt * t * control.y + t * t * b.y,
            );
            self.line(previous, point, color, size);
            previous = point;
        }
    }

    /// Flood-fills the region of contiguous `target`-coloured pixels.
    ///
    /// Iterative on an explicit stack: a recursive fill would overflow on a
    /// 640×480 white canvas.
    fn flood_fill(&mut self, x: i32, y: i32, color: Color32) {
        let Some(start) = self.idx(x, y) else { return };
        let target = self.canvas[start];
        if target == color {
            return;
        }
        let mut stack = vec![(x, y)];
        while let Some((cx, cy)) = stack.pop() {
            let Some(index) = self.idx(cx, cy) else {
                continue;
            };
            if self.canvas[index] != target {
                continue;
            }
            self.canvas[index] = color;
            stack.push((cx + 1, cy));
            stack.push((cx - 1, cy));
            stack.push((cx, cy + 1));
            stack.push((cx, cy - 1));
        }
    }

    /// Sprays a disc of random dots, denser for wider brushes.
    fn airbrush(&mut self, at: Pos2, color: Color32, size: usize) {
        let radius = 4.0 + size as f32 * 2.0;
        let dots = 12 + size * 6;
        for _ in 0..dots {
            let angle = self.next_rand_f() * std::f32::consts::TAU;
            let distance = self.next_rand_f().sqrt() * radius;
            let x = at.x + angle.cos() * distance;
            let y = at.y + angle.sin() * distance;
            self.plot(x.round() as i32, y.round() as i32, color, 1);
        }
    }

    /// Advances the xorshift generator and returns its next value.
    ///
    /// Deterministic on purpose: the airbrush looks random but a replayed
    /// stroke produces the same pattern, which keeps tests stable.
    fn next_rand(&mut self) -> u32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        x
    }

    /// Returns a uniform value in `[0, 1)` from [`Paint::next_rand`].
    fn next_rand_f(&mut self) -> f32 {
        (self.next_rand() >> 8) as f32 / 16_777_216.0
    }

    /// Inverts every channel of every pixel.
    fn invert(&mut self) {
        for pixel in &mut self.canvas {
            *pixel = Color32::from_rgb(255 - pixel.r(), 255 - pixel.g(), 255 - pixel.b());
        }
        self.dirty = true;
    }

    /// Mirrors the canvas horizontally or vertically.
    fn flip(&mut self, horizontal: bool) {
        let (w, h) = (self.width, self.height);
        let mut next = vec![Color32::WHITE; w * h];
        for y in 0..h {
            for x in 0..w {
                let (sx, sy) = if horizontal {
                    (w - 1 - x, y)
                } else {
                    (x, h - 1 - y)
                };
                next[y * w + x] = self.canvas[sy * w + sx];
            }
        }
        self.canvas = next;
        self.dirty = true;
    }

    /// Rotates the canvas by a multiple of 90 degrees, clockwise.
    ///
    /// Quarter turns also swap the document dimensions; 180-degree turns do not
    /// change the buffer size.
    fn rotate(&mut self, degrees: u32) {
        match degrees % 360 {
            90 | 270 => self.rotate_quarter_turn(degrees),
            180 => self.canvas.reverse(),
            _ => {}
        }
        self.dirty = true;
    }

    /// Rotates by 90 or 270 degrees, swapping width and height.
    fn rotate_quarter_turn(&mut self, degrees: u32) {
        let (w, h) = (self.width, self.height);
        let mut next = vec![Color32::WHITE; w * h];
        for y in 0..h {
            for x in 0..w {
                if degrees % 360 == 90 {
                    next[x * h + (h - 1 - y)] = self.canvas[y * w + x];
                } else {
                    next[(w - 1 - x) * h + y] = self.canvas[y * w + x];
                }
            }
        }
        self.canvas = next;
        std::mem::swap(&mut self.width, &mut self.height);
    }

    /// Resizes the canvas, keeping the existing pixels at the top-left.
    fn resize(&mut self, w: usize, h: usize) {
        if w == 0 || h == 0 {
            return;
        }
        let mut next = vec![Color32::WHITE; w * h];
        let copy_w = self.width.min(w);
        let copy_h = self.height.min(h);
        for y in 0..copy_h {
            next[y * w..y * w + copy_w]
                .copy_from_slice(&self.canvas[y * self.width..y * self.width + copy_w]);
        }
        self.canvas = next;
        self.width = w;
        self.height = h;
        self.dirty = true;
    }
}

/// Whether a pixel centre lies inside a rounded rectangle.
///
/// The corner test clamps the point into the rectangle's inner box and then
/// compares its distance to the corner radius, which is the same construction
/// CSS uses for `border-radius`.
fn rounded_rect_contains(bounds: Rect, radius: f32, x: i32, y: i32) -> bool {
    let (fx, fy) = (x as f32, y as f32);
    if fx < bounds.left() || fx > bounds.right() || fy < bounds.top() || fy > bounds.bottom() {
        return false;
    }
    let nearest_x = fx.clamp(bounds.left() + radius, bounds.right() - radius);
    let nearest_y = fy.clamp(bounds.top() + radius, bounds.bottom() - radius);
    let (dx, dy) = (fx - nearest_x, fy - nearest_y);
    dx * dx + dy * dy <= radius * radius + 0.5
}

/// Whether a pixel centre lies inside the ellipse inscribed in `bounds`.
fn ellipse_contains(bounds: Rect, x: i32, y: i32) -> bool {
    let radius_x = (bounds.width() / 2.0).max(0.5);
    let radius_y = (bounds.height() / 2.0).max(0.5);
    let dx = (x as f32 - bounds.center().x) / radius_x;
    let dy = (y as f32 - bounds.center().y) / radius_y;
    dx * dx + dy * dy <= 1.0
}

/// Even-odd point-in-polygon test, used for the polygon tool's fill.
fn point_in_polygon(point: Pos2, polygon: &[Pos2]) -> bool {
    let mut inside = false;
    let mut previous = polygon.len() - 1;
    for current in 0..polygon.len() {
        let (pi, pj) = (polygon[current], polygon[previous]);
        if (pi.y > point.y) != (pj.y > point.y) {
            let t = (point.y - pi.y) / (pj.y - pi.y);
            if point.x < pi.x + t * (pj.x - pi.x) {
                inside = !inside;
            }
        }
        previous = current;
    }
    inside
}

/// One canvas coordinate and the paint style applied at it.
///
/// A masked shape visits every pixel of its bounding box; carrying the five
/// scalars in one value keeps the per-pixel helper down to the coordinate and
/// the style instead of two separate argument lists.
#[derive(Clone, Copy)]
struct MaskedPixel {
    /// Horizontal canvas coordinate.
    x: i32,
    /// Vertical canvas coordinate.
    y: i32,
    /// The tool colour, used on the shape's edge.
    color: Color32,
    /// Brush diameter in pixels.
    size: usize,
    /// Interior colour, when the shape is filled.
    fill: Option<Color32>,
}

/// A mutable pixel buffer together with the stride it is indexed by.
///
/// The text rasteriser works on the document canvas, which is a flat row-major
/// buffer. Pairing the slice with its dimensions lets each glyph sample know
/// whether it landed inside the image without threading two `usize`s through
/// every call.
struct Canvas<'a> {
    /// Row-major pixels, `width * height` long.
    pixels: &'a mut [Color32],
    /// Pixels per row.
    width: usize,
    /// Number of rows.
    height: usize,
}

/// Rasterises `text` into the canvas using the bundled Noto Sans font.
///
/// Text is composited with per-glyph coverage so the result looks antialiased
/// at 1× zoom, matching the original app's canvas text rather than egui's
/// screen-space text.
fn rasterize_text(canvas: &mut Canvas<'_>, pos: Pos2, text: &str, color: Color32, size: f32) {
    let Ok(font) = FontRef::try_from_slice(fonts::NOTO_SANS_REGULAR) else {
        return;
    };
    let scale = PxScale::from(size);
    let scaled = font.as_scaled(scale);
    let baseline = pos.y + scaled.ascent();
    let mut x = pos.x;
    for character in text.chars() {
        let glyph_id = scaled.glyph_id(character);
        let glyph = glyph_id.with_scale_and_position(scale, ab_glyph::point(x, baseline));
        if let Some(outline) = font.outline_glyph(glyph) {
            outline.draw(|gx, gy, coverage| {
                blend_glyph_pixel(canvas, &outline, gx, gy, coverage, color);
            });
        }
        x += scaled.h_advance(glyph_id);
    }
}

/// Blends one coverage sample of a glyph outline into the canvas.
fn blend_glyph_pixel(
    canvas: &mut Canvas<'_>,
    outline: &ab_glyph::OutlinedGlyph,
    gx: u32,
    gy: u32,
    coverage: f32,
    color: Color32,
) {
    let bounds = outline.px_bounds();
    let px = bounds.min.x as i32 + gx as i32;
    let py = bounds.min.y as i32 + gy as i32;
    if px < 0 || py < 0 || px >= canvas.width as i32 || py >= canvas.height as i32 {
        return;
    }
    let index = py as usize * canvas.width + px as usize;
    let background = canvas.pixels[index];
    let alpha = coverage.clamp(0.0, 1.0);
    canvas.pixels[index] = Color32::from_rgb(
        (color.r() as f32 * alpha + background.r() as f32 * (1.0 - alpha)) as u8,
        (color.g() as f32 * alpha + background.g() as f32 * (1.0 - alpha)) as u8,
        (color.b() as f32 * alpha + background.b() as f32 * (1.0 - alpha)) as u8,
    );
}

// ---------------------------------------------------------------------------
// Editing state: undo, selection, clipboard, files
// ---------------------------------------------------------------------------

impl Paint {
    /// Snapshots the canvas for Undo and clears the redo future.
    fn push_undo(&mut self) {
        self.undo.push(self.canvas.clone());
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Steps back one snapshot, making the current canvas the redo target.
    fn do_undo(&mut self) {
        if let Some(previous) = self.undo.pop() {
            self.redo
                .push(std::mem::replace(&mut self.canvas, previous));
            self.dirty = true;
        }
    }

    /// Steps forward one snapshot, making the current canvas undoable again.
    fn do_redo(&mut self) {
        if let Some(next) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.canvas, next));
            self.dirty = true;
        }
    }

    /// Starts a drag: snapshot for Undo and remember the pre-drag pixels.
    fn begin_stroke(&mut self) {
        self.push_undo();
        self.preview = Some(self.canvas.clone());
    }

    /// Restores the canvas to the state captured by [`Paint::begin_stroke`].
    fn restore_preview(&mut self) {
        if let Some(preview) = &self.preview {
            if preview.len() == self.canvas.len() {
                self.canvas.copy_from_slice(preview);
            }
        }
    }

    /// Ends a drag and settles tool-specific state.
    ///
    /// Curves keep their endpoints so the next drag only moves the bend; the
    /// selection tools capture the marquee into floating pixels.
    fn finish_stroke(&mut self) {
        if matches!(self.tool, Tool::Curve) {
            self.remember_curve_base();
            self.drag_start = None;
            self.drag_last = None;
            return;
        }
        if matches!(self.tool, Tool::Select | Tool::FreeSelect) {
            self.capture_dragged_selection();
        }
        self.drag_start = None;
        self.drag_last = None;
        self.preview = None;
    }

    /// Remembers a curve's two endpoints the first time a drag completes.
    ///
    /// Later drags move only the bend, so the base pair is written once and
    /// then left alone until the curve is committed.
    fn remember_curve_base(&mut self) {
        if self.curve_base.is_some() {
            return;
        }
        let (Some(start), Some(last)) = (self.drag_start, self.drag_last) else {
            return;
        };
        self.curve_base = Some((start, last));
    }

    /// Captures the marquee into a floating selection when none exists yet.
    fn capture_dragged_selection(&mut self) {
        if self.selection.is_some() {
            return;
        }
        let (Some(start), Some(last)) = (self.drag_start, self.drag_last) else {
            return;
        };
        self.capture_selection(Rect::from_two_pos(start, last));
    }

    /// Lifts the pixels inside `rect` into a floating selection.
    fn capture_selection(&mut self, rect: Rect) {
        let x0 = rect.left().floor().max(0.0) as usize;
        let y0 = rect.top().floor().max(0.0) as usize;
        let x1 = (rect.right().ceil() as usize).min(self.width);
        let y1 = (rect.bottom().ceil() as usize).min(self.height);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let (w, h) = (x1 - x0, y1 - y0);
        let mut pixels = Vec::with_capacity(w * h);
        for y in y0..y1 {
            for x in x0..x1 {
                pixels.push(self.canvas[y * self.width + x]);
            }
        }
        self.push_undo();
        self.selection = Some(Selection {
            rect: Rect::from_min_size(
                Pos2::new(x0 as f32, y0 as f32),
                Vec2::new(w as f32, h as f32),
            ),
            pixels,
            pos: Pos2::new(x0 as f32, y0 as f32),
        });
        self.status = format!("{w} x {h}");
    }

    /// Stamps the floating selection back into the canvas.
    fn commit_selection(&mut self) {
        let Some(selection) = self.selection.take() else {
            return;
        };
        let width = selection.rect.width() as usize;
        self.stamp_pixels(&selection.pixels, width, selection.pos);
    }

    /// Writes `pixels` into the canvas at `at`, clipping at the edges.
    ///
    /// Shared by paste, cut and selection commit so all three place pixels with
    /// identical rounding and clipping.
    fn stamp_pixels(&mut self, pixels: &[Color32], width: usize, at: Pos2) {
        for (index, pixel) in pixels.iter().enumerate() {
            let x = at.x.round() as i32 + (index % width) as i32;
            let y = at.y.round() as i32 + (index / width) as i32;
            if let Some(target) = self.idx(x, y) {
                self.canvas[target] = *pixel;
            }
        }
        self.dirty = true;
    }

    /// Removes the floating selection's original area by painting the
    /// background colour, leaving the pixels on the clipboard.
    fn erase_selection_source(&mut self) {
        let Some(selection) = self.selection.take() else {
            return;
        };
        let width = selection.rect.width() as usize;
        let background = self.secondary;
        let (px, py) = (selection.pos.x, selection.pos.y);
        for index in 0..selection.pixels.len() {
            let x = px.round() as i32 + (index % width) as i32;
            let y = py.round() as i32 + (index / width) as i32;
            if let Some(target) = self.idx(x, y) {
                self.canvas[target] = background;
            }
        }
        self.dirty = true;
    }

    /// Copies the selection to the clipboard, optionally cutting it.
    fn copy_selection(&mut self, cut: bool) {
        let Some(selection) = &self.selection else {
            return;
        };
        self.clipboard = Some((
            selection.pixels.clone(),
            selection.rect.width() as usize,
            selection.rect.height() as usize,
        ));
        if cut {
            self.erase_selection_source();
        }
    }

    /// Selects the whole document.
    fn select_all(&mut self) {
        let rect =
            Rect::from_min_size(Pos2::ZERO, Vec2::new(self.width as f32, self.height as f32));
        self.capture_selection(rect);
    }

    /// Writes the canvas to `path`, choosing the format from the extension.
    fn save_to(&mut self, path: &str) -> Result<(), String> {
        let bytes = self.canvas_rgba();
        let image = image::RgbaImage::from_raw(self.width as u32, self.height as u32, bytes)
            .ok_or_else(|| "invalid canvas".to_owned())?;
        image.save(path).map_err(|error| error.to_string())?;
        self.path = Some(path.to_owned());
        Ok(())
    }

    /// Serialises the canvas as row-major RGBA bytes with opaque alpha.
    fn canvas_rgba(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.width * self.height * 4);
        for pixel in &self.canvas {
            bytes.extend_from_slice(&[pixel.r(), pixel.g(), pixel.b(), 255]);
        }
        bytes
    }

    /// Loads an image file into the canvas, flattening alpha onto white.
    fn open_from(&mut self, path: &str) -> Result<(), String> {
        let image = image::open(path)
            .map_err(|error| error.to_string())?
            .to_rgba8();
        let (w, h) = image.dimensions();
        let mut canvas = Vec::with_capacity((w * h) as usize);
        for pixel in image.pixels() {
            canvas.push(flatten_onto_white(pixel[0], pixel[1], pixel[2], pixel[3]));
        }
        self.push_undo();
        self.canvas = canvas;
        self.width = w as usize;
        self.height = h as usize;
        self.path = Some(path.to_owned());
        self.view = Vec2::ZERO;
        self.selection = None;
        self.dirty = true;
        Ok(())
    }

    /// Clears the document to white, keeping its dimensions.
    fn new_document(&mut self) {
        self.push_undo();
        self.canvas = vec![Color32::WHITE; self.width * self.height];
        self.path = None;
        self.selection = None;
        self.dirty = true;
    }

    /// Converts an image point to screen space.
    fn screen_of(origin: Pos2, zoom: f32, canvas_point: Pos2) -> Pos2 {
        Pos2::new(
            origin.x + canvas_point.x * zoom,
            origin.y + canvas_point.y * zoom,
        )
    }

    /// Converts a screen point to image space.
    fn canvas_of(origin: Pos2, zoom: f32, screen_point: Pos2) -> Pos2 {
        Pos2::new(
            (screen_point.x - origin.x) / zoom,
            (screen_point.y - origin.y) / zoom,
        )
    }

    /// Returns the active colour for the pressed button.
    fn active_color(&self, secondary: bool) -> Color32 {
        if secondary {
            self.secondary
        } else {
            self.primary
        }
    }

    /// The fill for the current shape, when fill mode is on.
    fn shape_fill(&self, secondary: bool) -> Option<Color32> {
        if self.fill_shape {
            Some(self.active_color(secondary))
        } else {
            None
        }
    }
}

/// Composites one RGBA pixel onto a white background.
///
/// Paint has no alpha channel, so imported transparency becomes white rather
/// than the black that naive truncation would produce.
fn flatten_onto_white(r: u8, g: u8, b: u8, a: u8) -> Color32 {
    let alpha = a as f32 / 255.0;
    let mix = |channel: u8| (channel as f32 * alpha + 255.0 * (1.0 - alpha)) as u8;
    Color32::from_rgb(mix(r), mix(g), mix(b))
}

// ---------------------------------------------------------------------------
// Painting the chrome
// ---------------------------------------------------------------------------

impl XpApp for Paint {
    /// Draws the whole Paint window for one frame.
    ///
    /// Reads as the paint order of the app: menu, tool box, options, palette,
    /// canvas, chrome, overlays, status bar. Modal dialogs replace the middle
    /// of that sequence but keep the same chrome.
    fn ui(&mut self, ui: &mut Ui, ctx: &mut AppCtx) {
        let area = ctx.content_rect;
        let layout = Layout::for_area(area);
        let painter = ui.painter().clone();
        let p = &painter;

        if !matches!(self.dialog, Dialog::None) {
            self.draw_dialogs(ui, area);
            self.draw_chrome(p, &layout);
            return;
        }

        p.rect_filled(area, 0.0, FACE);
        self.draw_menu_bar(ui, ctx);
        self.draw_toolbox(ui, p, &layout);
        self.draw_tool_options(ui, p, &layout);
        self.draw_palette(ui, p, &layout);

        let (origin, zoom) = self.handle_canvas(ui, &layout);
        self.draw_chrome(p, &layout);
        self.paint_canvas_image(p, &layout, origin, zoom);
        self.draw_overlays(ui, p, &layout, origin, zoom);
        self.draw_status_bar(p, &layout);
    }
}

impl Paint {
    /// Draws the menu bar and dispatches the chosen command.
    fn draw_menu_bar(&mut self, ui: &mut Ui, ctx: &mut AppCtx) {
        let menus = self.build_menus();
        if let Some(command) = menu::menu_bar(ui, ctx.assets, &mut self.menu, &menus, MENU_H) {
            self.handle_menu(&command, ctx);
        }
    }

    /// Draws the sixteen tool buttons and records the selection.
    fn draw_toolbox(&mut self, ui: &mut Ui, p: &egui::Painter, layout: &Layout) {
        for (index, tool) in Tool::ALL.iter().enumerate() {
            let button = tool_button_rect(layout.toolbox, index);
            let response = ui.interact(button, Id::new(("paint-tool", index)), Sense::click());
            if response.clicked() {
                self.select_tool(*tool);
            }
            let fill = tool_button_fill(self.tool == *tool, response.hovered());
            p.rect_filled(button, 0.0, fill);
            theme::bevel(p, button, Color32::WHITE, SHADE);
            draw_tool_glyph(p, button, *tool);
        }
    }

    /// Switches tools, discarding any in-progress shape.
    fn select_tool(&mut self, tool: Tool) {
        if self.tool == tool {
            return;
        }
        self.flush_text();
        self.commit_selection();
        self.polygon.clear();
        self.curve_base = None;
        self.preview = None;
        self.tool = tool;
    }

    /// Draws the line-width and fill pickers under the tool box.
    fn draw_tool_options(&mut self, ui: &mut Ui, p: &egui::Painter, layout: &Layout) {
        let top = layout.toolbox.top() + 3.0 + 8.0 * TOOL_BTN + 6.0;
        let mut bottom = top;
        if self.tool.has_size() {
            bottom = self.draw_size_picker(ui, p, layout.toolbox, top);
        }
        if self.tool.is_shape() {
            self.draw_fill_picker(ui, p, layout.toolbox, bottom + 6.0);
        }
    }

    /// Draws the five line widths; returns the picker's bottom edge.
    fn draw_size_picker(&mut self, ui: &mut Ui, p: &egui::Painter, toolbox: Rect, top: f32) -> f32 {
        let sizes = Rect::from_min_size(
            Pos2::new(toolbox.left() + 8.0, top),
            Vec2::new(TOOLBOX_W - 16.0, 70.0),
        );
        p.rect_filled(sizes, 0.0, Color32::WHITE);
        p.rect_stroke(sizes, 0.0, Stroke::new(1.0, SHADE), StrokeKind::Inside);
        for size in 1..=5usize {
            let row = Rect::from_min_size(
                Pos2::new(
                    sizes.left() + 4.0,
                    sizes.top() + 4.0 + (size as f32 - 1.0) * 13.0,
                ),
                Vec2::new(sizes.width() - 8.0, 13.0),
            );
            let response = ui.interact(row, Id::new(("paint-size", size)), Sense::click());
            if response.clicked() {
                self.line_size = size;
            }
            if self.line_size == size {
                p.rect_filled(row, 0.0, TOOL_SELECTED_FILL);
            } else if response.hovered() {
                p.rect_filled(row, 0.0, Color32::from_rgb(0xdd, 0xdd, 0xdd));
            }
            draw_size_sample(p, row, size);
        }
        sizes.bottom()
    }

    /// Draws the outline/filled choice for shape tools.
    fn draw_fill_picker(&mut self, ui: &mut Ui, p: &egui::Painter, toolbox: Rect, top: f32) {
        let fills = Rect::from_min_size(
            Pos2::new(toolbox.left() + 4.0, top),
            Vec2::new(TOOLBOX_W - 8.0, 44.0),
        );
        p.rect_stroke(fills, 0.0, Stroke::new(1.0, SHADE), StrokeKind::Inside);
        for (index, filled) in [false, true].iter().enumerate() {
            let row = Rect::from_min_size(
                Pos2::new(fills.left() + 3.0, fills.top() + 3.0 + index as f32 * 19.0),
                Vec2::new(fills.width() - 6.0, 17.0),
            );
            let response = ui.interact(row, Id::new(("paint-fill", index)), Sense::click());
            if response.clicked() {
                self.fill_shape = *filled;
            }
            if self.fill_shape == *filled {
                p.rect_filled(row, 0.0, TOOL_SELECTED_FILL);
            }
            draw_fill_sample(p, row, *filled);
        }
    }

    /// Draws the 28 swatches and the foreground/background indicator.
    fn draw_palette(&mut self, ui: &mut Ui, p: &egui::Painter, layout: &Layout) {
        let palette = layout.palette;
        p.rect_filled(palette, 0.0, FACE);
        p.line_segment(
            [palette.left_top(), palette.right_top()],
            Stroke::new(1.0, SHADE),
        );
        for (row, colours) in PALETTE.iter().enumerate() {
            for (column, hex) in colours.iter().enumerate() {
                let swatch = Rect::from_min_size(
                    Pos2::new(
                        palette.left() + 5.0 + column as f32 * SWATCH,
                        palette.top() + 5.0 + row as f32 * SWATCH,
                    ),
                    Vec2::splat(SWATCH - 1.0),
                );
                let color = theme::rgb(*hex);
                let response = ui.interact(
                    swatch,
                    Id::new(("paint-swatch", row, column)),
                    Sense::click(),
                );
                self.draw_swatch(p, swatch, color, &response);
            }
        }
        self.draw_current_colors(p, palette);
    }

    /// Draws one palette square and applies clicks to the active colours.
    fn draw_swatch(
        &mut self,
        p: &egui::Painter,
        swatch: Rect,
        color: Color32,
        response: &egui::Response,
    ) {
        p.rect_filled(swatch, 0.0, color);
        if self.primary == color {
            p.rect_stroke(
                swatch.expand(1.0),
                0.0,
                Stroke::new(1.0, Color32::BLACK),
                StrokeKind::Outside,
            );
        } else if response.hovered() {
            p.rect_stroke(
                swatch,
                0.0,
                Stroke::new(1.0, Color32::WHITE),
                StrokeKind::Outside,
            );
        }
        if response.clicked() {
            self.primary = color;
        }
        if response.secondary_clicked() {
            self.secondary = color;
        }
    }

    /// Draws the overlapping foreground/background colour squares.
    fn draw_current_colors(&self, p: &egui::Painter, palette: Rect) {
        let x = palette.left() + 5.0 + 14.0 * SWATCH + 12.0;
        let y = palette.top() + 5.0;
        let back = Rect::from_min_size(Pos2::new(x + 6.0, y), Vec2::splat(17.0));
        let front = Rect::from_min_size(Pos2::new(x, y + 6.0), Vec2::splat(17.0));
        p.rect_filled(back, 0.0, self.secondary);
        p.rect_stroke(
            back,
            0.0,
            Stroke::new(1.0, Color32::BLACK),
            StrokeKind::Inside,
        );
        p.rect_filled(front, 0.0, self.primary);
        p.rect_stroke(
            front,
            0.0,
            Stroke::new(1.0, Color32::BLACK),
            StrokeKind::Inside,
        );
    }

    /// Handles canvas interaction and uploads the texture; returns the view
    /// transform so painting can reuse it.
    fn handle_canvas(&mut self, ui: &mut Ui, layout: &Layout) -> (Pos2, f32) {
        let zoom = self.zoom as f32;
        let origin = Pos2::new(
            layout.view.left() - self.view.x,
            layout.view.top() - self.view.y,
        );
        let response = ui.interact(layout.view, Id::new("paint-view"), Sense::click_and_drag());
        let hover = ui.ctx().input(|input| input.pointer.hover_pos());
        self.cursor = hover
            .filter(|position| layout.view.contains(*position))
            .map(|position| Paint::canvas_of(origin, zoom, position));

        self.handle_canvas_input(ui, &response, origin, zoom, layout.view);
        self.scroll_view(ui, layout.view);
        self.refresh_texture(ui);
        (origin, zoom)
    }

    /// Applies wheel scrolling while the pointer is over the canvas.
    fn scroll_view(&mut self, ui: &Ui, view: Rect) {
        let hover = ui.ctx().input(|input| input.pointer.hover_pos());
        if !hover.is_some_and(|position| view.contains(position)) {
            return;
        }
        let delta = ui.ctx().input(|input| input.smooth_scroll_delta);
        if delta == Vec2::ZERO {
            return;
        }
        self.view -= delta;
        self.clamp_view(view);
    }

    /// Re-uploads the canvas texture when the pixels changed.
    fn refresh_texture(&mut self, ui: &Ui) {
        if !self.dirty {
            return;
        }
        let image = egui::ColorImage::new([self.width, self.height], self.canvas.clone());
        self.texture = Some(
            ui.ctx()
                .load_texture("paint-canvas", image, TextureOptions::NEAREST),
        );
        self.dirty = false;
    }

    /// Clamps the scroll offset so the document cannot leave the viewport.
    fn clamp_view(&mut self, view: Rect) {
        let max_x = (self.width as f32 * self.zoom as f32 - view.width()).max(0.0);
        let max_y = (self.height as f32 * self.zoom as f32 - view.height()).max(0.0);
        self.view.x = self.view.x.clamp(0.0, max_x);
        self.view.y = self.view.y.clamp(0.0, max_y);
    }

    /// Paints the chrome panels around the canvas.
    ///
    /// The order here is deliberate: the panels are filled after the controls
    /// on top of them, so the tool box and palette read as recessed wells.
    fn draw_chrome(&self, p: &egui::Painter, layout: &Layout) {
        p.rect_filled(layout.toolbox, 0.0, FACE);
        p.rect_filled(layout.palette, 0.0, FACE);
        p.rect_filled(layout.status, 0.0, FACE);
        theme::bevel(p, layout.view.expand(2.0), SHADE, Color32::WHITE);
        p.rect_filled(layout.view, 0.0, SHADE);
    }

    /// Draws the document texture inside the viewport.
    fn paint_canvas_image(&self, p: &egui::Painter, layout: &Layout, origin: Pos2, zoom: f32) {
        let Some(texture) = &self.texture else {
            return;
        };
        let image_rect = Rect::from_min_size(
            origin,
            Vec2::new(self.width as f32 * zoom, self.height as f32 * zoom),
        );
        p.with_clip_rect(layout.view).image(
            texture.id(),
            image_rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    }

    /// Draws the status bar's hint and cursor readout.
    fn draw_status_bar(&self, p: &egui::Painter, layout: &Layout) {
        let status = layout.status;
        p.rect_filled(status, 0.0, FACE);
        p.line_segment(
            [status.left_top(), status.right_top()],
            Stroke::new(1.0, Color32::WHITE),
        );
        let hint = if self.status.is_empty() {
            "For Help, click Help Topics on the Help Menu."
        } else {
            self.status.as_str()
        };
        p.text(
            Pos2::new(status.left() + 6.0, status.center().y),
            Align2::LEFT_CENTER,
            hint,
            FontId::proportional(11.0),
            Color32::BLACK,
        );
        p.text(
            Pos2::new(status.right() - 6.0, status.center().y),
            Align2::RIGHT_CENTER,
            format!("{} x {}   {}%", self.width, self.height, self.zoom * 100),
            FontId::proportional(11.0),
            Color32::BLACK,
        );
    }
}

/// The rectangle of one tool button inside the tool box.
fn tool_button_rect(toolbox: Rect, index: usize) -> Rect {
    let column = (index % 2) as f32;
    let row = (index / 2) as f32;
    Rect::from_min_size(
        Pos2::new(
            toolbox.left() + 3.0 + column * TOOL_BTN,
            toolbox.top() + 3.0 + row * TOOL_BTN,
        ),
        Vec2::splat(TOOL_BTN - 1.0),
    )
}

/// Face colour of a tool button for its selected/hover state.
fn tool_button_fill(selected: bool, hovered: bool) -> Color32 {
    if selected {
        TOOL_SELECTED_FILL
    } else if hovered {
        TOOL_HOVER_FILL
    } else {
        FACE
    }
}

/// Draws the sample stroke for one line width in the size picker.
fn draw_size_sample(p: &egui::Painter, row: Rect, size: usize) {
    let middle = row.center().y;
    p.line_segment(
        [
            Pos2::new(row.left() + 3.0, middle),
            Pos2::new(row.right() - 3.0, middle),
        ],
        Stroke::new(size as f32, Color32::BLACK),
    );
}

/// Draws the outline-or-filled sample in the shape fill picker.
fn draw_fill_sample(p: &egui::Painter, row: Rect, filled: bool) {
    let swatch = Rect::from_min_size(
        Pos2::new(row.left() + 2.0, row.center().y - 5.0),
        Vec2::splat(10.0),
    );
    if filled {
        p.rect_filled(swatch, 0.0, Color32::BLACK);
    } else {
        p.rect_stroke(
            swatch,
            0.0,
            Stroke::new(1.0, Color32::BLACK),
            StrokeKind::Inside,
        );
    }
}

// ---------------------------------------------------------------------------
// Canvas input
// ---------------------------------------------------------------------------

impl Paint {
    /// Routes one frame of pointer input to the active tool.
    ///
    /// The curve tool is handled before the dispatch table because it has a
    /// two-stage interaction (drag the chord, then move the bend); everything
    /// else is a single drag or click handled by one function per tool.
    fn handle_canvas_input(
        &mut self,
        ui: &mut Ui,
        response: &egui::Response,
        origin: Pos2,
        zoom: f32,
        view: Rect,
    ) {
        let (primary_down, secondary_down) = ui
            .ctx()
            .input(|input| (input.pointer.primary_down(), input.pointer.secondary_down()));
        let secondary = secondary_down && !primary_down;
        let local = response
            .interact_pointer_pos()
            .filter(|position| view.contains(*position))
            .map(|position| Paint::canvas_of(origin, zoom, position));

        if self.tool == Tool::Curve {
            self.handle_curve_input(response, local, secondary);
            return;
        }

        if let Some(local) = local {
            self.dispatch_tool_input(ui, response, local, secondary);
        } else if self.drag_start.is_some() && !primary_down && !secondary_down {
            self.finish_stroke();
        }

        self.commit_polygon_on_right_click(response);
    }

    /// Handles the two-stage curve tool.
    fn handle_curve_input(
        &mut self,
        response: &egui::Response,
        local: Option<Pos2>,
        secondary: bool,
    ) {
        if let Some((a, b)) = self.curve_base {
            let control = self.cursor.unwrap_or(b);
            let color = self.active_color(secondary);
            self.restore_preview();
            self.curve(a, b, control, color, self.line_size);
            self.dirty = true;
            if response.clicked() {
                self.curve_base = None;
                self.preview = None;
            }
            return;
        }
        let Some(local) = local else {
            if self.drag_start.is_some() {
                self.finish_stroke();
            }
            return;
        };
        if self.drag_start.is_none() {
            self.begin_stroke();
            self.drag_start = Some(local);
        }
        self.drag_last = Some(local);
        let start = self.drag_start.unwrap_or(local);
        self.restore_preview();
        let color = self.active_color(secondary);
        self.line(start, local, color, self.line_size);
        self.dirty = true;
    }

    /// Dispatches a pointer position on the canvas to the active tool.
    fn dispatch_tool_input(
        &mut self,
        ui: &mut Ui,
        response: &egui::Response,
        local: Pos2,
        secondary: bool,
    ) {
        match self.tool {
            Tool::Pencil | Tool::Brush | Tool::Eraser => {
                self.handle_freehand(local, secondary);
            }
            Tool::Airbrush => self.handle_airbrush(local, secondary),
            Tool::Fill => self.handle_fill(local, secondary),
            Tool::Picker => self.handle_picker(response, local, secondary),
            Tool::Magnifier => self.handle_magnifier(ui, response, secondary),
            Tool::Line | Tool::Rect | Tool::RoundRect | Tool::Ellipse => {
                self.handle_shape_drag(local, secondary);
            }
            Tool::Polygon => self.handle_polygon(response, local, secondary),
            Tool::Select | Tool::FreeSelect => self.handle_selection_drag(local),
            Tool::Text => self.handle_text_click(response, local),
            Tool::Curve => {}
        }
    }

    /// Paints a freehand stroke from the previous point to `local`.
    fn handle_freehand(&mut self, local: Pos2, secondary: bool) {
        let color = if self.tool == Tool::Eraser {
            self.secondary
        } else {
            self.active_color(secondary)
        };
        if self.drag_start.is_none() {
            self.begin_stroke();
            self.drag_start = Some(local);
            self.drag_last = Some(local);
            self.plot(
                local.x.round() as i32,
                local.y.round() as i32,
                color,
                self.line_size,
            );
        } else {
            if let Some(last) = self.drag_last {
                self.line(last, local, color, self.line_size);
            }
            self.drag_last = Some(local);
        }
        self.dirty = true;
    }

    /// Sprays at `local` and remembers the stroke's start.
    fn handle_airbrush(&mut self, local: Pos2, secondary: bool) {
        if self.drag_start.is_none() {
            self.begin_stroke();
            self.drag_start = Some(local);
        }
        self.drag_last = Some(local);
        let color = self.active_color(secondary);
        self.airbrush(local, color, self.line_size);
        self.dirty = true;
    }

    /// Flood-fills once at the start of a click.
    fn handle_fill(&mut self, local: Pos2, secondary: bool) {
        if self.drag_start.is_some() {
            return;
        }
        self.begin_stroke();
        let color = self.active_color(secondary);
        self.flood_fill(local.x.round() as i32, local.y.round() as i32, color);
        self.preview = None;
        self.dirty = true;
    }

    /// Samples the colour under the pointer into the active slot.
    fn handle_picker(&mut self, response: &egui::Response, local: Pos2, secondary: bool) {
        if !(response.clicked() || response.drag_started()) {
            return;
        }
        let Some(index) = self.idx(local.x.round() as i32, local.y.round() as i32) else {
            return;
        };
        let sampled = self.canvas[index];
        if secondary {
            self.secondary = sampled;
        } else {
            self.primary = sampled;
        }
    }

    /// Doubles or halves the zoom on click.
    fn handle_magnifier(&mut self, ui: &Ui, response: &egui::Response, secondary: bool) {
        if !response.clicked() {
            return;
        }
        self.zoom = if secondary {
            (self.zoom / 2).max(1)
        } else {
            (self.zoom * 2).min(8)
        };
        let _ = ui;
    }

    /// Drags out a line, rectangle, rounded rectangle or ellipse.
    fn handle_shape_drag(&mut self, local: Pos2, secondary: bool) {
        if self.drag_start.is_none() {
            self.begin_stroke();
            self.drag_start = Some(local);
        }
        self.drag_last = Some(local);
        let start = self.drag_start.unwrap_or(local);
        let color = self.active_color(secondary);
        self.restore_preview();
        match self.tool {
            Tool::Line => self.line(start, local, color, self.line_size),
            Tool::Rect => self.rect(
                start,
                local,
                color,
                self.line_size,
                self.shape_fill(secondary),
            ),
            Tool::RoundRect => self.round_rect(
                start,
                local,
                color,
                self.line_size,
                self.shape_fill(secondary),
            ),
            Tool::Ellipse => self.ellipse(
                start,
                local,
                color,
                self.line_size,
                self.shape_fill(secondary),
            ),
            _ => {}
        }
        self.dirty = true;
    }

    /// Adds a polygon vertex, closing the shape on double click.
    fn handle_polygon(&mut self, response: &egui::Response, local: Pos2, secondary: bool) {
        if !response.clicked() {
            return;
        }
        if self.polygon.is_empty() {
            self.push_undo();
            self.preview = Some(self.canvas.clone());
        }
        let placed = self.polygon.len();
        self.polygon.push(local);
        if response.double_clicked() && placed >= 2 {
            self.close_polygon(secondary);
        }
    }

    /// Commits the polygon currently being drawn.
    fn close_polygon(&mut self, secondary: bool) {
        let color = self.active_color(secondary);
        let fill = self.shape_fill(secondary);
        let points = self.polygon.clone();
        self.polygon_shape(&points, color, self.line_size, fill);
        self.polygon.clear();
        self.preview = None;
        self.dirty = true;
    }

    /// Right-click closes an unfinished polygon.
    fn commit_polygon_on_right_click(&mut self, response: &egui::Response) {
        if self.tool != Tool::Polygon || !response.secondary_clicked() || self.polygon.len() < 2 {
            return;
        }
        self.close_polygon(true);
    }

    /// Moves a floating selection, or starts a new marquee.
    fn handle_selection_drag(&mut self, local: Pos2) {
        if let Some(selection) = self.selection.as_mut() {
            selection.pos = Pos2::new(
                local.x - selection.rect.width() / 2.0,
                local.y - selection.rect.height() / 2.0,
            );
            return;
        }
        if self.drag_start.is_none() {
            self.drag_start = Some(local);
        }
        self.drag_last = Some(local);
    }

    /// Places the text caret and starts a new insertion.
    fn handle_text_click(&mut self, response: &egui::Response, local: Pos2) {
        if !response.clicked() {
            return;
        }
        self.flush_text();
        self.text = Some(TextState {
            pos: local,
            buffer: String::new(),
            size: 20.0,
        });
    }

    /// Draws the marquee, polygon rubber band and text caret over the canvas.
    fn draw_overlays(
        &mut self,
        ui: &mut Ui,
        p: &egui::Painter,
        layout: &Layout,
        origin: Pos2,
        zoom: f32,
    ) {
        if ui.ctx().input(|input| input.key_pressed(egui::Key::Escape)) {
            self.flush_text();
        }
        let to_screen = |point: Pos2| Paint::screen_of(origin, zoom, point);
        self.draw_selection_overlay(p, &to_screen, zoom);
        self.draw_polygon_overlay(p, &to_screen);
        self.draw_text_overlay(ui, p, &to_screen);
        let _ = layout;
    }

    /// Draws the floating selection and its dashed marquee.
    fn draw_selection_overlay(
        &self,
        p: &egui::Painter,
        to_screen: &impl Fn(Pos2) -> Pos2,
        zoom: f32,
    ) {
        let Some(selection) = &self.selection else {
            return;
        };
        let width = selection.rect.width() as usize;
        for (index, pixel) in selection.pixels.iter().enumerate() {
            let c = Pos2::new(
                selection.pos.x + (index % width) as f32,
                selection.pos.y + (index / width) as f32,
            );
            let r = Rect::from_min_size(to_screen(c), Vec2::splat(zoom).max(Vec2::splat(1.0)));
            p.rect_filled(r, 0.0, *pixel);
        }
        let rect = Rect::from_min_size(
            to_screen(selection.pos),
            Vec2::new(
                selection.rect.width() * zoom,
                selection.rect.height() * zoom,
            ),
        );
        draw_dashed_rect(p, rect);
    }

    /// Draws the polygon's placed edges and the rubber band to the cursor.
    fn draw_polygon_overlay(&self, p: &egui::Painter, to_screen: &impl Fn(Pos2) -> Pos2) {
        if self.polygon.is_empty() {
            return;
        }
        let mut previous = to_screen(self.polygon[0]);
        for &point in self.polygon.iter().skip(1) {
            let screen = to_screen(point);
            p.line_segment([previous, screen], Stroke::new(1.0, self.primary));
            previous = screen;
        }
        if let Some(cursor) = self.cursor {
            p.line_segment(
                [previous, to_screen(cursor)],
                Stroke::new(1.0, self.primary),
            );
        }
    }

    /// Draws the in-canvas text field and commits it on Enter.
    fn draw_text_overlay(
        &mut self,
        ui: &mut Ui,
        p: &egui::Painter,
        to_screen: &impl Fn(Pos2) -> Pos2,
    ) {
        let text_color = self.primary;
        let font_size = self.text.as_ref().map(|text| text.size).unwrap_or(20.0);
        let mut commit = false;
        if let Some(text) = &mut self.text {
            let pos = to_screen(text.pos);
            let rect =
                Rect::from_min_size(Pos2::new(pos.x, pos.y - font_size), Vec2::new(320.0, 26.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                let edit = egui::TextEdit::singleline(&mut text.buffer)
                    .font(FontId::proportional(font_size))
                    .text_color(text_color)
                    .frame(egui::Frame::NONE)
                    .desired_width(300.0);
                let response = ui.add(edit);
                if !response.has_focus() {
                    response.request_focus();
                }
                if response.lost_focus()
                    && ui.ctx().input(|input| input.key_pressed(egui::Key::Enter))
                {
                    commit = true;
                }
            });
        }
        let _ = p;
        if commit {
            self.flush_text();
        }
    }

    /// Bakes the pending text into the canvas.
    fn flush_text(&mut self) {
        let Some(text) = self.text.take() else {
            return;
        };
        if text.buffer.is_empty() {
            return;
        }
        self.push_undo();
        let (w, h) = (self.width, self.height);
        let color = self.primary;
        let mut canvas = Canvas {
            pixels: &mut self.canvas,
            width: w,
            height: h,
        };
        rasterize_text(&mut canvas, text.pos, &text.buffer, color, text.size);
        self.dirty = true;
    }
}

/// Draws a one-pixel dashed rectangle with a 2-on/2-off pattern.
fn draw_dashed_rect(p: &egui::Painter, rect: Rect) {
    draw_dashed_horizontal_edges(p, rect);
    draw_dashed_vertical_edges(p, rect);
}

/// Draws the top and bottom dashed edges.
fn draw_dashed_horizontal_edges(p: &egui::Painter, rect: Rect) {
    let stroke = Stroke::new(1.0, Color32::BLACK);
    let mut x = rect.left();
    while x < rect.right() {
        let x2 = (x + 2.0).min(rect.right());
        p.line_segment(
            [Pos2::new(x, rect.top()), Pos2::new(x2, rect.top())],
            stroke,
        );
        p.line_segment(
            [Pos2::new(x, rect.bottom()), Pos2::new(x2, rect.bottom())],
            stroke,
        );
        x += 4.0;
    }
}

/// Draws the left and right dashed edges.
fn draw_dashed_vertical_edges(p: &egui::Painter, rect: Rect) {
    let stroke = Stroke::new(1.0, Color32::BLACK);
    let mut y = rect.top();
    while y < rect.bottom() {
        let y2 = (y + 2.0).min(rect.bottom());
        p.line_segment(
            [Pos2::new(rect.left(), y), Pos2::new(rect.left(), y2)],
            stroke,
        );
        p.line_segment(
            [Pos2::new(rect.right(), y), Pos2::new(rect.right(), y2)],
            stroke,
        );
        y += 4.0;
    }
}

// ---------------------------------------------------------------------------
// Menus
// ---------------------------------------------------------------------------

/// A command row in a Paint menu.
fn item(text: &str, enabled: bool) -> MenuItem {
    MenuItem::Item {
        icon: "",
        text: text.to_owned(),
        hotkey: String::new(),
        disabled: !enabled,
        symbol: Symbol::None,
    }
}

/// A menu row that opens a child list.
fn submenu(text: &str, items: Vec<MenuItem>) -> MenuItem {
    MenuItem::Submenu {
        icon: "",
        text: text.to_owned(),
        items,
        align_bottom: false,
    }
}

impl Paint {
    /// Builds the six menus, enabling commands that currently apply.
    fn build_menus(&self) -> Vec<DropdownMenu> {
        vec![
            self.file_menu(),
            self.edit_menu(),
            self.view_menu(),
            self.image_menu(),
            self.colors_menu(),
            self.help_menu(),
        ]
    }

    /// The File menu.
    fn file_menu(&self) -> DropdownMenu {
        DropdownMenu {
            label: "File",
            items: vec![
                item("New", true),
                item("Open...", true),
                item("Save", true),
                item("Save As...", true),
                MenuItem::Separator,
                item("Exit", true),
            ],
        }
    }

    /// The Edit menu, gated by undo/redo/selection/clipboard state.
    fn edit_menu(&self) -> DropdownMenu {
        let can_undo = !self.undo.is_empty();
        let can_redo = !self.redo.is_empty();
        let has_selection = self.selection.is_some();
        let has_clipboard = self.clipboard.is_some();
        DropdownMenu {
            label: "Edit",
            items: vec![
                item("Undo", can_undo),
                item("Repeat", can_redo),
                MenuItem::Separator,
                item("Cut", has_selection),
                item("Copy", has_selection),
                item("Paste", has_clipboard),
                item("Clear Selection", has_selection),
                MenuItem::Separator,
                item("Select All", true),
            ],
        }
    }

    /// The View menu.
    fn view_menu(&self) -> DropdownMenu {
        DropdownMenu {
            label: "View",
            items: vec![
                submenu(
                    "Zoom",
                    vec![
                        item("Normal Size", true),
                        item("Large Size", true),
                        item("Custom...", true),
                    ],
                ),
                item("View Bitmap", true),
            ],
        }
    }

    /// The Image menu.
    fn image_menu(&self) -> DropdownMenu {
        DropdownMenu {
            label: "Image",
            items: vec![
                submenu(
                    "Flip/Rotate",
                    vec![
                        item("Flip Horizontal", true),
                        item("Flip Vertical", true),
                        item("Rotate 90", true),
                        item("Rotate 180", true),
                        item("Rotate 270", true),
                    ],
                ),
                item("Invert Colors", true),
                item("Attributes...", true),
                item("Clear Image", true),
            ],
        }
    }

    /// The Colors menu.
    fn colors_menu(&self) -> DropdownMenu {
        DropdownMenu {
            label: "Colors",
            items: vec![item("Edit Colors...", true)],
        }
    }

    /// The Help menu.
    fn help_menu(&self) -> DropdownMenu {
        DropdownMenu {
            label: "Help",
            items: vec![item("About Paint", true)],
        }
    }

    /// Runs the command selected in the menu bar.
    fn handle_menu(&mut self, command: &str, ctx: &mut AppCtx) {
        match command {
            "New" => self.start_new_document(),
            "Open..." => self.start_open(),
            "Save" => self.save_current(),
            "Save As..." => self.start_save_as(),
            "Exit" => ctx.request_close(),
            "Undo" => {
                self.flush_text();
                self.do_undo();
            }
            "Repeat" => self.do_redo(),
            "Cut" => self.copy_selection(true),
            "Copy" => self.copy_selection(false),
            "Paste" => self.paste_clipboard(),
            "Clear Selection" => self.commit_selection(),
            "Select All" => {
                self.flush_text();
                self.select_all();
            }
            "Flip Horizontal" => self.apply_transform(|paint| paint.flip(true)),
            "Flip Vertical" => self.apply_transform(|paint| paint.flip(false)),
            "Rotate 90" => self.apply_transform(|paint| paint.rotate(90)),
            "Rotate 180" => self.apply_transform(|paint| paint.rotate(180)),
            "Rotate 270" => self.apply_transform(|paint| paint.rotate(270)),
            "Invert Colors" => self.apply_transform(|paint| paint.invert()),
            "Clear Image" => self.clear_image(),
            "Attributes..." => self.start_attributes(),
            "Normal Size" => self.zoom = 1,
            "Large Size" => self.zoom = 2,
            "Custom..." => self.zoom = 4,
            "Edit Colors..." => self.dialog = Dialog::Colors,
            "About Paint" => self.dialog = Dialog::About,
            _ => {}
        }
    }

    /// Settles pending edits, applies `transform`, and snapshots for Undo.
    fn apply_transform(&mut self, transform: impl FnOnce(&mut Self)) {
        self.flush_text();
        self.push_undo();
        transform(self);
    }

    /// Starts a blank document, committing any pending edit first.
    fn start_new_document(&mut self) {
        self.flush_text();
        self.commit_selection();
        self.new_document();
    }

    /// Opens the Open dialog, defaulting to the current path.
    fn start_open(&mut self) {
        self.flush_text();
        self.commit_selection();
        let path = self.path.clone().unwrap_or_else(|| "image.png".to_owned());
        self.dialog = Dialog::Open { path, error: None };
    }

    /// Saves to the known path, or opens Save As when there is none.
    fn save_current(&mut self) {
        self.flush_text();
        self.commit_selection();
        let Some(path) = self.path.clone() else {
            self.start_save_as();
            return;
        };
        match self.save_to(&path) {
            Ok(()) => self.status = format!("Saved {path}"),
            Err(error) => {
                self.dialog = Dialog::SaveAs {
                    path,
                    error: Some(error),
                }
            }
        }
    }

    /// Opens the Save As dialog.
    fn start_save_as(&mut self) {
        let path = self
            .path
            .clone()
            .unwrap_or_else(|| "untitled.png".to_owned());
        self.dialog = Dialog::SaveAs { path, error: None };
    }

    /// Opens the Attributes dialog with the current size.
    fn start_attributes(&mut self) {
        self.flush_text();
        self.commit_selection();
        self.dialog = Dialog::Attributes {
            w: self.width.to_string(),
            h: self.height.to_string(),
            error: None,
        };
    }

    /// Pastes the clipboard at the top-left and selects the pasted pixels.
    fn paste_clipboard(&mut self) {
        let Some((pixels, width, height)) = self.clipboard.clone() else {
            return;
        };
        self.push_undo();
        let at = Pos2::new(4.0, 4.0);
        self.stamp_pixels(&pixels, width, at);
        self.selection = Some(Selection {
            rect: Rect::from_min_size(at, Vec2::new(width as f32, height as f32)),
            pixels,
            pos: at,
        });
    }

    /// Clears the canvas to white.
    fn clear_image(&mut self) {
        self.flush_text();
        self.commit_selection();
        self.push_undo();
        self.canvas = vec![Color32::WHITE; self.width * self.height];
        self.dirty = true;
    }
}

// ---------------------------------------------------------------------------
// Dialogs
// ---------------------------------------------------------------------------

impl Paint {
    /// Draws the active modal dialog and applies its result.
    ///
    /// The dialog is moved out of `self` so its fields can be edited while the
    /// document methods run, then put back with any replacement dialog the
    /// action produced.
    fn draw_dialogs(&mut self, ui: &mut Ui, area: Rect) {
        let painter = ui.painter().clone();
        let p = &painter;
        let mut dialog = std::mem::replace(&mut self.dialog, Dialog::None);
        let rect = draw_dialog_frame(p, area, &dialog);

        let mut done: Option<Result<(), String>> = None;
        let mut cancelled = false;
        match &mut dialog {
            Dialog::Open { path, error } => {
                draw_path_row(ui, p, rect, path, error);
                let (ok, cancel) = draw_buttons(ui, p, rect, "Open");
                if ok {
                    done = Some(self.open_from(path));
                }
                cancelled = cancel;
            }
            Dialog::SaveAs { path, error } => {
                draw_path_row(ui, p, rect, path, error);
                let (ok, cancel) = draw_buttons(ui, p, rect, "Save");
                if ok {
                    done = Some(self.save_to(path));
                }
                cancelled = cancel;
            }
            Dialog::Attributes { w, h, error } => {
                let attributes = self.draw_attributes_dialog(
                    ui,
                    p,
                    rect,
                    AttributesForm {
                        width: w,
                        height: h,
                        error,
                    },
                );
                done = attributes.0;
                cancelled = attributes.1;
            }
            Dialog::Colors => {
                cancelled = self.draw_colors_dialog(ui, p, rect);
            }
            Dialog::About => {
                cancelled = draw_about_dialog(ui, p, rect);
            }
            Dialog::None => {}
        }

        self.finish_dialog(&mut dialog, done, cancelled);
    }

    /// Applies a dialog's completion: success closes it, failure keeps it open.
    fn finish_dialog(
        &mut self,
        dialog: &mut Dialog,
        done: Option<Result<(), String>>,
        cancelled: bool,
    ) {
        if let Some(result) = done {
            match result {
                Ok(()) => {
                    *dialog = Dialog::None;
                    self.status = "Done.".to_owned();
                }
                Err(error) => report_dialog_error(dialog, error),
            }
        }
        if cancelled {
            *dialog = Dialog::None;
        }
        self.dialog = std::mem::replace(dialog, Dialog::None);
    }

    /// Draws the Attributes page; returns `(done, cancelled)`.
    fn draw_attributes_dialog(
        &mut self,
        ui: &mut Ui,
        p: &egui::Painter,
        rect: Rect,
        form: AttributesForm<'_>,
    ) -> (Option<Result<(), String>>, bool) {
        let AttributesForm {
            width,
            height,
            error,
        } = form;
        draw_field_label(p, rect, 44.0, "Width:");
        draw_field_label(p, rect, 70.0, "Height:");
        ui.put(
            Rect::from_min_size(
                Pos2::new(rect.left() + 80.0, rect.top() + 36.0),
                Vec2::new(120.0, 20.0),
            ),
            egui::TextEdit::singleline(width).font(FontId::monospace(12.0)),
        );
        ui.put(
            Rect::from_min_size(
                Pos2::new(rect.left() + 80.0, rect.top() + 62.0),
                Vec2::new(120.0, 20.0),
            ),
            egui::TextEdit::singleline(height).font(FontId::monospace(12.0)),
        );
        if let Some(message) = error {
            draw_error_line(p, rect, 92.0, message);
        }
        let (ok, cancel) = draw_buttons(ui, p, rect, "OK");
        if !ok {
            return (None, cancel);
        }
        match (
            width.trim().parse::<usize>(),
            height.trim().parse::<usize>(),
        ) {
            (Ok(w), Ok(h)) if w > 0 && h > 0 => {
                self.flush_text();
                self.push_undo();
                self.resize(w, h);
                self.view = Vec2::ZERO;
                (Some(Ok(())), cancel)
            }
            _ => {
                *error = Some("Enter positive whole numbers.".to_owned());
                (None, cancel)
            }
        }
    }

    /// Draws the colour editor; returns whether it was cancelled.
    fn draw_colors_dialog(&mut self, ui: &mut Ui, p: &egui::Painter, rect: Rect) -> bool {
        draw_field_label(p, rect, 44.0, "Foreground:");
        draw_field_label(p, rect, 80.0, "Background:");
        ui.put(
            Rect::from_min_size(
                Pos2::new(rect.left() + 100.0, rect.top() + 36.0),
                Vec2::new(28.0, 20.0),
            ),
            egui::Button::new("").fill(self.primary),
        );
        ui.put(
            Rect::from_min_size(
                Pos2::new(rect.left() + 100.0, rect.top() + 72.0),
                Vec2::new(28.0, 20.0),
            ),
            egui::Button::new("").fill(self.secondary),
        );
        let mut primary = self.primary;
        let mut secondary = self.secondary;
        draw_color_picker_row(ui, rect, 36.0, &mut primary);
        draw_color_picker_row(ui, rect, 72.0, &mut secondary);
        self.primary = primary;
        self.secondary = secondary;
        let (_, cancel) = draw_buttons(ui, p, rect, "Close");
        cancel
    }
}

/// The three editable fields of the Image ▸ Attributes dialog.
///
/// The width and height strings are the dialog's own draft values, and `error`
/// is where a rejected entry leaves its message; grouping them keeps the three
/// related `&mut`s from becoming three separate parameters.
struct AttributesForm<'a> {
    /// The draft width, as typed.
    width: &'a mut String,
    /// The draft height, as typed.
    height: &'a mut String,
    /// The validation message shown under the fields, if any.
    error: &'a mut Option<String>,
}

/// Draws the dialog backdrop, panel and title bar; returns the panel rect.
///
/// Sizes are fixed per dialog kind because XP's own boxes do not resize to
/// their content.
fn draw_dialog_frame(p: &egui::Painter, area: Rect, dialog: &Dialog) -> Rect {
    p.rect_filled(area, 0.0, FACE);
    let size = match dialog {
        Dialog::About => Vec2::new(370.0, 160.0),
        Dialog::Colors => Vec2::new(300.0, 150.0),
        _ => Vec2::new(380.0, 130.0),
    };
    let rect = Rect::from_center_size(area.center(), size);
    p.rect_filled(rect, 0.0, theme::rgb(0xd4d0c8));
    p.rect_stroke(rect, 0.0, Stroke::new(1.0, SHADE), StrokeKind::Inside);
    p.rect_filled(
        Rect::from_min_size(rect.min, Vec2::new(rect.width(), 20.0)),
        0.0,
        theme::rgb(0x0a246a),
    );
    p.text(
        Pos2::new(rect.left() + 6.0, rect.top() + 10.0),
        Align2::LEFT_CENTER,
        dialog_title(dialog),
        FontId::proportional(12.0),
        Color32::WHITE,
    );
    rect
}

/// The title bar caption for each dialog.
fn dialog_title(dialog: &Dialog) -> &'static str {
    match dialog {
        Dialog::Open { .. } => "Open",
        Dialog::SaveAs { .. } => "Save As",
        Dialog::Attributes { .. } => "Attributes",
        Dialog::Colors => "Edit Colors",
        Dialog::About => "About Paint",
        Dialog::None => "",
    }
}

/// Draws a left-aligned field label inside a dialog.
fn draw_field_label(p: &egui::Painter, rect: Rect, top: f32, label: &str) {
    p.text(
        Pos2::new(rect.left() + 14.0, rect.top() + top),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.0),
        Color32::BLACK,
    );
}

/// Draws a validation message in the XP error red.
fn draw_error_line(p: &egui::Painter, rect: Rect, top: f32, message: &str) {
    p.text(
        Pos2::new(rect.left() + 14.0, rect.top() + top),
        Align2::LEFT_CENTER,
        message,
        FontId::proportional(11.0),
        Color32::from_rgb(0x90, 0x00, 0x00),
    );
}

/// Draws the colour-well button used by the colour editor.
fn draw_color_picker_row(ui: &mut Ui, rect: Rect, top: f32, value: &mut Color32) {
    let row = Rect::from_min_size(
        Pos2::new(rect.left() + 136.0, rect.top() + top),
        Vec2::new(120.0, 20.0),
    );
    ui.scope_builder(egui::UiBuilder::new().max_rect(row), |ui| {
        ui.color_edit_button_srgba(value);
    });
}

/// Draws the file-name row shared by Open and Save As.
fn draw_path_row(
    ui: &mut Ui,
    p: &egui::Painter,
    rect: Rect,
    path: &mut String,
    error: &Option<String>,
) {
    draw_field_label(p, rect, 40.0, "File name:");
    ui.put(
        Rect::from_min_size(
            Pos2::new(rect.left() + 82.0, rect.top() + 32.0),
            Vec2::new(rect.width() - 100.0, 20.0),
        ),
        egui::TextEdit::singleline(path).font(FontId::monospace(12.0)),
    );
    if let Some(message) = error {
        draw_error_line(p, rect, 66.0, message);
    }
}

/// Draws the About page; returns whether it was dismissed.
fn draw_about_dialog(ui: &mut Ui, p: &egui::Painter, rect: Rect) -> bool {
    p.text(
        Pos2::new(rect.left() + 16.0, rect.top() + 46.0),
        Align2::LEFT_TOP,
        "Microsoft Paint — native Rust clone\n\nReference: jspaint.app\nSupports PNG, BMP and JPEG open/save.",
        FontId::proportional(12.0),
        Color32::BLACK,
    );
    let (_, cancel) = draw_buttons(ui, p, rect, "OK");
    cancel
}

/// Draws a dialog's primary and Cancel buttons; returns `(primary, cancel)`.
fn draw_buttons(ui: &mut Ui, p: &egui::Painter, rect: Rect, primary: &str) -> (bool, bool) {
    let y = rect.bottom() - 34.0;
    let primary_rect =
        Rect::from_min_size(Pos2::new(rect.right() - 88.0, y), Vec2::new(75.0, 23.0));
    let cancel_rect = Rect::from_min_size(
        Pos2::new(rect.right() - 8.0 - 75.0 - 6.0 - 75.0, y),
        Vec2::new(75.0, 23.0),
    );
    let primary_clicked = draw_dialog_button(ui, p, primary_rect, primary);
    let cancel_clicked = draw_dialog_button(ui, p, cancel_rect, "Cancel");
    (primary_clicked, cancel_clicked)
}

/// Draws one 75×23 dialog button and reports a click.
fn draw_dialog_button(ui: &mut Ui, p: &egui::Painter, rect: Rect, label: &str) -> bool {
    let response = ui.interact(rect, Id::new(("paint-dlg", label)), Sense::click());
    p.rect_filled(rect, 0.0, theme::rgb(0xd4d0c8));
    theme::bevel(p, rect, Color32::WHITE, SHADE);
    if response.hovered() {
        p.rect_stroke(
            rect,
            0.0,
            Stroke::new(1.0, Color32::from_rgb(0x00, 0x00, 0x80)),
            StrokeKind::Inside,
        );
    }
    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(12.0),
        Color32::BLACK,
    );
    response.clicked()
}

/// Stores a failed dialog action in the open error slot, when it has one.
fn report_dialog_error(dialog: &mut Dialog, error: String) {
    match dialog {
        Dialog::Open { error: slot, .. } | Dialog::SaveAs { error: slot, .. } => {
            *slot = Some(error);
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Tool glyphs
// ---------------------------------------------------------------------------

/// Draws the icon for `tool` inside its button.
fn draw_tool_glyph(p: &egui::Painter, rect: Rect, tool: Tool) {
    let center = rect.center();
    let stroke = Stroke::new(1.0, Color32::BLACK);
    match tool {
        Tool::Pencil => draw_pencil_glyph(p, center, stroke),
        Tool::Brush => draw_brush_glyph(p, center, stroke),
        Tool::Eraser => draw_eraser_glyph(p, center, stroke),
        Tool::Fill => draw_fill_glyph(p, center, stroke),
        Tool::Picker => draw_picker_glyph(p, center, stroke),
        Tool::Magnifier => draw_magnifier_glyph(p, center, stroke),
        Tool::Line => draw_line_glyph(p, center, stroke),
        Tool::Curve => draw_curve_glyph(p, center, stroke),
        Tool::Rect => draw_rect_glyph(p, center, stroke, 0.0),
        Tool::RoundRect => draw_rect_glyph(p, center, stroke, 3.0),
        Tool::Polygon => draw_polygon_glyph(p, center, stroke),
        Tool::Ellipse => draw_ellipse_glyph(p, center, stroke),
        Tool::Text => draw_text_glyph(p, center),
        Tool::Airbrush => draw_airbrush_glyph(p, center),
        Tool::Select => draw_select_glyph(p, center),
        Tool::FreeSelect => draw_free_select_glyph(p, center),
    }
}

/// Pencil glyph: diagonal body with a rounded tip.
fn draw_pencil_glyph(p: &egui::Painter, c: Pos2, stroke: Stroke) {
    p.line_segment([c + Vec2::new(-5.0, 5.0), c + Vec2::new(3.0, -3.0)], stroke);
    p.circle_filled(c + Vec2::new(4.5, -4.5), 2.0, Color32::BLACK);
}

/// Brush glyph: thicker diagonal body with a wider tip.
fn draw_brush_glyph(p: &egui::Painter, c: Pos2, stroke: Stroke) {
    p.line_segment(
        [c + Vec2::new(-5.0, 4.0), c + Vec2::new(2.0, -3.0)],
        Stroke::new(2.0, stroke.color),
    );
    p.circle_filled(c + Vec2::new(4.5, -4.5), 2.5, Color32::BLACK);
}

/// Eraser glyph: a small outlined block.
fn draw_eraser_glyph(p: &egui::Painter, c: Pos2, stroke: Stroke) {
    p.rect_stroke(
        Rect::from_center_size(c + Vec2::new(0.0, 2.0), Vec2::new(12.0, 7.0)),
        1.0,
        stroke,
        StrokeKind::Inside,
    );
}

/// Fill glyph: a tilted bucket with a falling drop.
fn draw_fill_glyph(p: &egui::Painter, c: Pos2, stroke: Stroke) {
    p.add(egui::Shape::convex_polygon(
        vec![
            c + Vec2::new(-4.0, -5.0),
            c + Vec2::new(-7.0, 2.0),
            c + Vec2::new(0.0, 6.0),
            c + Vec2::new(4.0, -1.0),
        ],
        Color32::BLACK,
        stroke,
    ));
    p.line_segment(
        [c + Vec2::new(5.0, -7.0), c + Vec2::new(7.0, 3.0)],
        Stroke::new(2.0, Color32::BLACK),
    );
}

/// Picker glyph: a slanted pipette with a ring.
fn draw_picker_glyph(p: &egui::Painter, c: Pos2, stroke: Stroke) {
    p.line_segment([c + Vec2::new(-6.0, 6.0), c + Vec2::new(2.0, -2.0)], stroke);
    p.circle_stroke(c + Vec2::new(4.0, -4.0), 4.0, stroke);
}

/// Magnifier glyph: lens plus handle.
fn draw_magnifier_glyph(p: &egui::Painter, c: Pos2, stroke: Stroke) {
    p.circle_stroke(c + Vec2::new(-2.0, -2.0), 5.0, stroke);
    p.line_segment(
        [c + Vec2::new(2.0, 2.0), c + Vec2::new(7.0, 7.0)],
        Stroke::new(2.0, Color32::BLACK),
    );
}

/// Line glyph: one diagonal stroke.
fn draw_line_glyph(p: &egui::Painter, c: Pos2, stroke: Stroke) {
    p.line_segment([c + Vec2::new(-6.0, 6.0), c + Vec2::new(6.0, -6.0)], stroke);
}

/// Curve glyph: a three-point polyline standing in for a bend.
fn draw_curve_glyph(p: &egui::Painter, c: Pos2, stroke: Stroke) {
    p.add(egui::Shape::line(
        vec![
            c + Vec2::new(-6.0, 6.0),
            c + Vec2::new(-1.0, -4.0),
            c + Vec2::new(6.0, -6.0),
        ],
        stroke,
    ));
}

/// Rectangle glyph, square or rounded depending on `corner_radius`.
fn draw_rect_glyph(p: &egui::Painter, c: Pos2, stroke: Stroke, corner_radius: f32) {
    p.rect_stroke(
        Rect::from_center_size(c, Vec2::splat(12.0)),
        corner_radius,
        stroke,
        StrokeKind::Inside,
    );
}

/// Polygon glyph: a closed pentagon.
fn draw_polygon_glyph(p: &egui::Painter, c: Pos2, stroke: Stroke) {
    p.add(egui::Shape::closed_line(
        vec![
            c + Vec2::new(0.0, -6.0),
            c + Vec2::new(6.0, -1.0),
            c + Vec2::new(4.0, 6.0),
            c + Vec2::new(-4.0, 6.0),
            c + Vec2::new(-6.0, -1.0),
        ],
        stroke,
    ));
}

/// Ellipse glyph.
fn draw_ellipse_glyph(p: &egui::Painter, c: Pos2, stroke: Stroke) {
    p.circle_stroke(c, 6.0, stroke);
}

/// Text glyph: a bold capital A.
fn draw_text_glyph(p: &egui::Painter, c: Pos2) {
    p.text(
        c,
        Align2::CENTER_CENTER,
        "A",
        fonts::bold(15.0),
        Color32::BLACK,
    );
}

/// Airbrush glyph: a cluster of spray dots.
fn draw_airbrush_glyph(p: &egui::Painter, c: Pos2) {
    for (dx, dy) in [
        (-4.0, -3.0),
        (0.0, -5.0),
        (3.0, -2.0),
        (-2.0, 2.0),
        (2.0, 3.0),
        (-5.0, 1.0),
        (5.0, 0.0),
    ] {
        p.circle_filled(c + Vec2::new(dx, dy), 1.0, Color32::BLACK);
    }
}

/// Rectangular-selection glyph: a dashed box.
fn draw_select_glyph(p: &egui::Painter, c: Pos2) {
    draw_dashed_rect(p, Rect::from_center_size(c, Vec2::new(14.0, 12.0)));
}

/// Free-form-selection glyph: a dashed box with a lasso handle.
fn draw_free_select_glyph(p: &egui::Painter, c: Pos2) {
    draw_dashed_rect(p, Rect::from_center_size(c, Vec2::new(12.0, 10.0)));
    p.circle_filled(c + Vec2::new(-6.0, -5.0), 1.5, Color32::BLACK);
}
