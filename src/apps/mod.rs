//! Application contract and launch registry.
//!
//! Every window in the shell is an [`XpApp`]. This module owns the pieces the
//! shell needs in order to treat them uniformly:
//!
//! * [`AppCtx`] — the borrowed shell services an app may use while drawing.
//! * [`LaunchSpec`] — what the shell knows about a window before it exists.
//! * [`AppKind`] — the closed set of windows WineXP can open.
//! * [`from_name`] — the single translation from a user-facing name (a Start
//!   menu label, a desktop icon, a Run command) to a [`LaunchSpec`].
//!
//! Keeping the name table here means adding an application is a change in two
//! places: a `pub mod` entry and a `from_name` arm, never in the shell.
//!
//! Mirrors `WinXP/apps/index.js` from the original web build.

pub mod appwiz;
pub mod calculator;
pub mod charmap;
pub mod cmd;
pub mod controlpanel;
pub mod devmgmt;
pub mod displayprops;
pub mod errorbox;
pub mod explorer;
pub mod folderopts;
pub mod help;
pub mod imgviewer;
pub mod inetopts;
pub mod internetexplorer;
pub mod minesweeper;
pub mod msinfo;
pub mod mycomputer;
pub mod notepad;
pub mod paint;
pub mod pinball;
pub mod regedit;
pub mod run;
pub mod sndvol32;
pub mod solitaire;
pub mod sounds;
pub mod sysprops;
pub mod taskmgr;
pub mod timedate;
pub mod useraccounts;
pub mod winamp;
pub mod windowsupdate;
pub mod winecfg;
pub mod winver;
pub mod wordpad;

use egui::{Rect, Ui, Vec2};

use crate::ui::assets::Assets;

/// Everything an application needs from the shell while drawing.
///
/// The shell builds one of these per frame and hands it to the active window's
/// [`XpApp::ui`]. An app may mutate the assets cache and the account list
/// directly, and may *request* shell actions (close, launch) through the flags
/// below; the shell performs those actions after the frame is drawn so that no
/// app can reenter the window manager mid-paint.
///
/// # Invariants
///
/// * `content_rect` is the window's client area in screen coordinates; apps
///   must not paint outside it.
/// * Only the focused window receives `focused == true`; keyboard shortcuts must
///   be gated on it, or every open window would react to the same key.
/// * `close` and `launch` are requests, not effects. They are cleared by the
///   shell once honoured.
pub struct AppCtx<'a> {
    /// Bitmap art and its texture cache, shared by every window.
    pub assets: &'a mut Assets,
    /// The per-user account list, so applets can edit names and pictures.
    pub accounts: &'a mut crate::core::accounts::Accounts,
    /// The real Wine `C:\` filesystem (see [`crate::platform::vfs`]).
    pub vfs: &'a crate::platform::vfs::Vfs,
    /// The name of the account currently logged on.
    pub user_name: String,
    /// The content area (below the title bar) in screen coordinates.
    pub content_rect: Rect,
    /// Only the active shell window may handle application keyboard shortcuts.
    pub focused: bool,
    /// Wall-clock time, read once per frame so every window agrees on it.
    pub now: chrono::DateTime<chrono::Local>,
    /// Set to `true` to ask the shell to close this window.
    pub close: bool,
    /// App names to launch when this window is done drawing.
    pub launch: Vec<String>,
}

impl AppCtx<'_> {
    /// Asks the shell to close this window after the current frame.
    ///
    /// Apps call this instead of closing themselves so the window stack and
    /// taskbar are updated in one place, at a point where no window is mid-paint.
    pub fn request_close(&mut self) {
        self.close = true;
    }
}

/// Runs `add` inside a child `Ui` positioned at `rect` (screen coordinates).
///
/// Every XP window is laid out absolutely, so screens and apps share this one
/// helper rather than assembling `UiBuilder` chains: the layout direction and
/// the exact rectangle are part of the XP look, and drift between windows shows
/// up as misaligned controls.
pub fn place<R>(ui: &mut Ui, rect: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
        add,
    )
    .inner
}

/// The inner content of a Windows XP application window.
///
/// Implementors own their state, draw themselves into the client area, and
/// report shell-level wishes through [`AppCtx`]. The shell never inspects an
/// app's fields, so a new application needs no changes outside this module and
/// its own file.
pub trait XpApp {
    /// Draws one frame of the window's client area.
    ///
    /// `ui` is clipped to [`AppCtx::content_rect`]; painting outside it is a bug.
    fn ui(&mut self, ui: &mut Ui, ctx: &mut AppCtx);

    /// Intrinsic window size for apps launched with a zero size (auto layout).
    ///
    /// The shell calls this once, when the window is first created, to resolve
    /// `size == Vec2::ZERO` into real geometry. `None` means "use the size the
    /// launch spec asked for".
    fn natural_size(&self) -> Option<Vec2> {
        None
    }

    /// Dynamic window caption, for apps whose title tracks their state.
    ///
    /// Used by WordPad's dirty marker and Explorer's current path. Returning
    /// `None` keeps the caption from the [`LaunchSpec`].
    fn title(&self) -> Option<String> {
        None
    }
}

/// Which application to launch.
///
/// This is a closed enum rather than a trait object name so that the launch
/// table can be validated by the compiler: adding a variant breaks the `match`
/// in [`create`] until it is handled.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AppKind {
    /// Internet Explorer, backed by WebKit snapshots.
    InternetExplorer,
    /// Minesweeper.
    Minesweeper,
    /// The My Computer namespace browser.
    MyComputer,
    /// Notepad.
    Notepad,
    /// Paint.
    Paint,
    /// Winamp, the bundled media player skin.
    Winamp,
    /// 3D Pinball.
    Pinball,
    /// The Control Panel folder.
    ControlPanel,
    /// User Accounts applet.
    UserAccounts,
    /// Command Prompt.
    Cmd,
    /// The Run dialog.
    Run,
    /// Windows Explorer, also used for the Recycle Bin.
    Explorer,
    /// Wine Configuration.
    WineCfg,
    /// Display Properties.
    DisplayProps,
    /// Add or Remove Programs.
    AppWiz,
    /// Solitaire.
    Solitaire,
    /// WordPad.
    WordPad,
    /// Volume Control.
    SndVol,
    /// The Windows Update applet.
    WindowsUpdate,
    /// Calculator.
    Calculator,
    /// Character Map.
    CharMap,
    /// Windows Task Manager.
    TaskManager,
    /// Date and Time Properties.
    TimeDate,
    /// The Recycle Bin, an Explorer rooted at the trash folder.
    RecycleBin,
    /// About Windows.
    WinVer,
    /// Windows Picture and Fax Viewer.
    ImgViewer,
    /// Registry Editor.
    RegEdit,
    /// Help and Support Center.
    Help,
    /// System Properties.
    SysProps,
    /// System Information.
    MSInfo,
    /// Device Manager.
    DeviceManager,
    /// Folder Options.
    FolderOptions,
    /// Internet Options.
    InternetOptions,
    /// A modal error box; see [`LaunchSpec::message`].
    Error,
    /// Sounds and Audio Devices.
    SoundSettings,
}

/// A window's launch parameters (title, icon, geometry, chrome options).
///
/// The shell consumes one of these to create a window; apps receive the
/// resolved geometry through [`AppCtx::content_rect`] and never see the spec
/// themselves.
#[derive(Clone)]
pub struct LaunchSpec {
    /// Which app to instantiate.
    pub kind: AppKind,
    /// Initial caption; apps may override it through [`XpApp::title`].
    pub title: String,
    /// Asset path for the title-bar and taskbar glyph.
    pub icon: &'static str,
    /// Window size, or [`Vec2::ZERO`] to use [`XpApp::natural_size`].
    pub size: Vec2,
    /// Top-left corner in screen coordinates.
    pub offset: Vec2,
    /// Whether the user may drag the window's edges.
    pub resizable: bool,
    /// Show only the close button in the title bar.
    pub only_close: bool,
    /// Draw the client area with no title bar at all (Winamp's skin).
    pub invisible_header: bool,
    /// Whether launching again should create a second window.
    pub multi_instance: bool,
    /// Error-box message (`\n` separated), only for [`AppKind::Error`].
    pub message: Option<String>,
}

/// Instantiates the application state for a launch spec.
///
/// This is the only place that knows concrete app types, which keeps the shell
/// generic over [`XpApp`] and lets each app stay ignorant of the others.
pub fn create(spec: &LaunchSpec) -> Box<dyn XpApp> {
    match spec.kind {
        AppKind::InternetExplorer => Box::new(internetexplorer::InternetExplorer::default()),
        AppKind::Minesweeper => Box::new(minesweeper::Minesweeper::new()),
        AppKind::MyComputer => Box::new(mycomputer::MyComputer::default()),
        AppKind::Notepad => Box::new(notepad::Notepad::default()),
        AppKind::Paint => Box::new(paint::Paint::default()),
        AppKind::Winamp => Box::new(winamp::Winamp::default()),
        AppKind::Pinball => Box::new(pinball::Pinball::default()),
        AppKind::ControlPanel => Box::new(controlpanel::ControlPanel::default()),
        AppKind::UserAccounts => Box::new(useraccounts::UserAccounts::default()),
        AppKind::Cmd => Box::new(cmd::Cmd::new()),
        AppKind::Run => Box::new(run::Run::default()),
        AppKind::Explorer => Box::new(explorer::Explorer::new("C:/")),
        AppKind::WineCfg => Box::new(winecfg::WineCfg::default()),
        AppKind::DisplayProps => Box::new(displayprops::DisplayProperties::default()),
        AppKind::AppWiz => Box::new(appwiz::AppWiz::default()),
        AppKind::Solitaire => Box::new(solitaire::Solitaire::default()),
        AppKind::WordPad => Box::new(wordpad::WordPad::default()),
        AppKind::SndVol => Box::new(sndvol32::SndVol::default()),
        AppKind::WindowsUpdate => Box::new(windowsupdate::WindowsUpdate::default()),
        AppKind::Calculator => Box::new(calculator::Calculator::default()),
        AppKind::CharMap => Box::new(charmap::CharMap::default()),
        AppKind::TaskManager => Box::new(taskmgr::TaskManager::default()),
        AppKind::TimeDate => Box::new(timedate::TimeDate::default()),
        AppKind::RecycleBin => Box::new(explorer::Explorer::new(crate::platform::vfs::TRASH_XP)),
        AppKind::WinVer => Box::new(winver::WinVer::default()),
        AppKind::ImgViewer => Box::new(imgviewer::ImgViewer::default()),
        AppKind::RegEdit => Box::new(regedit::RegEdit::default()),
        AppKind::Help => Box::new(help::HelpCenter::default()),
        AppKind::SysProps => Box::new(sysprops::SystemProperties::default()),
        AppKind::MSInfo => Box::new(msinfo::SystemInfoApp::default()),
        AppKind::DeviceManager => Box::new(devmgmt::DeviceManager::default()),
        AppKind::FolderOptions => Box::new(folderopts::FolderOptionsApp::default()),
        AppKind::SoundSettings => Box::new(sounds::SoundSettingsApp::default()),
        AppKind::InternetOptions => Box::new(inetopts::InternetOptions::default()),
        AppKind::Error => Box::new(errorbox::ErrorBox::new(
            spec.message
                .clone()
                .unwrap_or_else(|| "Something's wrong!".to_owned()),
        )),
    }
}

/// The windows that should open automatically at logon.
///
/// Deliberately empty: WineXP boots to a bare desktop and the user opens apps
/// from icons or the Start menu. The reference build auto-opened several
/// windows; that behaviour was removed on request.
#[allow(dead_code)]
pub fn boot_windows() -> Vec<LaunchSpec> {
    Vec::new()
}

/// The Recycle Bin icon. Windows XP swapped between an empty and a full bin;
/// [`crate::platform::vfs::RECYCLE_ICONS`] holds both so callers can pick per state.
pub const RECYCLE_ICON: &str = "windowsIcons/recyclebin-32.png";

/// The icons shown on the desktop, in painting order.
///
/// Each entry is `(app, icon asset, caption)`. The shell lays these out top to
/// bottom in the left column, exactly as XP does for a fresh profile.
pub fn desktop_icons() -> Vec<(AppKind, &'static str, &'static str)> {
    vec![
        (AppKind::RecycleBin, RECYCLE_ICON, "Recycle Bin"),
        (
            AppKind::InternetExplorer,
            "windowsIcons/ie.png",
            "Internet Explorer",
        ),
        (
            AppKind::Minesweeper,
            "minesweeper/mine-icon.png",
            "Minesweeper",
        ),
        (
            AppKind::MyComputer,
            "windowsIcons/676(32x32).png",
            "My Computer",
        ),
        (AppKind::Notepad, "windowsIcons/327(32x32).png", "Notepad"),
        (AppKind::Winamp, "windowsIcons/winamp.png", "Winamp"),
        (AppKind::Paint, "windowsIcons/680(32x32).png", "Paint"),
        (AppKind::Pinball, "windowsIcons/pinball.png", "Pinball"),
    ]
}

/// Resolves a user-facing name to the window it should open.
///
/// This is the table behind Start menu entries, desktop icons and typed Run
/// commands (`appSettings` in the original build). The lookup is grouped by
/// category so each list stays reviewable, and the first match wins; several
/// names exist per app because XP itself accepted aliases (`winver`,
/// `About Windows`, `.cpl` and `.msc` paths).
///
/// # Arguments
///
/// * `name` - the label or command, matched case-sensitively as XP does.
/// * `screen` - current desktop size, needed to centre dialog-style windows.
///
/// # Returns
///
/// The matching spec, or a centred "Application not found" error box, which is
/// what double-clicking a dead shortcut produces in XP.
pub fn from_name(name: &str, screen: Vec2) -> Option<LaunchSpec> {
    shell_window(name, screen)
        .or_else(|| accessory_window(name))
        .or_else(|| system_tool_window(name))
        .or_else(|| game_window(name))
        .or_else(|| Some(missing_application(screen)))
}

/// Desktop, Explorer and shell surfaces: the windows the taskbar itself opens.
fn shell_window(name: &str, screen: Vec2) -> Option<LaunchSpec> {
    let spec = match name {
        "Recycle Bin" => Spec::window(AppKind::RecycleBin, "Recycle Bin", RECYCLE_ICON)
            .sized(620.0, 440.0)
            .at(120.0, 60.0)
            .multiple()
            .build(),
        "Internet Explorer" => Spec::window(
            AppKind::InternetExplorer,
            "InternetExplorer",
            "windowsIcons/ie-paper.png",
        )
        .sized(700.0, 500.0)
        .at(140.0, 30.0)
        .multiple()
        .build(),
        "My Computer" => Spec::window(
            AppKind::MyComputer,
            "My Computer",
            "windowsIcons/676(16x16).png",
        )
        .sized(660.0, 500.0)
        .at(260.0, 50.0)
        .build(),
        "Windows Explorer" | "Explorer" => {
            Spec::window(AppKind::Explorer, "C:\\", "windowsIcons/156(16x16).png")
                .sized(660.0, 500.0)
                .at(210.0, 70.0)
                .multiple()
                .build()
        }
        "Control Panel" => Spec::window(
            AppKind::ControlPanel,
            "Control Panel",
            "windowsIcons/300(32x32).png",
        )
        .sized(660.0, 500.0)
        .at(200.0, 90.0)
        .build(),
        "Command Prompt" | "Command Prompt (cmd)" => Spec::window(
            AppKind::Cmd,
            "C:\\WINDOWS\\System32\\cmd.exe",
            "windowsIcons/56(16x16).png",
        )
        .sized(657.0, 350.0)
        .at(100.0, 140.0)
        .multiple()
        .build(),
        "Run..." | "Run" => Spec::window(AppKind::Run, "Run", "cpl/run.png")
            .sized(341.0, 154.0)
            .at((screen.x * 0.10).round(), (screen.y - 300.0).max(0.0))
            .fixed()
            .only_close()
            .build(),
        _ => return None,
    };
    Some(spec)
}

/// Accessories: the document and media tools on the Start menu's first page.
fn accessory_window(name: &str) -> Option<LaunchSpec> {
    let spec = match name {
        "Notepad" => Spec::window(
            AppKind::Notepad,
            "Untitled - Notepad",
            "windowsIcons/327(16x16).png",
        )
        .sized(660.0, 500.0)
        .at(270.0, 60.0)
        .multiple()
        .build(),
        "Paint" => Spec::window(
            AppKind::Paint,
            "Untitled - Paint",
            "windowsIcons/680(16x16).png",
        )
        .sized(660.0, 500.0)
        .at(280.0, 70.0)
        .multiple()
        .build(),
        "WordPad" => Spec::window(
            AppKind::WordPad,
            "Untitled - WordPad",
            "windowsIcons/153(16x16).png",
        )
        .sized(800.0, 600.0)
        .at(150.0, 70.0)
        .multiple()
        .build(),
        // Calculator, Character Map and the other bundled tools publish their
        // own geometry constants; keeping them in the app avoids two sources
        // of truth for the window size.
        "Calculator" => Spec::window(
            AppKind::Calculator,
            calculator::WINDOW_TITLE,
            calculator::WINDOW_ICON,
        )
        .sized(calculator::WINDOW_WIDTH, calculator::WINDOW_HEIGHT)
        .at(240.0, 210.0)
        .fixed()
        .multiple()
        .build(),
        "Character Map" => Spec::window(
            AppKind::CharMap,
            charmap::WINDOW_TITLE,
            charmap::WINDOW_ICON,
        )
        .sized(charmap::WINDOW_WIDTH, charmap::WINDOW_HEIGHT)
        .at(210.0, 150.0)
        .fixed()
        .multiple()
        .build(),
        "Volume Control" => Spec::window(
            AppKind::SndVol,
            "Volume Control",
            "windowsIcons/690(16x16).png",
        )
        .sized(460.0, 269.0)
        .at(300.0, 200.0)
        .fixed()
        .multiple()
        .build(),
        "Windows Picture and Fax Viewer" | "imgviewer" => Spec::window(
            AppKind::ImgViewer,
            "Windows Picture and Fax Viewer",
            "windowsIcons/307(32x32).png",
        )
        .sized(640.0, 420.0)
        .at(140.0, 60.0)
        .multiple()
        .build(),
        "Winamp" => Spec::window(AppKind::Winamp, "Winamp", "windowsIcons/winamp.png")
            .fixed()
            .headerless()
            .build(),
        "About Windows" | "winver" | "About Wordpad" => {
            Spec::window(AppKind::WinVer, "About Windows", "windowsIcons/29.png")
                .sized(416.0, 340.0)
                .at(200.0, 140.0)
                .fixed()
                .only_close()
                .build()
        }
        "Help and Support" | "Help and Support Center" | "Help" | "helpctr" => Spec::window(
            AppKind::Help,
            "Help and Support Center",
            "windowsIcons/747(16x16).png",
        )
        .sized(800.0, 550.0)
        .at(120.0, 60.0)
        .build(),
        _ => return None,
    };
    Some(spec)
}

/// System tools and Control Panel applets: everything that inspects or
/// reconfigures the machine rather than editing a document.
fn system_tool_window(name: &str) -> Option<LaunchSpec> {
    let spec = match name {
        "Windows Task Manager" | "Task Manager" => Spec::window(
            AppKind::TaskManager,
            taskmgr::WINDOW_TITLE,
            taskmgr::WINDOW_ICON,
        )
        .sized(taskmgr::WINDOW_WIDTH, taskmgr::WINDOW_HEIGHT)
        .at(250.0, 120.0)
        .fixed()
        .build(),
        "Date and Time" | "Date and Time Properties" => Spec::window(
            AppKind::TimeDate,
            timedate::WINDOW_TITLE,
            timedate::WINDOW_ICON,
        )
        .sized(timedate::WINDOW_WIDTH, timedate::WINDOW_HEIGHT)
        .at(230.0, 110.0)
        .fixed()
        .build(),
        "Windows Update" => Spec::window(
            AppKind::WindowsUpdate,
            windowsupdate::WINDOW_TITLE,
            windowsupdate::WINDOW_ICON,
        )
        .sized(windowsupdate::WINDOW_WIDTH, windowsupdate::WINDOW_HEIGHT)
        .at(180.0, 70.0)
        .fixed()
        .build(),
        "System Information" | "msinfo32" | "msinfo32.exe" | "msinfo" => Spec::window(
            AppKind::MSInfo,
            "System Information",
            "windowsIcons/view-info.ico",
        )
        .sized(660.0, 520.0)
        .at(150.0, 70.0)
        .build(),
        "Device Manager" | "devmgmt.msc" => Spec::window(
            AppKind::DeviceManager,
            "Device Manager",
            "windowsIcons/676(32x32).png",
        )
        .sized(600.0, 480.0)
        .at(140.0, 80.0)
        .build(),
        "Registry Editor" | "regedit" => {
            Spec::window(AppKind::RegEdit, "Registry Editor", "windowsIcons/29.png")
                .sized(657.0, 420.0)
                .at(120.0, 50.0)
                .build()
        }
        "System Properties" | "sysdm.cpl" | "System" => Spec::window(
            AppKind::SysProps,
            "System Properties",
            "windowsIcons/29.png",
        )
        .sized(424.0, 468.0)
        .at(200.0, 90.0)
        .fixed()
        .build(),
        "User Accounts" => Spec::window(AppKind::UserAccounts, "User Accounts", "cpl/users.png")
            .sized(640.0, 530.0)
            .at(180.0, 120.0)
            .fixed()
            .build(),
        "Wine Configuration" | "winecfg" => Spec::window(
            AppKind::WineCfg,
            "Wine Configuration",
            "windowsIcons/300(16x16).png",
        )
        .sized(520.0, 430.0)
        .at(250.0, 130.0)
        .fixed()
        .build(),
        "Display Properties" | "Display" => Spec::window(
            AppKind::DisplayProps,
            "Display Properties",
            "windowsIcons/680(16x16).png",
        )
        .sized(398.0, 423.0)
        .at(320.0, 110.0)
        .fixed()
        .build(),
        "Add or Remove Programs" => Spec::window(
            AppKind::AppWiz,
            "Add or Remove Programs",
            "windowsIcons/297(32x32).png",
        )
        .sized(550.0, 400.0)
        .at(240.0, 120.0)
        .fixed()
        .build(),
        "Internet Options" | "inetcpl.cpl" => Spec::window(
            AppKind::InternetOptions,
            "Internet Properties",
            "windowsIcons/ie-paper.png",
        )
        .sized(460.0, 440.0)
        .at(230.0, 90.0)
        .fixed()
        .build(),
        "Folder Options" | "control folders" => Spec::window(
            AppKind::FolderOptions,
            "Folder Options",
            "windowsIcons/299(32x32).png",
        )
        .sized(420.0, 440.0)
        .at(220.0, 90.0)
        .fixed()
        .build(),
        "Sounds and Audio Devices" | "control mmsys.cpl" => Spec::window(
            AppKind::SoundSettings,
            "Sounds and Audio Devices",
            "windowsIcons/846(32x32).png",
        )
        .sized(400.0, 420.0)
        .at(240.0, 100.0)
        .fixed()
        .build(),
        _ => return None,
    };
    Some(spec)
}

/// Games: the three titles shipped with XP under `All Programs ▸ Games`.
fn game_window(name: &str) -> Option<LaunchSpec> {
    let spec = match name {
        // A zero size means "ask the app": Minesweeper's window is sized by
        // the difficulty the player picks, so the board decides.
        "Minesweeper" => Spec::window(
            AppKind::Minesweeper,
            "Minesweeper",
            "minesweeper/mine-icon.png",
        )
        .at(190.0, 180.0)
        .fixed()
        .multiple()
        .build(),
        "Solitaire" => Spec::window(
            AppKind::Solitaire,
            "Solitaire",
            "windowsIcons/solitaire.png",
        )
        .sized(800.0, 600.0)
        .at(140.0, 60.0)
        .fixed()
        .multiple()
        .build(),
        "Pinball" | "3D Pinball" => {
            Spec::window(AppKind::Pinball, "3D Pinball", "windowsIcons/pinball.png")
                .at(330.0, 40.0)
                .build()
        }
        _ => return None,
    };
    Some(spec)
}

/// The centred error box XP shows for a shortcut or command it cannot resolve.
///
/// The message deliberately does not echo the name the user asked for: XP's
/// own dialog says only `C:\` over a disabled `Application not found` label.
fn missing_application(screen: Vec2) -> LaunchSpec {
    LaunchSpec {
        kind: AppKind::Error,
        title: "C:\\".to_owned(),
        icon: "windowsIcons/897(16x16).png",
        size: Vec2::new(380.0, 0.0),
        offset: Vec2::new(screen.x / 2.0 - 190.0, screen.y / 2.0 - 60.0),
        resizable: false,
        only_close: true,
        invisible_header: false,
        multi_instance: true,
        message: Some("C:\\\nApplication not found".to_owned()),
    }
}

/// Fluent builder for the common case of a window whose only differences from
/// the default are size, position and chrome.
///
/// It exists so the launch table above reads as data instead of as a wall of
/// nine-field struct literals. Defaults describe an ordinary XP window:
/// resizable, all three title-bar buttons, one instance.
struct Spec {
    /// The spec being assembled.
    inner: LaunchSpec,
}

impl Spec {
    /// Starts a spec with default chrome and automatic (app-chosen) size.
    ///
    /// # Arguments
    ///
    /// * `kind` - the application to launch.
    /// * `title` - initial caption, overridable by [`XpApp::title`].
    /// * `icon` - asset path for the title-bar and taskbar glyph.
    fn window(kind: AppKind, title: &'static str, icon: &'static str) -> Self {
        Self {
            inner: LaunchSpec {
                kind,
                title: title.to_owned(),
                icon,
                size: Vec2::ZERO,
                offset: Vec2::ZERO,
                resizable: true,
                only_close: false,
                invisible_header: false,
                multi_instance: false,
                message: None,
            },
        }
    }

    /// Sets the window size in points; `ZERO` means "ask the app".
    fn sized(mut self, width: f32, height: f32) -> Self {
        self.inner.size = Vec2::new(width, height);
        self
    }

    /// Positions the window's top-left corner in screen coordinates.
    fn at(mut self, x: f32, y: f32) -> Self {
        self.inner.offset = Vec2::new(x, y);
        self
    }

    /// Marks the window as size-locked, as XP does for dialogs.
    fn fixed(mut self) -> Self {
        self.inner.resizable = false;
        self
    }

    /// Shows only the close button in the title bar.
    fn only_close(mut self) -> Self {
        self.inner.only_close = true;
        self
    }

    /// Draws no title bar at all (used by skins like Winamp).
    fn headerless(mut self) -> Self {
        self.inner.invisible_header = true;
        self
    }

    /// Allows several windows of this app at once.
    fn multiple(mut self) -> Self {
        self.inner.multi_instance = true;
        self
    }

    /// Produces the finished spec.
    fn build(self) -> LaunchSpec {
        self.inner
    }
}
