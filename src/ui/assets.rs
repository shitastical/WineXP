//! Access to the binary's embedded art and the texture cache that backs it.
//!
//! Every shipped image lives under `assets/` and is baked into the executable
//! at build time by `build.rs`, which also generates `asset_bytes`. That means
//! the desktop works with no data files beside the binary, and a missing asset
//! becomes a `None` at runtime rather than a path error.
//!
//! [`Assets`] is the single owner of decoded GPU textures for the whole
//! session: fetching the same key twice reuses one upload.

use std::collections::HashMap;

use egui::{ColorImage, Context, Rect, TextureHandle, TextureOptions};

include!(concat!(env!("OUT_DIR"), "/assets_gen.rs"));

/// Texture cache for the embedded images.
///
/// Decoding and uploading are deferred until first use because a session may
/// never open most applications; eagerly uploading every asset would cost
/// memory and startup time for no visible result.
#[derive(Default)]
pub struct Assets {
    /// Decoded, uploaded textures keyed by asset path.
    textures: HashMap<String, TextureHandle>,
}

impl Assets {
    /// Creates an empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the texture for `path`, decoding and uploading it on first use.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the frame's context, used only when the asset must be
    ///   uploaded.
    /// * `path` - asset key relative to `assets/`, e.g. `windowsIcons/start.png`.
    ///
    /// # Returns
    ///
    /// `None` when no such asset was embedded.
    pub fn texture(&mut self, ctx: &Context, path: &str) -> Option<&TextureHandle> {
        if !self.textures.contains_key(path) {
            let bytes = asset_bytes(path)?;
            let image = decode(bytes)?;
            let handle = ctx.load_texture(path.to_owned(), image, TextureOptions::LINEAR);
            self.textures.insert(path.to_owned(), handle);
        }
        self.textures.get(path)
    }

    /// Paints an image stretched to fill `rect` exactly.
    ///
    /// Used where the original CSS sets an explicit width and height, so the
    /// aspect ratio is intentionally not preserved.
    pub fn image(&mut self, painter: &egui::Painter, path: &str, rect: Rect) {
        let Some(texture) = self.texture(painter.ctx(), path) else {
            return;
        };
        painter.image(texture.id(), rect, full_texture_uv(), egui::Color32::WHITE);
    }

    /// Paints an image centred in `rect`, preserving its aspect ratio.
    ///
    /// This is what desktop icons and title-bar buttons expect: the bitmap
    /// shrinks or grows to touch the nearest edge without distorting.
    pub fn image_fit(&mut self, painter: &egui::Painter, path: &str, rect: Rect) {
        let Some(texture) = self.texture(painter.ctx(), path) else {
            return;
        };
        let size = texture.size_vec2();
        if size.x <= 0.0 || size.y <= 0.0 {
            return;
        }
        let target = Rect::from_center_size(rect.center(), fit_size(size, rect.size()));
        painter.image(
            texture.id(),
            target,
            full_texture_uv(),
            egui::Color32::WHITE,
        );
    }

    /// Native pixel size of an asset, or `None` when it is not embedded.
    pub fn size(&mut self, ctx: &Context, path: &str) -> Option<egui::Vec2> {
        self.texture(ctx, path).map(|texture| texture.size_vec2())
    }

    /// Paints an image modulated by `tint`.
    ///
    /// The desktop's selected-icon effect is a blue wash rather than a
    /// replacement drawing, so the same bitmap is reused with a tint.
    pub fn image_tinted(
        &mut self,
        painter: &egui::Painter,
        path: &str,
        rect: Rect,
        tint: egui::Color32,
    ) {
        let Some(texture) = self.texture(painter.ctx(), path) else {
            return;
        };
        painter.image(texture.id(), rect, full_texture_uv(), tint);
    }
}

/// The UV rectangle covering a whole texture.
///
/// Every asset in this project is drawn in full, so one helper keeps the
/// repeated `0,0 .. 1,1` literal out of four call sites.
fn full_texture_uv() -> Rect {
    Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0))
}

/// Scales `size` uniformly so it fits inside `bounds`.
fn fit_size(size: egui::Vec2, bounds: egui::Vec2) -> egui::Vec2 {
    let scale = (bounds.x / size.x).min(bounds.y / size.y);
    egui::Vec2::new(size.x * scale, size.y * scale)
}

/// Decodes embedded image bytes into an egui colour image.
///
/// Returns `None` for an unrecognised or corrupt asset: a missing picture must
/// leave the rest of the window painted rather than abort the session.
fn decode(bytes: &[u8]) -> Option<ColorImage> {
    let image = image::load_from_memory(bytes).ok()?;
    let rgba = image.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}
