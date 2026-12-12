//! The WineXP shell: session lifecycle, desktop composition, and input routing.
//!
//! [`WinXp`] is the single long-lived object behind the window. It owns the
//! boot sequence, the window stack, the desktop icons, the Start menu, and the
//! power dialogs. Everything that paints lives in `crate::ui` and `crate::apps`;
//! this module decides *what* is drawn and *what a click means*, then keeps the
//! resulting state consistent.
//!
//! The top-level [`eframe::App::ui`] is intentionally a table of contents: it
//! calls one named function per phase so the frame can be read top to bottom.

use std::time::{Duration, Instant};

use egui::{Align2, Color32, Id, Order, Pos2, Rect, Stroke, StrokeKind, Vec2};

use crate::apps::{self, AppKind, LaunchSpec};
use crate::core::wm::{Window, WindowAction};
use crate::screens::login::LoginEvent;
use crate::screens::{self, BootStage};
use crate::ui::assets::Assets;
use crate::ui::balloon::{self, BalloonState};
use crate::ui::fonts;
use crate::ui::icons::{self, DesktopIcon, IconEvent};
use crate::ui::menu::{self, MenuItem, Symbol};
use crate::ui::modal::{self, ModalAction, PowerState};
use crate::ui::startmenu::{self, StartEvent, StartMenuState};
use crate::ui::taskbar::{self, TaskButton, TaskbarEvent};
use crate::ui::theme;

/// Repaint cadence while the boot animation is on screen (~60 fps).
const BOOT_FRAME_INTERVAL: Duration = Duration::from_millis(16);

/// Repaint cadence on the desktop. The shell is idle most of the time, so it
/// only needs to refresh at clock granularity.
const DESKTOP_FRAME_INTERVAL: Duration = Duration::from_millis(200);

/// Width of the icon column. A press further right than this is treated as
/// "clicked empty desktop" rather than "clicked the icon area".
const DESKTOP_ICON_COLUMN_WIDTH: f32 = 130.0;

/// Height of the icon block. Same purpose as [`DESKTOP_ICON_COLUMN_WIDTH`].
const DESKTOP_ICON_ROWS_HEIGHT: f32 = 300.0;

/// Distance a press may travel from a context-menu origin before the menu is
/// considered abandoned.
const CONTEXT_MENU_SLOP: f32 = 180.0;

/// Horizontal pitch of one Alt+Tab slot, in pixels.
const ALT_TAB_SLOT_WIDTH: f32 = 44.0;

/// Horizontal padding inside the Alt+Tab dialog.
const ALT_TAB_PADDING: f32 = 36.0;

/// Height of the Alt+Tab dialog.
const ALT_TAB_HEIGHT: f32 = 100.0;

/// Minimum Alt+Tab dialog width, so a single window still looks like a dialog.
const ALT_TAB_MIN_WIDTH: f32 = 240.0;

/// Which surface currently owns keyboard focus and selection.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Focusing {
    /// A window is active; its input field receives keys.
    Window,
    /// A desktop icon is selected.
    Icon,
    /// The bare desktop is selected.
    Desktop,
}

/// The whole running session.
///
/// One instance is created at startup and lives until the process exits, which
/// is why it is allowed to hold the boot stage, the window stack, and the
/// persisted settings together: they are all "the machine's current state".
pub struct WinXp {
    /// Cached bitmaps and fonts keyed by asset path.
    assets: Assets,
    /// Open windows, in no particular order; `z` decides stacking.
    windows: Vec<Window>,
    /// Next window identifier to hand out.
    next_id: u32,
    /// Next stacking order value to hand out.
    next_z: u32,
    /// Which surface owns focus.
    focusing: Focusing,
    /// Desktop shortcuts, in their fixed grid order.
    icons: Vec<DesktopIcon>,
    /// Anchor of the in-progress marquee selection, if any.
    selecting: Option<Pos2>,
    /// Whether the Start menu is open.
    start_open: bool,
    /// Scroll position and hover state of the Start menu.
    start_menu: StartMenuState,
    /// Which power dialog (if any) is shown over the desktop.
    power: PowerState,
    /// When the power dialog opened, used to animate its progress.
    power_started: Option<Instant>,
    /// The tray balloon tip and its countdown.
    balloon: BalloonState,
    /// Session start, used for balloon timing.
    started: Instant,
    /// Set until the first desktop frame has run its start-up work.
    pending_boot: bool,
    /// Current phase of the boot/logon sequence.
    boot_stage: BootStage,
    /// When the current boot phase began, used for its animation clock.
    boot_since: Instant,
    /// Highlighted entry in the boot menu.
    boot_menu_index: usize,
    /// Progress state of the install screen.
    install: screens::install::InstallState,
    /// The OOBE setup wizard (`msoobe`), shown until `oobepassed` is set.
    oobe: screens::oobe::OobeState,
    /// Whether the boot menu's 10→0 countdown is still running.
    boot_countdown_active: bool,
    /// Persisted user preferences.
    settings: crate::core::settings::Settings,
    /// Persisted local accounts.
    accounts: crate::core::accounts::Accounts,
    /// Account highlighted on the Welcome screen.
    logon_selected: Option<usize>,
    /// Password typed on the Welcome screen; cleared on failure.
    logon_password: String,
    /// Whether to show the "wrong password" hint.
    logon_error: bool,
    /// Display name of the account that is logged on.
    user_name: String,
    /// The Wine `C:\` bridge handed to every app.
    vfs: crate::platform::vfs::Vfs,
    /// `--open <app>`: launch this app once the desktop is reached (dev aid).
    pending_open: Option<String>,
    /// Whether the Alt+Tab switcher is held open.
    alt_tab_active: bool,
    /// Highlighted slot in the Alt+Tab switcher.
    alt_tab_selected: usize,
    /// Screen position where the desktop context menu was opened.
    desktop_context_menu: Option<Pos2>,
    /// Hovered row in the desktop context menu.
    desktop_context_hover: Option<usize>,
}

/// Events produced by drawing the desktop layer, applied once the painter has
/// released its borrow of the icon and window collections.
#[derive(Default)]
struct DesktopFrame {
    /// Taskbar interaction for this frame, if any.
    taskbar: Option<TaskbarEvent>,
    /// Desktop-icon interaction for this frame, if any.
    icon: Option<IconEvent>,
    /// Screen rectangles of the icons, for marquee hit-testing.
    icon_rects: Vec<Rect>,
}

/// Keys read from the boot menu during one frame.
#[derive(Default)]
struct BootMenuInput {
    /// Relative movement requested by the arrow keys.
    navigation: i32,
    /// Whether Enter was pressed.
    enter: bool,
    /// Whether Escape was pressed.
    escape: bool,
    /// Whether any key was pressed, which stops the countdown.
    any_key: bool,
}

impl WinXp {
    /// Builds the session state and installs fonts.
    ///
    /// Reads persisted settings and accounts, chooses the first boot phase, and
    /// honours `--open`/`--skip-boot`. Side effects: touches the settings and
    /// accounts stores (an account file is written on first run) and configures
    /// system-sound muting before any sound can play.
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.set_pixels_per_point(1.0);
        fonts::install(&cc.egui_ctx);

        let accounts = crate::core::accounts::Accounts::load();
        // Materialise the store so it can be edited (e.g. to set a password).
        accounts.save();
        let settings = crate::core::settings::Settings::load();
        // Honour the mute switch before the first sound can fire.
        crate::platform::sound::set_enabled(settings.sound);

        let user_name = first_account_name(&accounts);

        Self {
            assets: Assets::new(),
            windows: Vec::new(),
            next_id: 0,
            next_z: 0,
            focusing: Focusing::Window,
            icons: desktop_icons(),
            selecting: None,
            start_open: false,
            start_menu: StartMenuState::default(),
            power: PowerState::Start,
            power_started: None,
            balloon: BalloonState::default(),
            started: Instant::now(),
            pending_boot: true,
            boot_stage: initial_boot_stage(),
            boot_since: Instant::now(),
            boot_menu_index: 0,
            install: screens::install::InstallState::default(),
            oobe: screens::oobe::OobeState::default(),
            boot_countdown_active: true,
            settings,
            accounts,
            logon_selected: None,
            logon_password: String::new(),
            logon_error: false,
            user_name,
            vfs: crate::platform::vfs::Vfs::new(),
            pending_open: pending_open_argument(),
            alt_tab_active: false,
            alt_tab_selected: 0,
            desktop_context_menu: None,
            desktop_context_hover: None,
        }
    }

    /// The maximized window rectangle for a screen.
    ///
    /// XP maximized windows overlap the screen edge by 3px and sit above the
    /// taskbar; the negative origin reproduces that overhang.
    fn maximized_rect(screen: Rect) -> Rect {
        Rect::from_min_size(
            Pos2::new(-3.0, -3.0),
            Vec2::new(screen.width() + 6.0, screen.height() - 24.0),
        )
    }

    /// Creates a window for `spec` and gives it focus.
    ///
    /// `force_max` maximizes it when the app allows resizing. Returns the new
    /// window id so the caller can refer to it without searching the stack.
    fn push_window(&mut self, spec: LaunchSpec, screen: Rect, force_max: bool) -> u32 {
        let app = apps::create(&spec);
        let natural = app.natural_size().unwrap_or(Vec2::new(200.0, 120.0));
        let size = resolved_window_size(&spec, natural);
        let pos = Pos2::new(spec.offset.x, spec.offset.y);
        let maximized = force_max && spec.resizable;
        let rect = if maximized {
            Self::maximized_rect(screen)
        } else {
            Rect::from_min_size(pos, size)
        };

        let id = self.allocate_window_id();
        let z = self.next_z;
        self.next_z += 1;
        self.windows.push(Window {
            id,
            spec,
            app,
            rect,
            minimized: false,
            maximized,
            restore: Rect::from_min_size(pos, size),
            z,
            focused: false,
            pending_launch: Vec::new(),
        });
        self.focusing = Focusing::Window;
        id
    }

    /// Hands out the next window identifier.
    fn allocate_window_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Opens `spec`, or focuses the existing instance when the app is single.
    ///
    /// Single-instance apps are the XP default: clicking Notepad twice reuses
    /// the window instead of stacking a second one.
    fn launch(&mut self, spec: LaunchSpec, screen: Rect) -> u32 {
        if !spec.multi_instance {
            let existing = self.windows.iter().position(|w| w.spec.kind == spec.kind);
            if let Some(index) = existing {
                let id = self.windows[index].id;
                self.bring_to_front(index);
                return id;
            }
        }
        self.push_window(spec, screen, false)
    }

    /// Raises the window at `index` and clears its minimized flag.
    fn bring_to_front(&mut self, index: usize) {
        self.windows[index].z = self.next_z;
        self.next_z += 1;
        self.windows[index].minimized = false;
        self.focusing = Focusing::Window;
    }

    /// Raises the window with `id`, if it still exists.
    fn focus_window_id(&mut self, id: u32) {
        let index = self.windows.iter().position(|w| w.id == id);
        if let Some(index) = index {
            self.bring_to_front(index);
        }
    }

    /// The id of the window that should be drawn focused.
    fn focused_app_id(&self) -> Option<u32> {
        if self.focusing != Focusing::Window {
            return None;
        }
        let top = self
            .windows
            .iter()
            .filter(|w| !w.minimized)
            .max_by_key(|w| w.z);
        top.map(|w| w.id)
    }

    /// The topmost visible window under `pos`, used for click-to-focus.
    fn top_window_at(&self, pos: Pos2) -> Option<u32> {
        let hit = self
            .windows
            .iter()
            .filter(|w| !w.minimized && w.rect.contains(pos))
            .max_by_key(|w| w.z);
        hit.map(|w| w.id)
    }

    /// Applies a window-manager action requested by a title bar or the taskbar.
    fn apply_window_action(&mut self, action: WindowAction, screen: Rect) {
        match action {
            WindowAction::Minimize(id) => self.minimize_window(id),
            WindowAction::Maximize(id) => self.toggle_maximize(id, screen),
            WindowAction::Close(id) => self.close_window(id),
        }
    }

    /// Hides a window without destroying it.
    fn minimize_window(&mut self, id: u32) {
        let index = self.windows.iter().position(|w| w.id == id);
        if let Some(index) = index {
            self.windows[index].minimized = true;
            self.focusing = Focusing::Window;
        }
    }

    /// Maximizes a resizable window, or restores it if already maximized.
    ///
    /// Non-resizable windows ignore the request, matching XP's fixed dialogs.
    fn toggle_maximize(&mut self, id: u32, screen: Rect) {
        let index = self.windows.iter().position(|w| w.id == id);
        let Some(index) = index else {
            return;
        };
        if !self.windows[index].spec.resizable {
            return;
        }
        let maximize = !self.windows[index].maximized;
        if maximize {
            self.windows[index].restore = self.windows[index].rect;
            self.windows[index].rect = Self::maximized_rect(screen);
        } else {
            self.windows[index].rect = self.windows[index].restore;
        }
        self.windows[index].maximized = maximize;
    }

    /// Destroys a window and recomputes focus.
    fn close_window(&mut self, id: u32) {
        self.windows.retain(|w| w.id != id);
        if !self.windows.is_empty() {
            return;
        }
        self.focusing = if self.icons.iter().any(|icon| icon.focused) {
            Focusing::Icon
        } else {
            Focusing::Desktop
        };
    }

    /// Handles one taskbar interaction.
    fn handle_taskbar(&mut self, event: TaskbarEvent, screen: Rect) {
        match event {
            TaskbarEvent::ToggleStart => {
                self.start_open = !self.start_open;
                self.start_menu.close();
            }
            TaskbarEvent::WindowButton(id) => self.click_task_button(id),
            TaskbarEvent::Background => self.select_desktop(),
            TaskbarEvent::ShowDesktop => self.toggle_show_desktop(),
            TaskbarEvent::Launch(name) => self.launch_named(name, screen),
        }
    }

    /// Minimizes the focused window, or focuses the one that was clicked.
    fn click_task_button(&mut self, id: u32) {
        if self.focused_app_id() != Some(id) {
            self.focus_window_id(id);
            return;
        }
        let index = self.windows.iter().position(|w| w.id == id);
        if let Some(index) = index {
            self.windows[index].minimized = true;
        }
    }

    /// Clears all selection and puts focus on the desktop.
    fn select_desktop(&mut self) {
        self.start_open = false;
        self.focusing = Focusing::Desktop;
        self.clear_icon_selection();
    }

    /// Toggles between "all windows minimized" and "all windows restored".
    fn toggle_show_desktop(&mut self) {
        let all_minimized = !self.windows.is_empty() && self.windows.iter().all(|w| w.minimized);
        for window in &mut self.windows {
            window.minimized = !all_minimized;
        }
        self.start_open = false;

        if !all_minimized {
            self.focusing = Focusing::Desktop;
            self.clear_icon_selection();
            return;
        }
        let topmost = self.windows.last().map(|w| w.id);
        if let Some(id) = topmost {
            self.focus_window_id(id);
        }
    }

    /// Clears the desktop-icon selection.
    fn clear_icon_selection(&mut self) {
        for icon in &mut self.icons {
            icon.focused = false;
        }
    }

    /// Launches the app with the given XP display name, if it is registered.
    fn launch_named(&mut self, name: &str, screen: Rect) {
        let spec = apps::from_name(name, screen.size());
        if let Some(spec) = spec {
            self.launch(spec, screen);
        }
    }

    /// Handles one Start-menu interaction and closes the menu.
    fn handle_start(&mut self, event: StartEvent, screen: Rect) {
        self.start_open = false;
        match event {
            StartEvent::Launch(name) => self.launch_named(&name, screen),
            StartEvent::LogOff => self.begin_log_off(),
            StartEvent::TurnOff => self.begin_shutdown(),
        }
    }

    /// Starts the log-off animation and plays the logoff sound.
    fn begin_log_off(&mut self) {
        self.power = PowerState::LogOff;
        self.power_started = Some(Instant::now());
        crate::platform::sound::play(crate::platform::sound::Sound::Logoff);
    }

    /// Starts the shutdown animation and plays the shutdown sound.
    fn begin_shutdown(&mut self) {
        self.power = PowerState::TurnOff;
        self.power_started = Some(Instant::now());
        crate::platform::sound::play(crate::platform::sound::Sound::Shutdown);
    }

    /// Opens the app behind a desktop icon.
    ///
    /// The icon carries a [`AppKind`], while `apps::from_name` resolves display
    /// names; [`app_kind_title`] is the bridge between the two.
    fn launch_icon(&mut self, index: usize, screen: Rect) {
        let Some(icon) = self.icons.get(index) else {
            return;
        };
        let name = app_kind_title(icon.kind);
        self.launch_named(name, screen);
    }

    /// The tray clock, formatted the way XP does: `9:41 PM`.
    fn clock() -> String {
        let now = chrono::Local::now();
        let hour24: u32 = now.format("%H").to_string().parse().unwrap_or(0);
        let minute = now.format("%M").to_string();
        format!("{}:{minute} {}", hour_label(hour24), meridiem(hour24))
    }

    /// Switches boot phase and restarts its animation clock.
    ///
    /// Plays the startup jingle on arrival at the desktop only, so the sound
    /// belongs to the transition rather than to every desktop frame.
    fn set_stage(&mut self, stage: BootStage) {
        let was_desktop = self.boot_stage == BootStage::Desktop;
        self.boot_stage = stage;
        self.boot_since = Instant::now();
        if !was_desktop && stage == BootStage::Desktop {
            crate::platform::sound::play(crate::platform::sound::Sound::Startup);
        }
    }

    /// Records the logged-in user and shows the "loading settings" screen.
    fn log_in(&mut self, index: usize) {
        if let Some(account) = self.accounts.users.get(index) {
            self.user_name = account.name.clone();
        }
        self.logon_selected = Some(index);
        crate::platform::sound::play(crate::platform::sound::Sound::Logon);
        self.logon_error = false;
        self.set_stage(BootStage::LoggingIn);
    }

    /// Draws the current pre-desktop screen and advances the sequence.
    fn render_boot(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, screen: Rect) {
        let dt = self.boot_since.elapsed().as_secs_f32();
        match self.boot_stage {
            BootStage::Post => self.boot_post(ui, screen, dt),
            BootStage::BootMenu => self.boot_menu(ctx, ui, screen, dt),
            BootStage::Starting => self.boot_starting(ui, screen, dt),
            BootStage::Oobe => self.boot_oobe(ui, screen, dt),
            BootStage::Welcome => self.boot_welcome(ui, screen, dt),
            BootStage::Logon => self.boot_logon(ctx, ui, screen),
            BootStage::LoggingIn => self.boot_logging_in(ui, screen, dt),
            BootStage::Installing => self.boot_installing(ctx, ui, screen, dt),
            BootStage::Desktop => {}
        }
    }

    /// Draws the POST screen, then moves on to the boot menu.
    fn boot_post(&mut self, ui: &mut egui::Ui, screen: Rect, dt: f32) {
        screens::post::render(ui, &mut self.assets, screen, dt);
        if dt <= screens::post::duration() {
            return;
        }
        self.reset_boot_menu();
        self.set_stage(BootStage::BootMenu);
    }

    /// Draws the boot menu and acts on the key the user pressed.
    fn boot_menu(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, screen: Rect, dt: f32) {
        let input = read_boot_menu_input(ctx);

        // Any keypress stops and hides the countdown (Reborn XP).
        if input.any_key {
            self.boot_countdown_active = false;
        }
        self.move_boot_selection(input.navigation);

        let seconds_left = (10.0 - dt).ceil().max(0.0) as u32;
        let countdown = self.boot_countdown_active.then_some(seconds_left);
        screens::bootmenu::render(ui, screen, self.boot_menu_index, countdown);

        let timed_out = self.boot_countdown_active && seconds_left == 0;
        if input.escape {
            self.reset_boot_menu();
            self.set_stage(BootStage::Post);
            return;
        }
        if input.enter || timed_out {
            self.activate_boot_menu_entry();
        }
    }

    /// Wraps the boot-menu highlight by `delta` entries.
    fn move_boot_selection(&mut self, delta: i32) {
        if delta == 0 {
            return;
        }
        let count = screens::bootmenu::OPTIONS.len() as i32;
        self.boot_menu_index = (self.boot_menu_index as i32 + delta).rem_euclid(count) as usize;
    }

    /// Runs the highlighted boot-menu entry.
    fn activate_boot_menu_entry(&mut self) {
        match self.boot_menu_index {
            0 => self.set_stage(BootStage::Starting),
            1 => {
                self.install = screens::install::InstallState::default();
                self.set_stage(BootStage::Installing);
            }
            _ => {}
        }
    }

    /// Clears the boot-menu highlight and re-arms the countdown.
    fn reset_boot_menu(&mut self) {
        self.boot_countdown_active = true;
        self.boot_menu_index = 0;
    }

    /// Draws the animated boot logo, then chooses OOBE or the Welcome screen.
    fn boot_starting(&mut self, ui: &mut egui::Ui, screen: Rect, dt: f32) {
        screens::starting::render(ui, &mut self.assets, screen, dt);
        if dt <= 4.5 {
            return;
        }
        // Reborn XP: `runOobe()` runs the `msoobe` wizard until `oobepassed`
        // is set, and the Welcome splash after that.
        if self.settings.oobe_passed {
            self.set_stage(BootStage::Welcome);
            return;
        }
        self.oobe = screens::oobe::OobeState::default();
        self.set_stage(BootStage::Oobe);
    }

    /// Draws the OOBE wizard and finishes setup when it completes.
    fn boot_oobe(&mut self, ui: &mut egui::Ui, screen: Rect, dt: f32) {
        screens::oobe::render(
            ui,
            &mut self.assets,
            screen,
            screens::oobe::OobeWorld {
                state: &mut self.oobe,
                accounts: &mut self.accounts,
                settings: &mut self.settings,
            },
            dt,
        );
        if !self.oobe.done {
            return;
        }
        self.finish_oobe();
    }

    /// Persists the OOBE result and moves to the Welcome screen.
    fn finish_oobe(&mut self) {
        self.accounts.save();
        self.settings.save();
        self.user_name = first_account_name(&self.accounts);
        self.logon_selected = None;
        self.logon_password.clear();
        self.logon_error = false;
        self.set_stage(BootStage::Logon);
    }

    /// Draws the "Welcome" splash, which lasts three seconds.
    fn boot_welcome(&mut self, ui: &mut egui::Ui, screen: Rect, dt: f32) {
        screens::login::render(
            ui,
            &mut self.assets,
            screen,
            screens::login::LoginSubject {
                stage: screens::login::LoginStage::Welcome,
                accounts: &self.accounts.users,
                selected: None,
                password: &mut self.logon_password,
                error: false,
            },
        );
        if dt > 3.0 {
            self.set_stage(BootStage::Logon);
        }
    }

    /// Draws the Welcome/logon screen and applies the chosen account action.
    fn boot_logon(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, screen: Rect) {
        let action = screens::login::render(
            ui,
            &mut self.assets,
            screen,
            screens::login::LoginSubject {
                stage: screens::login::LoginStage::Logon,
                accounts: &self.accounts.users,
                selected: self.logon_selected,
                password: &mut self.logon_password,
                error: self.logon_error,
            },
        );
        // Enter submits once a password is being typed.
        let enter = ctx.input(|i| i.key_pressed(egui::Key::Enter));
        let submitted = enter && self.logon_selected.is_some();
        let action = action.or_else(|| submitted.then_some(LoginEvent::Submit));
        if let Some(action) = action {
            self.apply_login_event(action);
        }
    }

    /// Applies one interaction with the logon screen.
    fn apply_login_event(&mut self, action: LoginEvent) {
        match action {
            LoginEvent::Select(index) => self.select_logon_account(index),
            LoginEvent::Submit => self.submit_logon_password(),
            LoginEvent::TurnOff => {
                self.power = PowerState::TurnOff;
                self.power_started = Some(Instant::now());
                self.set_stage(BootStage::Desktop);
            }
        }
    }

    /// Highlights an account, or logs straight in when it has no password.
    fn select_logon_account(&mut self, index: usize) {
        if !self.accounts.users[index].has_password() {
            self.log_in(index);
            return;
        }
        self.logon_selected = Some(index);
        self.logon_password.clear();
        self.logon_error = false;
    }

    /// Checks the typed password and either logs in or flags the failure.
    fn submit_logon_password(&mut self) {
        let Some(index) = self.logon_selected else {
            return;
        };
        if self.accounts.users[index].check(&self.logon_password) {
            self.log_in(index);
            return;
        }
        self.logon_error = true;
        self.logon_password.clear();
    }

    /// Draws the "loading your personal settings" screen for two seconds.
    fn boot_logging_in(&mut self, ui: &mut egui::Ui, screen: Rect, dt: f32) {
        screens::login::render(
            ui,
            &mut self.assets,
            screen,
            screens::login::LoginSubject {
                stage: screens::login::LoginStage::LoggingIn,
                accounts: &self.accounts.users,
                selected: self.logon_selected,
                password: &mut self.logon_password,
                error: false,
            },
        );
        if dt > 2.0 {
            self.set_stage(BootStage::Desktop);
        }
    }

    /// Draws the installation screen and reacts to its result.
    fn boot_installing(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, screen: Rect, dt: f32) {
        screens::install::render(ui, &mut self.assets, screen, &mut self.install, dt);
        if self.install.cancelled {
            self.cancel_install(ctx);
            return;
        }
        if self.install.done {
            self.finish_install();
        }
    }

    /// Abandons the install: close when this was the only way in, else restart.
    fn cancel_install(&mut self, ctx: &egui::Context) {
        let launched_from_appimage =
            !crate::platform::setup::installed() && std::env::var_os("APPIMAGE").is_some();
        if launched_from_appimage {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        self.reset_boot_menu();
        self.set_stage(BootStage::BootMenu);
    }

    /// Reloads settings after a successful install and returns to POST.
    ///
    /// Installation preserves accounts, settings and Wine files, so the shell
    /// re-reads them instead of assuming defaults.
    fn finish_install(&mut self) {
        self.settings = crate::core::settings::Settings::load();
        self.reset_boot_menu();
        self.set_stage(BootStage::Post);
    }

    /// Runs the once-per-session desktop start-up work and `--open`.
    fn finish_startup(&mut self, screen: Rect) {
        // No auto-start: the desktop boots empty; apps open on user action.
        self.pending_boot = false;
        let Some(name) = self.pending_open.take() else {
            return;
        };
        self.launch_named(&name, screen);
    }

    /// Advances the Alt+Tab switcher from keyboard state.
    fn update_alt_tab(&mut self, ctx: &egui::Context) {
        let windows = self.switcher_windows();
        if windows.is_empty() {
            self.alt_tab_active = false;
            return;
        }
        let alt = ctx.input(|i| i.modifiers.alt);
        let tab = ctx.input(|i| i.key_pressed(egui::Key::Tab));

        if alt && tab {
            self.step_alt_tab(&windows, ctx.input(|i| i.modifiers.shift));
            return;
        }
        if alt || !self.alt_tab_active {
            return;
        }
        self.alt_tab_active = false;
        if let Some(&target) = windows.get(self.alt_tab_selected) {
            self.bring_to_front(target);
        }
    }

    /// Moves the Alt+Tab highlight, opening the switcher on first press.
    fn step_alt_tab(&mut self, windows: &[usize], shift: bool) {
        if !self.alt_tab_active {
            self.alt_tab_active = true;
            self.alt_tab_selected = if windows.len() > 1 { 1 } else { 0 };
            return;
        }
        let count = windows.len();
        self.alt_tab_selected = if shift {
            (self.alt_tab_selected + count - 1) % count
        } else {
            (self.alt_tab_selected + 1) % count
        };
    }

    /// Window indices eligible for Alt+Tab: visible apps that are not errors.
    fn switcher_windows(&self) -> Vec<usize> {
        self.windows
            .iter()
            .enumerate()
            .filter(|(_, w)| w.spec.kind != AppKind::Error)
            .map(|(index, _)| index)
            .collect()
    }

    /// Opens the desktop context menu on a secondary click over empty desktop.
    fn open_desktop_context_menu(&mut self, ctx: &egui::Context, taskbar_top: f32) {
        let secondary = ctx.input(|i| i.pointer.button_clicked(egui::PointerButton::Secondary));
        if !secondary {
            return;
        }
        let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) else {
            return;
        };
        if pos.y >= taskbar_top || self.top_window_at(pos).is_some() {
            return;
        }
        self.desktop_context_menu = Some(pos);
        self.desktop_context_hover = None;
    }

    /// Routes a primary press: dismisses menus, then selects what was hit.
    fn handle_pointer_press(&mut self, ctx: &egui::Context, screen: Rect, taskbar_top: f32) {
        let press = ctx.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos()));
        let Some(pos) = press.flatten() else {
            return;
        };
        self.dismiss_context_menu_past_slop(pos);

        let start_rect = start_button_rect(screen, taskbar_top);
        let menu_rect = start_menu_rect(screen);
        if self.start_open && !menu_rect.contains(pos) && !start_rect.contains(pos) {
            self.start_open = false;
            self.start_menu.close();
        }

        if let Some(id) = self.top_window_at(pos) {
            self.focus_window_id(id);
            return;
        }
        if pos.y >= taskbar_top {
            return;
        }
        self.selecting = Some(pos);
        if pos.x > DESKTOP_ICON_COLUMN_WIDTH || pos.y > DESKTOP_ICON_ROWS_HEIGHT {
            self.focusing = Focusing::Desktop;
            self.clear_icon_selection();
        }
    }

    /// Drops the desktop context menu once the pointer wanders far from it.
    fn dismiss_context_menu_past_slop(&mut self, pos: Pos2) {
        let Some(origin) = self.desktop_context_menu else {
            return;
        };
        if (pos - origin).length() > CONTEXT_MENU_SLOP {
            self.desktop_context_menu = None;
        }
    }

    /// The taskbar entries for every visible app window.
    fn task_buttons(&self) -> Vec<TaskButton> {
        let focused = self.focused_app_id();
        self.windows
            .iter()
            .filter(|w| w.spec.kind != AppKind::Error)
            .map(|w| TaskButton {
                id: w.id,
                icon: w.spec.icon,
                title: w.spec.title.clone(),
                focused: focused == Some(w.id),
            })
            .collect()
    }

    /// Paints wallpaper, icons, marquee and taskbar; collects their events.
    fn draw_desktop_layer(
        &mut self,
        ctx: &egui::Context,
        screen: Rect,
        pointer: Option<Pos2>,
    ) -> DesktopFrame {
        let buttons = self.task_buttons();
        let clock = Self::clock();
        let selecting = self.selecting;
        let display_focus = self.focusing == Focusing::Icon;
        let icons = &self.icons;
        let assets = &mut self.assets;
        let mut frame = DesktopFrame::default();

        egui::Area::new(Id::new("desktop"))
            .order(Order::Background)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                ui.set_min_size(screen.size());
                ui.set_clip_rect(screen);
                assets.image(ui.painter(), "bliss.jpg", screen);

                let (rects, event) = icons::render(ui, assets, icons, display_focus);
                frame.icon_rects = rects;
                frame.icon = event;

                if let (Some(start), Some(current)) = (selecting, pointer) {
                    icons::dashed_box(ui, start, current);
                }
                frame.taskbar = taskbar::render(ui, assets, screen, &buttons, &clock);
            });
        frame
    }

    /// Selects every icon touched by the marquee while the button is held.
    fn update_marquee_selection(
        &mut self,
        ctx: &egui::Context,
        icon_rects: &[Rect],
        pointer: Option<Pos2>,
    ) {
        let Some(start) = self.selecting else {
            return;
        };
        if let Some(current) = pointer {
            let selection = Rect::from_two_pos(start, current);
            let hit = self.select_icons_in(selection, icon_rects);
            if hit {
                self.focusing = Focusing::Icon;
            }
        }
        if !ctx.input(|i| i.pointer.primary_down()) {
            self.selecting = None;
        }
    }

    /// Marks icons intersecting `selection`; returns whether any matched.
    fn select_icons_in(&mut self, selection: Rect, icon_rects: &[Rect]) -> bool {
        let mut any = false;
        for (index, rect) in icon_rects.iter().enumerate() {
            let hit = rect.intersects(selection);
            if index < self.icons.len() {
                self.icons[index].focused = hit;
            }
            any |= hit;
        }
        any
    }

    /// Applies the taskbar and icon events produced by the desktop frame.
    fn dispatch_desktop_events(
        &mut self,
        taskbar_event: Option<TaskbarEvent>,
        icon_event: Option<IconEvent>,
        screen: Rect,
    ) {
        if let Some(event) = taskbar_event {
            self.handle_taskbar(event, screen);
        }
        match icon_event {
            Some(IconEvent::Down(index)) => self.select_icon(index),
            Some(IconEvent::DoubleClick(index)) => self.launch_icon(index, screen),
            None => {}
        }
    }

    /// Makes `index` the only selected icon.
    fn select_icon(&mut self, index: usize) {
        self.focusing = Focusing::Icon;
        for (i, icon) in self.icons.iter_mut().enumerate() {
            icon.focused = i == index;
        }
    }

    /// Paints every visible window back to front and applies their actions.
    fn draw_window_stack(
        &mut self,
        ctx: &egui::Context,
        screen: Rect,
        now: chrono::DateTime<chrono::Local>,
        focused_id: Option<u32>,
    ) {
        let mut order: Vec<usize> = (0..self.windows.len()).collect();
        order.sort_by_key(|&i| self.windows[i].z);

        let mut actions: Vec<WindowAction> = Vec::new();
        for index in order {
            if self.windows[index].minimized {
                continue;
            }
            let focused = focused_id == Some(self.windows[index].id);
            self.windows[index].focused = focused;
            let action = self.windows[index].render(
                ctx,
                &mut self.assets,
                &mut self.accounts,
                &self.user_name,
                &self.vfs,
                screen,
                now,
            );
            if let Some(action) = action {
                actions.push(action);
            }
        }
        for action in actions {
            self.apply_window_action(action, screen);
        }

        // Raise the focused window so stacking follows the focus order. Calling
        // `move_to_top` for every window would make them all "want to be on top",
        // which egui resolves by leaving their relative order unchanged.
        if let Some(id) = self.focused_app_id() {
            ctx.move_to_top(crate::core::wm::layer_id(id));
        }
    }

    /// Launches apps that other apps requested while drawing.
    fn launch_pending_apps(&mut self, screen: Rect) {
        let mut to_launch: Vec<String> = Vec::new();
        for window in &mut self.windows {
            to_launch.extend(std::mem::take(&mut window.pending_launch));
        }
        for name in to_launch {
            self.launch_named(&name, screen);
        }
    }

    /// Paints the Start menu while it is open.
    fn draw_start_menu(&mut self, ctx: &egui::Context, screen: Rect) {
        if !self.start_open {
            return;
        }
        let mut event = None;
        let menu_state = &mut self.start_menu;
        let assets = &mut self.assets;
        let user = self.user_name.clone();

        egui::Area::new(Id::new("start-menu"))
            .order(Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                ui.set_clip_rect(screen);
                event = startmenu::render(ui, assets, screen, menu_state, &user);
            });

        if let Some(event) = event {
            self.handle_start(event, screen);
        }
    }

    /// Paints the tray balloon tip.
    fn draw_balloon(&mut self, ctx: &egui::Context, screen: Rect, elapsed: f64) {
        let balloon = &mut self.balloon;
        let assets = &mut self.assets;
        egui::Area::new(Id::new("balloon"))
            .order(Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                ui.set_clip_rect(screen);
                balloon::render(ui, assets, screen, elapsed, balloon);
            });
    }

    /// Paints the log-off / turn-off / restart dialog and applies its choice.
    fn draw_power_modal(&mut self, ctx: &egui::Context, screen: Rect) {
        if self.power == PowerState::Start {
            return;
        }
        let progress = self
            .power_started
            .map(|t| t.elapsed().as_secs_f32() / 5.0)
            .unwrap_or(0.0);
        let mut action = None;
        let power = self.power;
        let assets = &mut self.assets;

        egui::Area::new(Id::new("modal"))
            .order(Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                ui.set_clip_rect(screen);
                action = modal::render(ui, assets, screen, power, progress);
            });

        if let Some(action) = action {
            self.apply_modal_action(ctx, action);
        }
    }

    /// Carries out the user's choice in the power dialog.
    fn apply_modal_action(&mut self, ctx: &egui::Context, action: ModalAction) {
        self.power = PowerState::Start;
        self.power_started = None;

        match action {
            ModalAction::TurnOff => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            ModalAction::Restart => self.set_stage(BootStage::Post),
            ModalAction::LogOff | ModalAction::SwitchUser => self.set_stage(BootStage::Logon),
            ModalAction::Cancel | ModalAction::StandBy => {}
        }
    }

    /// Paints the Alt+Tab switcher while it is held open.
    fn draw_alt_tab_switcher(&mut self, ctx: &egui::Context, screen: Rect) {
        if !self.alt_tab_active {
            return;
        }
        let windows = self.switcher_windows();
        if windows.is_empty() {
            return;
        }
        let selected = self.alt_tab_selected.min(windows.len() - 1);
        let highlighted = windows[selected];
        let title = self.windows[highlighted].spec.title.clone();
        let box_rect = alt_tab_rect(screen, windows.len());

        let assets = &mut self.assets;
        let windows_ref = &self.windows;
        egui::Area::new(Id::new("alt-tab-switcher"))
            .order(Order::Tooltip)
            .fixed_pos(box_rect.min)
            .show(ctx, |ui| {
                ui.set_clip_rect(screen);
                let painter = ui.painter();
                paint_alt_tab_frame(painter, box_rect);

                paint_alt_tab_slots(painter, assets, windows_ref, &windows, selected, box_rect);

                painter.text(
                    Pos2::new(box_rect.center().x, box_rect.bottom() - 20.0),
                    Align2::CENTER_CENTER,
                    &title,
                    fonts::bold(12.0),
                    Color32::WHITE,
                );
            });
    }

    /// Paints the desktop context menu and runs the chosen command.
    fn draw_desktop_context_menu(&mut self, ctx: &egui::Context, screen: Rect) {
        let Some(origin) = self.desktop_context_menu else {
            return;
        };
        let items = desktop_context_menu_items();
        let assets = &mut self.assets;
        let hover = &mut self.desktop_context_hover;
        let mut clicked = None;

        egui::Area::new(Id::new("desktop-context-menu"))
            .order(Order::Tooltip)
            .fixed_pos(origin)
            .show(ctx, |ui| {
                ui.set_clip_rect(screen);
                clicked = menu::draw_items_popup(ui, assets, origin, &items, hover, None);
            });

        let Some(action) = clicked else {
            return;
        };
        self.desktop_context_menu = None;
        self.run_desktop_context_command(&action, screen);
    }

    /// Opens the app or clears the selection requested by the context menu.
    fn run_desktop_context_command(&mut self, action: &str, screen: Rect) {
        match action {
            "Properties" => self.launch_named("Display Properties", screen),
            "Refresh" => self.clear_icon_selection(),
            "Text Document" => self.launch_named("Notepad", screen),
            "Bitmap Image" => self.launch_named("Paint", screen),
            _ => {}
        }
    }
}

impl eframe::App for WinXp {
    /// One frame of the shell: boot sequence until the desktop, then the desktop.
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let screen = ctx.content_rect();

        if self.boot_stage != BootStage::Desktop {
            ctx.request_repaint_after(BOOT_FRAME_INTERVAL);
            self.render_boot(&ctx, ui, screen);
            return;
        }

        ctx.request_repaint_after(DESKTOP_FRAME_INTERVAL);
        self.finish_startup(screen);

        let now = chrono::Local::now();
        let elapsed = self.started.elapsed().as_secs_f64();
        let taskbar_top = screen.bottom() - taskbar::HEIGHT;
        let pointer = ctx.input(|i| i.pointer.hover_pos());

        self.update_alt_tab(&ctx);
        self.open_desktop_context_menu(&ctx, taskbar_top);
        self.handle_pointer_press(&ctx, screen, taskbar_top);

        let focused_id = self.focused_app_id();
        let frame = self.draw_desktop_layer(&ctx, screen, pointer);
        self.update_marquee_selection(&ctx, &frame.icon_rects, pointer);
        self.dispatch_desktop_events(frame.taskbar, frame.icon, screen);

        self.draw_window_stack(&ctx, screen, now, focused_id);
        self.launch_pending_apps(screen);
        self.draw_start_menu(&ctx, screen);
        self.draw_balloon(&ctx, screen, elapsed);
        self.draw_power_modal(&ctx, screen);
        self.draw_alt_tab_switcher(&ctx, screen);
        self.draw_desktop_context_menu(&ctx, screen);
    }
}

/// The first account's name, or `"User"` before any account exists.
fn first_account_name(accounts: &crate::core::accounts::Accounts) -> String {
    accounts
        .users
        .first()
        .map(|account| account.name.clone())
        .unwrap_or_else(|| "User".to_owned())
}

/// Desktop shortcuts in their fixed grid order.
fn desktop_icons() -> Vec<DesktopIcon> {
    crate::apps::desktop_icons()
        .into_iter()
        .map(|(kind, icon, title)| DesktopIcon {
            kind,
            icon,
            title,
            focused: false,
        })
        .collect()
}

/// The `--open <app>` value, if the developer passed one.
fn pending_open_argument() -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter()
        .position(|arg| arg == "--open")
        .and_then(|pos| args.get(pos + 1))
        .cloned()
}

/// The phase the session starts in.
///
/// An AppImage that has never been installed goes to the installer; `--skip-boot`
/// jumps straight to the desktop for development; everything else starts at POST.
fn initial_boot_stage() -> BootStage {
    let installed = crate::platform::setup::installed();
    let from_appimage = std::env::var_os("APPIMAGE").is_some();

    if !installed && from_appimage {
        return BootStage::Installing;
    }
    if std::env::args().any(|arg| arg == "--skip-boot") {
        return BootStage::Desktop;
    }
    BootStage::Post
}

/// Window size from a launch spec, falling back to the app's natural size.
///
/// A zero component in `spec.size` means "ask the app", which is how apps like
/// Notepad publish an intrinsic size.
fn resolved_window_size(spec: &LaunchSpec, natural: Vec2) -> Vec2 {
    let width = if spec.size.x == 0.0 {
        natural.x
    } else {
        spec.size.x
    };
    let height = if spec.size.y == 0.0 {
        natural.y
    } else {
        spec.size.y
    };
    Vec2::new(width, height)
}

/// Reads the boot menu's keys for one frame.
fn read_boot_menu_input(ctx: &egui::Context) -> BootMenuInput {
    let mut input = BootMenuInput::default();
    ctx.input(|state| {
        for event in &state.events {
            input.absorb(event);
        }
    });
    input
}

impl BootMenuInput {
    /// Folds one egui event into the accumulated boot-menu state.
    fn absorb(&mut self, event: &egui::Event) {
        let egui::Event::Key {
            key, pressed: true, ..
        } = event
        else {
            return;
        };
        self.any_key = true;
        self.absorb_key(key);
    }

    /// Applies one key press to the navigation flags.
    fn absorb_key(&mut self, key: &egui::Key) {
        match key {
            egui::Key::ArrowUp => self.navigation -= 1,
            egui::Key::ArrowDown => self.navigation += 1,
            egui::Key::Enter => self.enter = true,
            egui::Key::Escape => self.escape = true,
            _ => {}
        }
    }
}

/// The 12-hour label for an hour of the day.
fn hour_label(hour24: u32) -> u32 {
    if hour24 > 12 {
        return hour24 - 12;
    }
    if hour24 == 0 {
        return 12;
    }
    hour24
}

/// `AM` or `PM` for an hour of the day.
fn meridiem(hour24: u32) -> &'static str {
    if hour24 >= 12 {
        "PM"
    } else {
        "AM"
    }
}

/// The Start button's hit rectangle, including its 5px overhang.
fn start_button_rect(screen: Rect, taskbar_top: f32) -> Rect {
    Rect::from_min_max(
        Pos2::new(screen.left() - 5.0, taskbar_top),
        Pos2::new(screen.left() + 100.0, screen.bottom()),
    )
}

/// The Start menu panel's hit rectangle.
fn start_menu_rect(screen: Rect) -> Rect {
    Rect::from_min_max(
        Pos2::new(screen.left(), screen.bottom() - taskbar::HEIGHT - 460.0),
        Pos2::new(screen.left() + startmenu::PANEL_W, screen.bottom()),
    )
}

/// The Alt+Tab dialog rectangle, centered on the screen.
fn alt_tab_rect(screen: Rect, window_count: usize) -> Rect {
    let width = (window_count as f32 * ALT_TAB_SLOT_WIDTH + ALT_TAB_PADDING).max(ALT_TAB_MIN_WIDTH);
    Rect::from_center_size(screen.center(), Vec2::new(width, ALT_TAB_HEIGHT))
}

/// One icon slot inside the Alt+Tab dialog.
fn alt_tab_slot_rect(box_rect: Rect, slot: usize, slots: usize) -> Rect {
    let row_width = slots as f32 * ALT_TAB_SLOT_WIDTH;
    let start_x = box_rect.left() + (box_rect.width() - row_width) / 2.0;
    Rect::from_min_size(
        Pos2::new(
            start_x + slot as f32 * ALT_TAB_SLOT_WIDTH + 6.0,
            box_rect.top() + 16.0,
        ),
        Vec2::splat(32.0),
    )
}

/// Paints the XP Alt+Tab dialog: navy fill, white then black inner border.
fn paint_alt_tab_frame(painter: &egui::Painter, box_rect: Rect) {
    painter.rect_filled(box_rect, 0.0, theme::rgb(0x000080));
    painter.rect_stroke(
        box_rect,
        0.0,
        Stroke::new(2.0, Color32::WHITE),
        StrokeKind::Inside,
    );
    painter.rect_stroke(
        box_rect.shrink(2.0),
        0.0,
        Stroke::new(1.0, Color32::BLACK),
        StrokeKind::Inside,
    );
}

/// Paints every icon slot, highlighting the selected one.
fn paint_alt_tab_slots(
    painter: &egui::Painter,
    assets: &mut Assets,
    windows: &[Window],
    slots: &[usize],
    selected: usize,
    box_rect: Rect,
) {
    for (slot, &window_index) in slots.iter().enumerate() {
        let icon_rect = alt_tab_slot_rect(box_rect, slot, slots.len());
        if slot == selected {
            paint_alt_tab_highlight(painter, icon_rect);
        }
        assets.image_fit(painter, windows[window_index].spec.icon, icon_rect);
    }
}

/// Paints the selection halo behind the highlighted Alt+Tab icon.
fn paint_alt_tab_highlight(painter: &egui::Painter, icon_rect: Rect) {
    let halo = icon_rect.expand(3.0);
    painter.rect_filled(halo, 0.0, theme::rgb(0x316ac5));
    painter.rect_stroke(
        halo,
        0.0,
        Stroke::new(1.0, Color32::WHITE),
        StrokeKind::Inside,
    );
}

/// The XP display name that `apps::from_name` resolves for `kind`.
///
/// Desktop icons carry an [`AppKind`] while launching goes through display
/// names, so this table is the single place the two vocabularies meet.
fn app_kind_title(kind: AppKind) -> &'static str {
    match kind {
        AppKind::InternetExplorer => "Internet Explorer",
        AppKind::Minesweeper => "Minesweeper",
        AppKind::MyComputer => "My Computer",
        AppKind::Notepad => "Notepad",
        AppKind::Paint => "Paint",
        AppKind::Winamp => "Winamp",
        AppKind::Pinball => "Pinball",
        AppKind::ControlPanel => "Control Panel",
        AppKind::UserAccounts => "User Accounts",
        AppKind::Cmd => "Command Prompt",
        AppKind::Run => "Run...",
        AppKind::Explorer => "Windows Explorer",
        AppKind::WineCfg => "Wine Configuration",
        AppKind::DisplayProps => "Display Properties",
        AppKind::AppWiz => "Add or Remove Programs",
        AppKind::Solitaire => "Solitaire",
        AppKind::WordPad => "WordPad",
        AppKind::SndVol => "Volume Control",
        AppKind::WindowsUpdate => "Windows Update",
        AppKind::Calculator => "Calculator",
        AppKind::CharMap => "Character Map",
        AppKind::TaskManager => "Windows Task Manager",
        AppKind::TimeDate => "Date and Time",
        AppKind::RecycleBin => "Recycle Bin",
        AppKind::WinVer => "About Windows",
        AppKind::ImgViewer => "Windows Picture and Fax Viewer",
        AppKind::RegEdit => "Registry Editor",
        AppKind::Help => "Help and Support Center",
        AppKind::SysProps => "System Properties",
        AppKind::MSInfo => "System Information",
        AppKind::DeviceManager => "Device Manager",
        AppKind::FolderOptions => "Folder Options",
        AppKind::SoundSettings => "Sounds and Audio Devices",
        AppKind::InternetOptions => "Internet Options",
        AppKind::Error => "Error",
    }
}

/// A context-menu entry without an icon or shortcut.
fn plain_item(text: &str, disabled: bool) -> MenuItem {
    MenuItem::Item {
        icon: "",
        text: text.to_owned(),
        hotkey: String::new(),
        disabled,
        symbol: Symbol::None,
    }
}

/// A context-menu entry drawn with a check mark.
fn checked_item(text: &str) -> MenuItem {
    MenuItem::Item {
        icon: "",
        text: text.to_owned(),
        hotkey: String::new(),
        disabled: false,
        symbol: Symbol::Check,
    }
}

/// A context-menu entry with an asset icon.
fn icon_item(icon: &'static str, text: &str) -> MenuItem {
    MenuItem::Item {
        icon,
        text: text.to_owned(),
        hotkey: String::new(),
        disabled: false,
        symbol: Symbol::None,
    }
}

/// A context-menu entry that opens a submenu.
fn submenu(text: &str, items: Vec<MenuItem>) -> MenuItem {
    MenuItem::Submenu {
        icon: "",
        text: text.to_owned(),
        items,
        align_bottom: false,
    }
}

/// The "Arrange Icons By" submenu.
fn arrange_icons_submenu() -> MenuItem {
    submenu(
        "Arrange Icons By",
        vec![
            plain_item("Name", false),
            plain_item("Size", false),
            plain_item("Type", false),
            plain_item("Modified", false),
            MenuItem::Separator,
            plain_item("Auto Arrange", false),
            checked_item("Align to Grid"),
            MenuItem::Separator,
            checked_item("Show Desktop Icons"),
        ],
    )
}

/// The "New" submenu.
fn new_object_submenu() -> MenuItem {
    submenu(
        "New",
        vec![
            icon_item("windowsIcons/folder.png", "Folder"),
            plain_item("Shortcut", false),
            MenuItem::Separator,
            icon_item("windowsIcons/327(16x16).png", "Text Document"),
            icon_item("windowsIcons/680(16x16).png", "Bitmap Image"),
        ],
    )
}

/// The desktop's right-click menu.
fn desktop_context_menu_items() -> Vec<MenuItem> {
    vec![
        arrange_icons_submenu(),
        plain_item("Refresh", false),
        MenuItem::Separator,
        plain_item("Paste", true),
        plain_item("Paste Shortcut", true),
        MenuItem::Separator,
        new_object_submenu(),
        MenuItem::Separator,
        plain_item("Properties", false),
    ]
}
