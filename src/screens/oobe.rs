//! The OOBE setup wizard — a port of Reborn XP's `msoobe` app
//! (`js/apps/msoobe.js`, with its styles in `css/applayout.css` and
//! `css/scenes.css`).
//!
//! The source shows, in order:
//!
//! * `#splash` — a full-screen `res/anim/intro.mp4` (muted) with `res/audio/title.mp3`
//!   looping; `#oobecontain` stays hidden until the video ends.
//! * The wizard itself: `#oobeheader` with `res/ui/about-logo.png`, three
//!   `.oobestep`s (`Welcome to Microsoft Windows` → `Who will use this
//!   computer?` → `Thank you!`) and an `#oobefooter` with Back / Next buttons
//!   drawn from the 96×24 `res/ui/oobe/{back,skip,next}.png` four-state sprites.
//! * On the last step the wizard hides itself and drives
//!   `scene_updatescreen_xp` — `Installing system files... N%` then
//!   `Copying additional files... N%` — before creating the accounts, setting
//!   `oobepassed` and revealing the logon screen.
//!
//! Deliberate deviations, each unavoidable here: egui cannot decode MP4, so the
//! intro is the real video's frames (extracted with ffmpeg at 2 fps) played at
//! the same cadence, and `title.mp3` is not played; Verdana/Tahoma are not
//! bundled, so the bundled Noto faces stand in; and the source's "system files"
//! progress comes from writing its IndexedDB drives, whereas this build's `C:`
//! is the real Wine drive — the progress is therefore shown without touching
//! the filesystem.

use egui::{Align2, Color32, FontId, Id, Pos2, Rect, Response, Sense, Ui, Vec2};

use crate::core::accounts::{self, Account, Accounts};
use crate::core::settings::Settings;
use crate::ui::assets::Assets;
use crate::ui::fonts;
use crate::ui::theme;

/// `--contentFontSize: 8.5pt` from `css/colors.css`.
const CONTENT_PX: f32 = 8.5 * 4.0 / 3.0;

/// `#oobecontain { grid-template-rows:56px calc(100% - 114px) 58px }`.
const HEADER_H: f32 = 56.0;

/// Height of the footer row in the same grid template.
const FOOTER_H: f32 = 58.0;

/// `#oobeheader { height:54px }`.
const HEADER_BAND: f32 = 54.0;

/// `#oobefooter { height:55px }`.
const FOOTER_BAND: f32 = 55.0;

/// `#oobecontain { background: … #4a6dd6 }`.
const PAGE_BG: Color32 = theme::rgb(0x4a6dd6);

/// The radial highlight colour from the same gradient, `#84a6ef`.
const GLOW: Color32 = theme::rgb(0x84a6ef);

/// The header and footer band colour `#00309c`.
const BAND_BG: Color32 = theme::rgb(0x00309c);

/// `.oobestep { padding:24px 64px }`.
const STEP_PAD: Vec2 = Vec2::new(64.0, 24.0);

/// `.oobestep h1 { font-size:36px }`.
const H1_PX: f32 = 36.0;

/// `.oobestep h1 { color:#fbffff }`.
const H1_COLOR: Color32 = theme::rgb(0xfbffff);

/// The far text shadow, `#4a71ce`, drawn at +4/+4.
const H1_SHADOW_FAR: Color32 = theme::rgb(0x4a71ce);

/// The near text shadow, `#1845a5`, drawn at +3/+3.
const H1_SHADOW_NEAR: Color32 = theme::rgb(0x1845a5);

/// `.oobestep#users form li { grid-template-columns:80px 100px }`.
const LABEL_W: f32 = 80.0;

/// Width of each of the five name inputs, from the same grid template.
const INPUT_W: f32 = 100.0;

/// `height:24px` for each form row.
const ROW_H: f32 = 24.0;

/// `#oobe-user-error-message { color:#bf0000 }`.
const ERROR_RED: Color32 = theme::rgb(0xbf0000);

/// The 96×24 footer button sprites: 4 states of 24×24.
const BUTTON_PX: f32 = 24.0;

/// The five `#oobe-user-list` rows, in the source's order.
const ROW_LABELS: [&str; 5] = [
    "Your name: ",
    "2nd User: ",
    "3rd User: ",
    "4th User: ",
    "5th User: ",
];

/// Their `placeholder` attributes.
const ROW_HINTS: [&str; 5] = [
    "User 1",
    "User 2 (optional)",
    "User 3 (optional)",
    "User 4 (optional)",
    "User 5 (optional)",
];

/// Their default `value` attributes.
const ROW_VALUES: [&str; 5] = ["Administrator", "Guest", "", "", ""];

/// The extracted frames of `res/anim/intro.mp4` (2 fps over its 4.573 s).
const SPLASH_FRAMES: usize = 9;

/// Playback rate of the extracted intro frames.
const SPLASH_FPS: f32 = 2.0;

/// `#oobecontain { animation: oobefade 1s 5s linear forwards }`.
const FADE_S: f32 = 1.0;

/// Simulated durations of the source's two final progress passes.
const INSTALL_S: f32 = 4.0;

/// Duration of the "copying additional files" pass.
const COPY_S: f32 = 2.0;

/// The wizard's heading and body copy per step, in the source's wording.
const STEP_HEADINGS: [&str; 3] = [
    "Welcome to Microsoft Windows",
    "Who will use this computer?",
    "Thank you!",
];

/// The paragraphs under step 0's heading.
const WELCOME_BODY: &[&str] = &[
    "Thank you for trying out Microsoft Windows XP.",
    "Let's spend a few minutes setting up your computer.",
];

/// The paragraph under step 1's heading, before the name inputs.
const USERS_BODY: &[&str] = &[
    "Type the name of each person who will use this computer. Windows XP will create a \
     separate user account for each person so you can personalize the way you want \
     Windows XP to organize and display information, protect your files and computer \
     settings, and customize the desktop.",
];

/// The closing note under step 1's inputs, explaining the Welcome screen.
const USERS_NOTE: &str =
    "These usernames will appear on the Welcome screen in alphabetical order. When you start \
     Windows XP, simply click your name on the Welcome screen to begin. If you want to customize \
     profiles, or add more user accounts after you finish setting up Windows, just click Control \
     Panel on the Start menu, and then click User Accounts.";

/// The two paragraphs on step 2, confirming the setup is about to finish.
const THANKS_BODY: [&str; 2] = [
    "Congratulations, you're ready to go!",
    "The system will now run the final step and it might take up to 1 minute depending on \
     your connection. Please don't leave this page.",
];

/// The reserved device names the source rejects (`a()` in `msoobe.js`).
const RESERVED: [&str; 23] = [
    "con",
    "prn",
    "aux",
    "nul",
    "com1",
    "com2",
    "com3",
    "com4",
    "com5",
    "com6",
    "com7",
    "com8",
    "com9",
    "lpt1",
    "lpt2",
    "lpt3",
    "lpt4",
    "lpt5",
    "lpt6",
    "lpt7",
    "lpt8",
    "lpt9",
    "Default User",
];

/// Which part of the wizard is on screen.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// The `#splash` intro video.
    Splash,
    /// The three `.oobestep`s.
    Wizard,
    /// `Installing system files... N%`.
    Installing,
    /// `Copying additional files... N%`.
    Copying,
}

/// The wizard's live state.
pub struct OobeState {
    /// The wizard finished; the caller shows the logon screen.
    pub done: bool,
    /// Which part of the wizard is on screen.
    phase: Phase,
    /// Seconds in the current phase.
    t: f32,
    /// The last `elapsed` handed to [`render`], used to derive frame deltas.
    last: f32,
    /// The active step (0..=2).
    step: usize,
    /// The five `#oobe-user-list` inputs.
    names: [String; 5],
    /// The first invalid field, for the red border, and the message shown.
    invalid: Option<usize>,
    /// The validation message shown under the inputs; empty when valid.
    error: String,
    /// Pictures already handed out by `s()`.
    taken: Vec<String>,
}

impl Default for OobeState {
    /// Builds the wizard at the splash screen with the source's default names.
    fn default() -> Self {
        let mut names: [String; 5] = Default::default();
        for (slot, value) in names.iter_mut().zip(ROW_VALUES) {
            *slot = value.to_owned();
        }
        Self {
            done: false,
            phase: Phase::Splash,
            t: 0.0,
            last: 0.0,
            step: 0,
            names,
            invalid: None,
            error: String::new(),
            taken: Vec::new(),
        }
    }
}

/// Everything the wizard mutates: its own progress plus the two stores the
/// last step releases the new accounts into.
///
/// Exists so the step bodies can be handed the wizard state and the finished
/// result separately, instead of the entry point growing a parameter per store.
pub struct OobeWorld<'a> {
    /// The wizard's live progress.
    pub state: &'a mut OobeState,
    /// Where the created accounts are written on the last step.
    pub accounts: &'a mut Accounts,
    /// Where `oobepassed` is persisted on the last step.
    pub settings: &'a mut Settings,
}

/// Draws the wizard and advances it.
///
/// `world` receives the result: on the last step the wizard writes the created
/// accounts and sets `oobepassed`.
pub fn render(ui: &mut Ui, assets: &mut Assets, screen: Rect, world: OobeWorld<'_>, elapsed: f32) {
    let OobeWorld {
        state,
        accounts,
        settings,
    } = world;
    advance_clock(state, elapsed);

    match state.phase {
        Phase::Splash => splash(ui, assets, screen, state),
        Phase::Wizard => wizard_frame(ui, assets, screen, state),
        Phase::Installing => installing_frame(ui, assets, screen, state),
        Phase::Copying => copying_frame(ui, assets, screen, state, accounts, settings),
    }
}

/// Advances the phase clock by the frame delta, clamped to a sane step.
///
/// The clamp keeps a paused or suspended window from skipping the whole intro
/// in one frame when it is resumed.
fn advance_clock(state: &mut OobeState, elapsed: f32) {
    let dt = (elapsed - state.last).clamp(0.0, 0.25);
    state.last = elapsed;
    state.t += dt;
}

/// The `#splash` intro frames, then a switch to the wizard.
fn splash(ui: &Ui, assets: &mut Assets, screen: Rect, state: &mut OobeState) {
    let frame = (state.t * SPLASH_FPS) as usize;
    if frame >= SPLASH_FRAMES {
        state.phase = Phase::Wizard;
        state.t = 0.0;
        return;
    }

    ui.painter().rect_filled(screen, 0.0, Color32::BLACK);
    assets.image_fit(
        ui.painter(),
        &format!("oobe/intro/{:02}.jpg", frame + 1),
        Rect::from_min_size(screen.min, screen.size()),
    );
}

/// The wizard frame: validate the active step, then draw it.
///
/// Validation runs every frame on the user step so the Next button and the red
/// field border always agree with what the inputs currently contain.
fn wizard_frame(ui: &mut Ui, assets: &mut Assets, screen: Rect, state: &mut OobeState) {
    if state.step == 1 {
        validate(state);
    }
    wizard(ui, assets, screen, state);
}

/// The wizard proper: backdrop, header, the active step and the footer.
fn wizard(ui: &mut Ui, assets: &mut Assets, screen: Rect, state: &mut OobeState) {
    let fade = (state.t / FADE_S).clamp(0.0, 1.0);

    draw_backdrop(ui, screen, fade);
    draw_header(ui, assets, screen);

    let body = Rect::from_min_max(
        Pos2::new(screen.left(), screen.top() + HEADER_H),
        Pos2::new(screen.right(), screen.bottom() - FOOTER_H),
    );
    step_body(ui, body, state, fade);
    draw_footer(ui, assets, screen, state);
}

/// Paints the page colour and the fading radial highlight behind the content.
///
/// The gradient is emulated with concentric circles because egui has no radial
/// shader; the fade multiplies their alpha so the wizard fades in over 1 s.
fn draw_backdrop(ui: &Ui, screen: Rect, fade: f32) {
    ui.painter().rect_filled(screen, 0.0, PAGE_BG);

    let origin = Pos2::new(screen.left() + 60.0, screen.top() + 120.0);
    for step in (1..=32).rev() {
        let t = step as f32 / 32.0;
        let alpha = ((1.0 - t) * 150.0 * fade) as u8;
        ui.painter().circle_filled(
            origin,
            160.0 * t,
            Color32::from_rgba_unmultiplied(GLOW.r(), GLOW.g(), GLOW.b(), alpha),
        );
    }
}

/// Draws the blue header band, its rule, and the about logotype.
fn draw_header(ui: &mut Ui, assets: &mut Assets, screen: Rect) {
    let header = Rect::from_min_size(screen.min, Vec2::new(screen.width(), HEADER_H));
    ui.painter().rect_filled(
        Rect::from_min_size(header.min, Vec2::new(header.width(), HEADER_BAND)),
        0.0,
        BAND_BG,
    );
    rule(
        ui,
        Rect::from_min_size(
            Pos2::new(header.left(), header.top() + HEADER_BAND),
            Vec2::new(header.width(), 2.0),
        ),
        &[0x5275d6, 0xc6dbff, 0x8caaef, 0x5271d6],
    );

    assets.image_fit(
        ui.painter(),
        "oobe/about-logo.png",
        Rect::from_min_size(
            Pos2::new(screen.left() + 24.0, screen.top() + 7.0),
            Vec2::new(181.8, 36.0),
        ),
    );
}

/// Draws the footer band, its warm rule, and the Back / Next buttons.
///
/// `#oobefooter` places Back at `margin-left:21px` and Next at
/// `margin-right:21px`; the labels read "Finish" on the last step.
fn draw_footer(ui: &mut Ui, assets: &mut Assets, screen: Rect, state: &mut OobeState) {
    let footer = Rect::from_min_size(
        Pos2::new(screen.left(), screen.bottom() - FOOTER_H),
        Vec2::new(screen.width(), FOOTER_H),
    );
    rule(
        ui,
        Rect::from_min_size(footer.min, Vec2::new(footer.width(), 3.0)),
        &[0x00309c, 0xf79239, 0x7b616b, 0x00309c],
    );
    ui.painter().rect_filled(
        Rect::from_min_size(
            Pos2::new(footer.left(), footer.top() + 3.0),
            Vec2::new(footer.width(), FOOTER_BAND - 3.0),
        ),
        0.0,
        BAND_BG,
    );

    let button_y = footer.top() + 16.0;
    go_back(ui, assets, screen, state, button_y);
    go_next(ui, assets, footer, state, button_y);
}

/// Draws Back and steps the wizard back when it is enabled and clicked.
///
/// Step 0 has nowhere to go, so the sprite is drawn in its disabled state.
fn go_back(ui: &mut Ui, assets: &mut Assets, screen: Rect, state: &mut OobeState, button_y: f32) {
    let disabled = state.step == 0;
    let clicked = footer_button(
        ui,
        assets,
        FooterSpec {
            corner: Pos2::new(screen.left() + 21.0, button_y),
            asset: "oobe/back.png",
            label: "Back",
        },
        disabled,
        true,
    );

    if clicked && !disabled {
        state.step -= 1;
        state.t = 0.0;
    }
}

/// Draws Next (or Finish) and advances the wizard when it is enabled.
///
/// The name step disables Next while validation reports an error, which is how
/// the wizard prevents creating an account the platform would reject.
fn go_next(ui: &mut Ui, assets: &mut Assets, footer: Rect, state: &mut OobeState, button_y: f32) {
    let last = state.step == 2;
    let disabled = state.step == 1 && !state.error.is_empty();
    let label = if last { "Finish" } else { "Next" };
    let clicked = footer_button(
        ui,
        assets,
        FooterSpec {
            corner: Pos2::new(footer.right() - 21.0, button_y),
            asset: "oobe/next.png",
            label,
        },
        disabled,
        false,
    );

    if !clicked || disabled {
        return;
    }

    if last {
        state.phase = Phase::Installing;
        state.t = 0.0;
        return;
    }
    state.step += 1;
    state.t = 0.0;
}

/// The three `.oobestep` bodies, with the source's exact copy.
fn step_body(ui: &mut Ui, body: Rect, state: &mut OobeState, fade: f32) {
    let x = body.left() + STEP_PAD.x;
    let wrap = body.width() - STEP_PAD.x * 2.0;
    let mut y = body.top() + STEP_PAD.y;
    let alpha = (fade * 255.0) as u8;

    let (heading, paragraphs) = step_copy(state.step);
    y += heading_text(ui, Pos2::new(x, y), wrap, heading, alpha) + CONTENT_PX;
    for para in paragraphs {
        y += paragraph(ui, Pos2::new(x, y), wrap, para, alpha) + CONTENT_PX;
    }

    match state.step {
        1 => {
            users_step(ui, state, x, y, wrap, alpha);
        }
        2 => thanks_note(ui, x, y, wrap, alpha),
        _ => {}
    }
}

/// The heading and body copy for one wizard step.
fn step_copy(step: usize) -> (&'static str, &'static [&'static str]) {
    match step {
        0 => (STEP_HEADINGS[0], WELCOME_BODY),
        1 => (STEP_HEADINGS[1], USERS_BODY),
        _ => (STEP_HEADINGS[2], &[]),
    }
}

/// The closing paragraphs on the thank-you step.
///
/// It has no inputs, so it is only text; keeping it separate avoids an empty
/// `users_step`-shaped branch in [`step_body`].
fn thanks_note(ui: &mut Ui, x: f32, top: f32, wrap: f32, alpha: u8) {
    let mut y = top + CONTENT_PX;
    y += paragraph(ui, Pos2::new(x, y), wrap, THANKS_BODY[0], alpha) + CONTENT_PX * 2.0;
    paragraph(ui, Pos2::new(x, y), wrap, THANKS_BODY[1], alpha);
}

/// The `#users` step: the five inputs, the error line and the closing note.
///
/// Returns the y coordinate the note ended at, so a caller that needs to reserve
/// the space can do so without re-measuring the paragraphs.
fn users_step(ui: &mut Ui, state: &mut OobeState, x: f32, y: f32, wrap: f32, alpha: u8) -> f32 {
    let mut row_y = y + CONTENT_PX;

    for index in 0..5 {
        draw_name_row(ui, state, index, x, row_y, alpha);
        row_y += ROW_H;
    }

    draw_error_line(ui, state, x, row_y);

    let note_y = row_y + 10.0 + CONTENT_PX * 2.0 + 10.0;
    note_y + paragraph(ui, Pos2::new(x, note_y), wrap, USERS_NOTE, alpha)
}

/// Draws one labelled name input.
///
/// The field's border turns red for the first invalid row, so the user can see
/// which of the five names the message refers to.
fn draw_name_row(ui: &mut Ui, state: &mut OobeState, index: usize, x: f32, top: f32, alpha: u8) {
    ui.painter().text(
        Pos2::new(x, top + ROW_H / 2.0),
        Align2::LEFT_CENTER,
        ROW_LABELS[index],
        FontId::proportional(CONTENT_PX),
        fade(Color32::WHITE, alpha),
    );

    let field = Rect::from_min_size(
        Pos2::new(x + LABEL_W, top + 1.0),
        Vec2::new(INPUT_W, ROW_H - 2.0),
    );
    let border = if state.invalid == Some(index) {
        ERROR_RED
    } else {
        theme::rgb(0x7f9db9)
    };

    let name = &mut state.names[index];
    ui.scope(|ui| {
        ui.visuals_mut().extreme_bg_color = Color32::WHITE;
        ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::new(1.0, border);
        ui.put(
            field,
            egui::TextEdit::singleline(name)
                .id(Id::new(("oobe-name", index)))
                .desired_width(INPUT_W)
                .font(FontId::proportional(CONTENT_PX))
                .text_color(Color32::BLACK)
                .hint_text(ROW_HINTS[index])
                .margin(Vec2::new(3.0, 1.0)),
        );
    });
}

/// The red validation message under the five inputs.
///
/// `#oobe-user-error-message { color:#bf0000; font-weight:bold; margin-top:10px }`.
fn draw_error_line(ui: &Ui, state: &OobeState, x: f32, top: f32) {
    ui.painter().text(
        Pos2::new(x, top + 10.0),
        Align2::LEFT_TOP,
        &state.error,
        fonts::bold(CONTENT_PX + 1.0),
        ERROR_RED,
    );
}

/// `a()` + the duplicate check from `msoobe.js`, in the same order.
fn validate(state: &mut OobeState) {
    let names = trimmed_names(state);
    state.invalid = None;

    if names.is_empty() {
        state.error = "Please enter a name for at least one user.".to_owned();
        return;
    }

    let mut seen: Vec<String> = Vec::new();
    for (index, name) in names {
        if let Some(message) = invalid_name(&name) {
            state.error = message;
            state.invalid = Some(index);
            return;
        }

        let lower = name.to_lowercase();
        if seen.contains(&lower) {
            state.error = format!("The name \"{name}\" is already in use.");
            state.invalid = Some(index);
            return;
        }
        seen.push(lower);
    }

    state.error.clear();
}

/// The non-empty names with their input indices, trimmed.
///
/// Blank fields are optional accounts, so only the filled ones are validated.
fn trimmed_names(state: &OobeState) -> Vec<(usize, String)> {
    state
        .names
        .iter()
        .enumerate()
        .map(|(index, name)| (index, name.trim().to_owned()))
        .filter(|(_, name)| !name.is_empty())
        .collect()
}

/// The source's per-name validation, message for message.
fn invalid_name(name: &str) -> Option<String> {
    if name.is_empty() || name.chars().count() > 32 {
        return Some("Username must be between 1 and 32 characters.".to_owned());
    }
    if name.chars().any(|c| "\\/:*?\"<>|_".contains(c)) {
        return Some("Username contains invalid characters.".to_owned());
    }
    if name.trim() != name {
        return Some("Username cannot start or end with a space.".to_owned());
    }
    if RESERVED.iter().any(|r| r.eq_ignore_ascii_case(name)) || name == "." || name == ".." {
        return Some(format!("\"{name}\" is a reserved system name."));
    }
    None
}

/// The `Installing system files...` progress pass.
fn installing_frame(ui: &mut Ui, assets: &mut Assets, screen: Rect, state: &mut OobeState) {
    let percent = (state.t / INSTALL_S * 100.0).min(100.0);
    progress_scene(ui, assets, screen, "Installing system files...", percent);

    if percent >= 100.0 {
        state.phase = Phase::Copying;
        state.t = 0.0;
    }
}

/// The `Copying additional files...` pass, which creates the accounts.
fn copying_frame(
    ui: &mut Ui,
    assets: &mut Assets,
    screen: Rect,
    state: &mut OobeState,
    accounts: &mut Accounts,
    settings: &mut Settings,
) {
    let percent = (state.t / COPY_S * 100.0).min(100.0);
    progress_scene(ui, assets, screen, "Copying additional files...", percent);

    if percent >= 100.0 {
        finish(state, accounts, settings);
    }
}

/// Draws the shared update scene with a `label N%` heading.
fn progress_scene(ui: &mut Ui, assets: &mut Assets, screen: Rect, label: &str, percent: f32) {
    crate::screens::updates::render(
        ui,
        assets,
        screen,
        &format!("{} {}%", label, percent.floor() as i32),
    );
}

/// Creates the accounts, passes OOBE and reveals the logon screen.
fn finish(state: &mut OobeState, accounts: &mut Accounts, settings: &mut Settings) {
    let mut users: Vec<Account> = Vec::new();

    for (index, name) in state.names.iter().enumerate() {
        let name = name.trim();
        if name.is_empty() {
            continue;
        }

        let avatar = accounts::oobe_picture(name, &mut state.taken);
        let mut account = Account::new(name);
        account.avatar = avatar;
        account.admin = index == 0;
        users.push(account);
    }

    accounts.users = users;
    settings.oobe_passed = true;
    state.taken.clear();
    state.done = true;
}

/// `.oobestep h1`, with its two text shadows drawn behind the glyphs.
///
/// Returns the laid-out height so the caller can keep stacking paragraphs.
fn heading_text(ui: &Ui, pos: Pos2, wrap: f32, text: &str, alpha: u8) -> f32 {
    let font = fonts::bold(H1_PX);
    let galley = ui
        .painter()
        .layout(text.to_owned(), font, fade(H1_COLOR, alpha), wrap);
    let height = galley.size().y;

    for (offset, color) in [((4.0, 4.0), H1_SHADOW_FAR), ((3.0, 3.0), H1_SHADOW_NEAR)] {
        let shadow = ui.painter().layout(
            text.to_owned(),
            fonts::bold(H1_PX),
            fade(color, alpha),
            wrap,
        );
        ui.painter().galley(
            Pos2::new(pos.x + offset.0, pos.y + offset.1),
            shadow,
            fade(color, alpha),
        );
    }

    ui.painter().galley(pos, galley, fade(H1_COLOR, alpha));
    height
}

/// A body paragraph at the app's `8.5pt` content size.
fn paragraph(ui: &Ui, pos: Pos2, wrap: f32, text: &str, alpha: u8) -> f32 {
    let color = fade(Color32::WHITE, alpha);
    let galley = ui.painter().layout(
        text.to_owned(),
        FontId::proportional(CONTENT_PX),
        color,
        wrap,
    );
    let height = galley.size().y;
    ui.painter().galley(pos, galley, color);
    height
}

/// Applies the wizard's fade to a colour's alpha channel.
fn fade(color: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

/// One `#oobefooter` button: the corner it is placed from, its sprite, and its
/// label.
struct FooterSpec<'a> {
    /// The corner the button is laid out from, before `button_first` decides
    /// which side of it the button grows from.
    corner: Pos2,
    /// The four-state sprite strip for this button.
    asset: &'a str,
    /// The caption drawn beside the sprite.
    label: &'a str,
}

/// An `#oobefooter` button: the 24×24 slice of the 96×24 sprite plus its label.
///
/// `button_first` places the label after the sprite (the source's `Back`),
/// otherwise before it (`Next`). Returns whether it was clicked while enabled.
fn footer_button(
    ui: &mut Ui,
    assets: &mut Assets,
    spec: FooterSpec<'_>,
    disabled: bool,
    button_first: bool,
) -> bool {
    let font = FontId::proportional(CONTENT_PX);
    let width = BUTTON_PX + 8.0 + label_width(ui, spec.label, &font);
    let left = if button_first {
        spec.corner.x
    } else {
        spec.corner.x - width
    };
    let rect = Rect::from_min_size(Pos2::new(left, spec.corner.y), Vec2::new(width, BUTTON_PX));
    let response = ui.interact(rect, Id::new(("oobe-btn", spec.asset)), Sense::click());

    let state = sprite_state(disabled, &response);
    let button_rect = sprite_rect(rect, button_first);
    draw_sprite(ui, assets, spec.asset, button_rect, state);
    draw_button_label(ui, rect, button_first, spec.label, &font, disabled);

    !disabled && response.clicked()
}

/// Measures a footer label without wrapping.
fn label_width(ui: &Ui, label: &str, font: &FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(label.to_owned(), font.clone(), Color32::WHITE)
        .size()
        .x
}

/// Which of the sprite's four states to show: normal, hover, active, disabled.
fn sprite_state(disabled: bool, response: &Response) -> usize {
    if disabled {
        return 3;
    }
    if response.is_pointer_button_down_on() {
        return 2;
    }
    if response.hovered() {
        return 1;
    }
    0
}

/// The 24×24 square occupied by the sprite inside the button.
fn sprite_rect(rect: Rect, button_first: bool) -> Rect {
    if button_first {
        return Rect::from_min_size(rect.min, Vec2::splat(BUTTON_PX));
    }
    Rect::from_min_size(
        Pos2::new(rect.right() - BUTTON_PX, rect.top()),
        Vec2::splat(BUTTON_PX),
    )
}

/// Paints the wanted sprite state by sliding the 96×24 strip under a clip.
///
/// The asset is one strip of four states; clipping to the button square shows
/// exactly one of them, which is how the source's `background-position` works.
fn draw_sprite(ui: &Ui, assets: &mut Assets, asset: &str, button_rect: Rect, state: usize) {
    let sprite = Rect::from_min_size(
        Pos2::new(
            button_rect.left() - state as f32 * BUTTON_PX,
            button_rect.top(),
        ),
        Vec2::new(BUTTON_PX * 4.0, BUTTON_PX),
    );
    let clipped = ui.painter().with_clip_rect(button_rect);
    assets.image(&clipped, asset, sprite);
}

/// Draws the footer button's caption beside or after its sprite.
fn draw_button_label(
    ui: &Ui,
    rect: Rect,
    button_first: bool,
    label: &str,
    font: &FontId,
    disabled: bool,
) {
    let text_x = if button_first {
        rect.left() + BUTTON_PX + 8.0
    } else {
        rect.left()
    };
    let color = if disabled {
        Color32::from_gray(0xb0)
    } else {
        Color32::WHITE
    };

    ui.painter().text(
        Pos2::new(text_x, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font.clone(),
        color,
    );
}

/// `linear-gradient(to right, …)` approximated with evenly spaced stops.
fn rule(ui: &Ui, rect: Rect, colors: &[u32]) {
    let step = rect.width() / colors.len() as f32;

    for (index, hex) in colors.iter().enumerate() {
        ui.painter().rect_filled(
            Rect::from_min_size(
                Pos2::new(rect.left() + index as f32 * step, rect.top()),
                Vec2::new(step, rect.height()),
            ),
            0.0,
            theme::rgb(*hex),
        );
    }
}
