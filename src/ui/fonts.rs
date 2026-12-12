//! Bundled typefaces and the egui font families the shell requests by name.
//!
//! Nothing is loaded from the host: the same Noto Sans and console faces ship
//! in every build, so text metrics match the XP layout regardless of the
//! system's installed fonts. The `vga8x14` pixel face is the exception that
//! proves the rule — it exists only for the BIOS-style boot screens.

use egui::{Context, FontData, FontDefinitions, FontFamily};

/// Regular UI face; also rasterised into Paint canvases by the text tool.
pub const NOTO_SANS_REGULAR: &[u8] = include_bytes!("../../assets/fonts/NotoSans-Regular.ttf");
/// Bold face, registered under [`BOLD`].
const NOTO_SANS_BOLD: &[u8] = include_bytes!("../../assets/fonts/NotoSans-Bold.ttf");
/// Console face used by the shell, Notepad, and menus with fixed-width text.
const NOTO_SANS_MONO: &[u8] = include_bytes!("../../assets/fonts/NotoSansMono-Regular.ttf");
/// The BIOS/boot-screen pixel face: Web437 `IBM VGA 8x14`, the `vga8x14` face
/// Reborn XP loads from `res/fonts/Web437_IBM_VGA_8x14.woff` (converted to TTF).
const VGA_8X14: &[u8] = include_bytes!("../../assets/fonts/Web437_IBM_VGA_8x14.ttf");

/// Family name for bold text.
pub const BOLD: &str = "noto_sans_bold";
/// The `vga8x14` family, used by the POST/boot-menu/Setup screens.
pub const VGA: &str = "vga8x14";

/// Registers the bundled fonts and the named families that reference them.
///
/// Called once during startup, before the first frame. Re-registering at
/// runtime would discard egui's glyph atlas and visibly reflow every window,
/// so nothing else in the shell calls this.
pub fn install(ctx: &Context) {
    let mut fonts = FontDefinitions::default();

    add_face(&mut fonts, "noto_sans", NOTO_SANS_REGULAR);
    add_face(&mut fonts, "noto_sans_bold", NOTO_SANS_BOLD);
    add_face(&mut fonts, "noto_sans_mono", NOTO_SANS_MONO);
    add_face(&mut fonts, "vga8x14", VGA_8X14);

    prepend_family(&mut fonts, FontFamily::Proportional, "noto_sans");
    prepend_family(&mut fonts, FontFamily::Monospace, "noto_sans_mono");

    // A named family so callers can request bold text explicitly.
    fonts.families.insert(
        FontFamily::Name(BOLD.into()),
        vec!["noto_sans_bold".to_owned(), "noto_sans".to_owned()],
    );

    // The BIOS/boot-screens' pixel face; Noto Mono covers the few glyphs it
    // lacks (e.g. `\u{00AE}` in the POST lines).
    fonts.families.insert(
        FontFamily::Name(VGA.into()),
        vec!["vga8x14".to_owned(), "noto_sans_mono".to_owned()],
    );

    ctx.set_fonts(fonts);
}

/// A `vga8x14` [`FontId`](egui::FontId), the family every BIOS, boot, and
/// Setup screen uses.
pub fn vga(size: f32) -> egui::FontId {
    egui::FontId::new(size, FontFamily::Name(VGA.into()))
}

/// A bold `FontId` at the given pixel size.
pub fn bold(size: f32) -> egui::FontId {
    egui::FontId::new(size, FontFamily::Name(BOLD.into()))
}

/// Adds one embedded font under `name`.
fn add_face(fonts: &mut FontDefinitions, name: &str, bytes: &'static [u8]) {
    fonts
        .font_data
        .insert(name.to_owned(), FontData::from_static(bytes).into());
}

/// Makes `name` the first face tried in `family`.
///
/// Inserting at position zero is what gives the bundled face priority over
/// egui's defaults; appending would leave the host-looking fallbacks visible.
fn prepend_family(fonts: &mut FontDefinitions, family: FontFamily, name: &str) {
    fonts
        .families
        .entry(family)
        .or_default()
        .insert(0, name.to_owned());
}
