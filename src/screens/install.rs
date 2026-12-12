//! XP-styled WineXP Setup, performing a real non-destructive Linux user install.
//!
//! The installer runs on a worker thread because `setup::install` copies files
//! and writes desktop entries; the screen therefore polls a channel each frame
//! and never blocks the UI while the copy is in progress.

use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Ui, Vec2};

use crate::apps::place;
use crate::ui::assets::Assets;
use crate::ui::{fonts, theme};

/// Marker the worker sends after setup's last progress message.
///
/// It is a sentinel rather than a separate channel so progress and completion
/// arrive in order: the screen cannot show "complete" before the copy ends.
const COMPLETE: &str = "__complete__";

/// Progress messages setup emits; the bar fills to this count.
const INSTALL_STEPS: f32 = 6.0;

/// The six steps listed in the left-hand sidebar, in order.
const SIDEBAR_STEPS: [&str; 5] = [
    "Collecting information",
    "Preparing installation",
    "Installing WineXP",
    "Creating shortcuts",
    "Finalizing installation",
];

/// Everything the setup screen needs between frames.
pub struct InstallState {
    /// The user dismissed setup; the caller returns to the previous phase.
    pub cancelled: bool,
    /// The install finished; the caller advances to the desktop.
    pub done: bool,
    /// Which page of the wizard is showing.
    stage: Stage,
    /// The last message from the worker, shown on the installing page.
    message: String,
    /// Number of progress messages received so far.
    steps: usize,
    /// The worker's message stream, present once the install has started.
    events: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
}

/// The four pages of the setup wizard.
#[derive(PartialEq)]
enum Stage {
    /// Explains what setup will and will not do, before anything is written.
    Welcome,
    /// The worker is copying files; the page shows its latest message.
    Installing,
    /// The install succeeded and the shortcut exists.
    Complete,
    /// The install failed; the page shows the error and offers a retry.
    Error,
}

impl Default for InstallState {
    /// Starts at the pre-flight page with nothing cancelled or downloaded.
    fn default() -> Self {
        Self {
            cancelled: false,
            done: false,
            stage: Stage::Welcome,
            message: String::new(),
            steps: 0,
            events: None,
        }
    }
}

impl InstallState {
    /// Starts the installer thread and switches to the installing page.
    ///
    /// The thread owns the sender; dropping it closes the channel, which is how
    /// the screen would notice a panicked worker rather than waiting forever.
    fn start(&mut self) {
        let (sender, receiver) = std::sync::mpsc::channel();
        self.events = Some(receiver);
        self.stage = Stage::Installing;
        self.steps = 0;

        std::thread::spawn(move || {
            let result = crate::platform::setup::install(|message| {
                let _ = sender.send(Ok(message.to_owned()));
            });
            let _ = sender.send(match result {
                Ok(_) => Ok(COMPLETE.to_owned()),
                Err(error) => Err(error.to_string()),
            });
        });
    }
}

/// Draws setup and advances it from the worker's messages.
///
/// `_elapsed` is part of the screen contract; this page animates from channel
/// traffic rather than from a clock.
pub fn render(
    ui: &mut Ui,
    assets: &mut Assets,
    screen: Rect,
    state: &mut InstallState,
    _elapsed: f32,
) {
    poll_events(state);

    draw_background(ui, assets, screen);
    draw_sidebar(ui.painter(), screen, active_step(&state.stage));
    draw_panel(ui, screen, state);
    draw_footer(ui, screen, state);

    if state.stage == Stage::Installing {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100));
    }
}

/// Drains the worker channel, updating the page and progress counter.
///
/// All pending messages are consumed in one frame so a fast install cannot
/// leave the page one message behind the terminal state.
fn poll_events(state: &mut InstallState) {
    let Some(receiver) = &state.events else {
        return;
    };

    while let Ok(event) = receiver.try_recv() {
        match event {
            Ok(message) if message == COMPLETE => state.stage = Stage::Complete,
            Ok(message) => {
                state.message = message;
                state.steps += 1;
            }
            Err(error) => {
                state.message = error;
                state.stage = Stage::Error;
            }
        }
    }
}

/// The wizard's page chrome: gradient backdrop, blue banner, logo, and title.
fn draw_background(ui: &mut Ui, assets: &mut Assets, screen: Rect) {
    let painter = ui.painter().clone();
    theme::vgrad(&painter, screen, theme::rgb(0x003399), theme::rgb(0x507bdc));

    let band = top_band(screen);
    painter.rect_filled(band, 0.0, theme::rgb(0x003399));
    painter.line_segment(
        [band.left_bottom(), band.right_bottom()],
        egui::Stroke::new(2.0, theme::rgb(0x91b5ef)),
    );

    assets.image_fit(
        &painter,
        "login/logo__windows_xp.png",
        Rect::from_min_size(screen.min + Vec2::new(28.0, 12.0), Vec2::new(180.0, 75.0)),
    );
    painter.text(
        Pos2::new(screen.left() + 235.0, screen.top() + 50.0),
        Align2::LEFT_CENTER,
        "WineXP Setup",
        fonts::bold(26.0),
        Color32::WHITE,
    );
}

/// The 100 px header band that carries the title.
fn top_band(screen: Rect) -> Rect {
    Rect::from_min_size(screen.min, Vec2::new(screen.width(), 100.0))
}

/// The left-hand step list, from below the banner to above the footer.
fn sidebar_rect(screen: Rect) -> Rect {
    let band = top_band(screen);
    Rect::from_min_max(
        Pos2::new(screen.left() + 28.0, band.bottom() + 30.0),
        Pos2::new(screen.left() + 230.0, screen.bottom() - 65.0),
    )
}

/// The page panel to the right of the step list.
fn panel_rect(screen: Rect) -> Rect {
    let band = top_band(screen);
    Rect::from_min_max(
        Pos2::new(sidebar_rect(screen).right() + 18.0, band.bottom() + 28.0),
        Pos2::new(screen.right() - 32.0, screen.bottom() - 68.0),
    )
}

/// Maps the wizard page onto the sidebar progress position.
///
/// Error shares the installing position: the copy was interrupted there, and
/// claiming "finalizing" would overstate what happened.
fn active_step(stage: &Stage) -> usize {
    match stage {
        Stage::Welcome => 0,
        Stage::Installing | Stage::Error => 2,
        Stage::Complete => 4,
    }
}

/// Draws the sidebar's bullet and caption for every setup step.
fn draw_sidebar(painter: &Painter, screen: Rect, active: usize) {
    let sidebar = sidebar_rect(screen);

    for (index, title) in SIDEBAR_STEPS.iter().enumerate() {
        let y = sidebar.top() + index as f32 * 52.0;
        painter.circle_filled(
            Pos2::new(sidebar.left() + 7.0, y + 8.0),
            5.0,
            step_colour(index, active),
        );
        painter.text(
            Pos2::new(sidebar.left() + 22.0, y),
            Align2::LEFT_TOP,
            *title,
            FontId::proportional(14.0),
            Color32::WHITE,
        );
    }
}

/// A completed step is green; a pending one is the muted blue of the backdrop.
fn step_colour(index: usize, active: usize) -> Color32 {
    if index <= active {
        theme::rgb(0x9aff4f)
    } else {
        theme::rgb(0x92addb)
    }
}

/// Draws the active page inside the panel.
fn draw_panel(ui: &mut Ui, screen: Rect, state: &mut InstallState) {
    let panel = panel_rect(screen);

    place(ui, panel, |ui| {
        ui.visuals_mut().override_text_color = Some(Color32::WHITE);
        match state.stage {
            Stage::Welcome => welcome_page(ui),
            Stage::Installing => installing_page(ui, state),
            Stage::Complete => complete_page(ui),
            Stage::Error => error_page(ui, state),
        }
    });
}

/// The opening page: what setup installs and what it deliberately leaves alone.
///
/// The capability list comes from the platform layer so this page never claims
/// a feature the host cannot provide.
fn welcome_page(ui: &mut Ui) {
    ui.heading("Welcome to WineXP Setup");
    ui.add_space(16.0);
    ui.label("Setup installs the WineXP desktop for your Linux user account.");
    ui.label("No disks are formatted. No Linux files or Wine programs are removed.");
    ui.add_space(18.0);

    for capability in crate::platform::setup::capabilities() {
        ui.label(capability);
    }

    ui.add_space(18.0);
    ui.label("Wine and WebKit are optional host dependencies. Missing components are reported rather than silently installed with administrator privileges.");
    ui.label("Updates use this project's verified release artifacts, not Windows Update servers.");
}

/// The copy in progress, with the worker's latest message.
fn installing_page(ui: &mut Ui, state: &InstallState) {
    ui.heading("Installing WineXP");
    ui.add_space(20.0);
    ui.label(&state.message);
    ui.add_space(20.0);
    ui.add(egui::ProgressBar::new((state.steps as f32 / INSTALL_STEPS).min(0.95)).animate(true));
    ui.label("Setup is copying application files and registering shortcuts. Please wait.");
}

/// The success page, naming where the application was installed.
fn complete_page(ui: &mut Ui) {
    ui.heading("Completing WineXP Setup");
    ui.add_space(18.0);
    ui.label("WineXP has been installed successfully.");
    ui.label(format!(
        "Application: {}",
        crate::platform::setup::application_path().display()
    ));
    ui.label("The WineXP shortcut is now available in your Linux applications menu.");
    ui.label("Click Finish to continue to the desktop setup. Your Wine prefix and existing settings are preserved.");
}

/// The failure page, with a copyable diagnostic report.
fn error_page(ui: &mut Ui, state: &InstallState) {
    ui.heading("Setup cannot continue");
    ui.add_space(18.0);
    ui.label("WineXP Setup encountered an error while installing the application.");
    ui.group(|ui| {
        ui.label(&state.message);
    });
    ui.label("Check that your home directory is writable and has enough free space. Existing Linux files and Wine programs have not been erased.");

    if ui.button("Copy error details").clicked() {
        ui.ctx().copy_text(format!(
            "WineXP Setup {}\n{}\n{}",
            crate::platform::update::display_version(),
            crate::platform::setup::application_path().display(),
            state.message
        ));
    }
}

/// Draws the blue footer and the buttons appropriate to the current page.
fn draw_footer(ui: &mut Ui, screen: Rect, state: &mut InstallState) {
    let footer = Rect::from_min_max(Pos2::new(screen.left(), screen.bottom() - 50.0), screen.max);
    ui.painter().rect_filled(footer, 0.0, theme::rgb(0x003399));

    place(ui, footer.shrink2(Vec2::new(24.0, 8.0)), |ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            draw_buttons(ui, state);
        });
    });
}

/// Dispatches the footer buttons for the current page.
///
/// Buttons are added right to left, which is why each page states the primary
/// action first: it ends up on the right, as in XP's setup.
fn draw_buttons(ui: &mut Ui, state: &mut InstallState) {
    match state.stage {
        Stage::Welcome => welcome_buttons(ui, state),
        Stage::Installing => installing_buttons(ui),
        Stage::Complete => complete_buttons(ui, state),
        Stage::Error => error_buttons(ui, state),
    }
}

/// Welcome offers Next (or Enter) to begin and Cancel to leave.
fn welcome_buttons(ui: &mut Ui, state: &mut InstallState) {
    if ui.button("Next >").clicked() || enter_pressed(ui) {
        state.start();
    }
    if ui.button("Cancel").clicked() {
        state.cancelled = true;
    }
}

/// While installing, the only control is a disabled Next: cancelling mid-copy
/// would leave a half-written installation behind.
fn installing_buttons(ui: &mut Ui) {
    ui.add_enabled(false, egui::Button::new("Next >"));
}

/// Finish (or Enter) acknowledges the completed install.
fn complete_buttons(ui: &mut Ui, state: &mut InstallState) {
    if ui.button("Finish").clicked() || enter_pressed(ui) {
        state.done = true;
    }
}

/// After a failure the user may retry the same install or leave.
fn error_buttons(ui: &mut Ui, state: &mut InstallState) {
    if ui.button("Retry").clicked() {
        state.start();
    }
    if ui.button("Cancel").clicked() {
        state.cancelled = true;
    }
}

/// Whether the user pressed Enter this frame.
fn enter_pressed(ui: &Ui) -> bool {
    ui.input(|input| input.key_pressed(egui::Key::Enter))
}
