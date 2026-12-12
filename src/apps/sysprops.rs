//! System Properties (`sysdm.cpl`) — the Windows XP "System Properties" dialog.
//!
//! Seven tabs in a two-row tab strip, exactly as `sysdm.cpl` lays them out:
//! General, Computer Name, Hardware, Advanced, System Restore, Automatic
//! Updates and Remote. The General and Computer Name tabs report the **real**
//! host (see [`crate::platform::sysinfo`]); the operating-system strings are the fixed
//! Windows XP Professional / Version 2002 / Service Pack 3 identity.

use egui::{Align2, Color32, FontId, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::apps::{AppCtx, XpApp};
use crate::platform::sysinfo::SystemInfo;
use crate::ui::assets::Assets;
use crate::ui::fonts;
use crate::ui::theme;

/// The dialog's intrinsic width.
const WINDOW_W: f32 = 424.0;
/// The dialog's intrinsic height.
const WINDOW_H: f32 = 468.0;
/// Inset between the dialog edge and its contents.
const PAD: f32 = 8.0;
/// Height of a standard dialog row, tall enough for an 11 pt button.
const ROW_H: f32 = 23.0;
/// Height reserved for the OK / Cancel / Apply row.
const FOOTER_H: f32 = 40.0;
/// Height of one tab row.
const TAB_ROW_H: f32 = 22.0;
/// Horizontal padding a tab caption adds around its measured text.
const TAB_LABEL_PAD: f32 = 18.0;
/// Gap between adjacent tabs on the same row.
const TAB_GAP: f32 = 1.0;

/// The OS identity the dialog presents (fixed, XP Professional SP3).
const OS_PRODUCT: &str = "Microsoft\u{00ae} Windows XP";
/// The edition line under the product name.
const OS_EDITION: &str = "Professional";
/// The version line under the edition.
const OS_VERSION: &str = "Version 2002";
/// The service-pack line under the version.
const OS_SERVICE_PACK: &str = "Service Pack 3";
/// The copyright line closing the lock-up.
const OS_COPYRIGHT: &str = "Copyright \u{00a9} 1985-2001 Microsoft Corporation";

/// The computer name shown when the host has not reported one yet.
const DEFAULT_HOSTNAME: &str = "WINXP-HOME";
/// The workgroup every fresh XP install joins.
const DEFAULT_WORKGROUP: &str = "WORKGROUP";

/// Intro paragraph on the Computer Name tab.
const COMPUTER_NAME_INTRO: &str =
    "Windows uses the following information to identify your computer on the network.";
/// Hint under the computer-description field, quoted as in `sysdm.cpl`.
const DESCRIPTION_HINT: &str = "For example: \"Kitchen Computer\" or \"Mary's Computer\".";
/// Device Manager paragraph on the Hardware tab.
const DEVICES_TEXT: &str = "Device Manager lists all the hardware devices installed on your computer. Use the Device Manager to change the properties of any device.";
/// Hardware profiles paragraph on the Hardware tab.
const PROFILES_TEXT: &str = "Hardware profiles provide a way for you to set up and store different hardware configurations.";
/// System Restore paragraph on the Restore tab.
const RESTORE_TEXT: &str = "You can use System Restore to undo harmful changes to your computer and restore its settings and performance. System Restore returns your computer to an earlier time (called a restore point) without causing you to lose recent work, such as saved documents, e-mail, or history and favorites lists.";
/// Note under the Automatic Updates choices.
const UPDATES_NOTE: &str =
    "Automatic Updates is not installed in this build; use Windows Update to check for updates.";
/// Remote Assistance paragraph on the Remote tab.
const REMOTE_ASSISTANCE_TEXT: &str =
    "Allow Remote Assistance invitations to be sent from this computer.";
/// Remote Desktop paragraph on the Remote tab.
const REMOTE_DESKTOP_TEXT: &str = "Allow users to connect remotely to this computer.";

/// The seven pages of the dialog, in tab-strip order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SysTab {
    /// OS lock-up, registration and detected hardware.
    General,
    /// Description, full computer name and workgroup.
    ComputerName,
    /// Device Manager entry and hardware profiles.
    Hardware,
    /// Performance, profiles, startup and environment variables.
    Advanced,
    /// System Restore switch.
    Restore,
    /// Automatic Updates choice.
    Updates,
    /// Remote Assistance and Remote Desktop switches.
    Remote,
}

/// The tab strip: each caption and the page it selects.
const TABS: &[(&str, SysTab)] = &[
    ("General", SysTab::General),
    ("Computer Name", SysTab::ComputerName),
    ("Hardware", SysTab::Hardware),
    ("Advanced", SysTab::Advanced),
    ("System Restore", SysTab::Restore),
    ("Automatic Updates", SysTab::Updates),
    ("Remote", SysTab::Remote),
];

/// System Properties' window state: the selected page, the detected hardware,
/// and the toggles the drawing-only pages keep locally.
pub struct SystemProperties {
    /// The page currently shown in the body panel.
    tab: SysTab,
    /// The last hardware report received from the detector.
    info: SystemInfo,
    /// Channel the background detector reports through.
    pending_info: std::sync::mpsc::Receiver<SystemInfo>,
    /// Computer description typed on the Computer Name tab.
    description: String,
    /// Whether System Restore is switched off.
    restore_off: bool,
    /// Index of the chosen Automatic Updates option.
    updates: usize,
    /// Whether Remote Assistance invitations are allowed.
    remote_assistance: bool,
    /// Whether Remote Desktop connections are allowed.
    remote_desktop: bool,
    /// Whether the read-only environment-variable window is open.
    show_environment: bool,
}

impl Default for SystemProperties {
    /// Opens on General with the hardware probe already running.
    ///
    /// The probe is asynchronous because reading `/proc` and querying DMI can
    /// take long enough to stall the first frame of the shell.
    fn default() -> Self {
        Self {
            tab: SysTab::General,
            info: SystemInfo::default(),
            pending_info: crate::platform::sysinfo::detect_async(),
            description: String::new(),
            restore_off: false,
            updates: 0,
            remote_assistance: true,
            remote_desktop: false,
            show_environment: false,
        }
    }
}

impl XpApp for SystemProperties {
    /// Reports the fixed dialog size `sysdm.cpl` opens at.
    fn natural_size(&self) -> Option<Vec2> {
        Some(Vec2::new(WINDOW_W, WINDOW_H))
    }

    /// Paints the dialog: face, tab strip, the selected page, then the buttons.
    ///
    /// While the hardware probe is still running the dialog asks for another
    /// frame every 100 ms, because the report arrives on a channel rather than
    /// through an egui wake-up.
    fn ui(&mut self, ui: &mut Ui, ctx: &mut AppCtx) {
        self.receive_hardware_report(ui.ctx());

        let area = ctx.content_rect;
        ui.painter().rect_filled(area, 0.0, theme::rgb(0xf0f0ea));

        let strip_height = self.tab_strip(ui, area);
        let panel = Rect::from_min_max(
            Pos2::new(area.left() + PAD, area.top() + strip_height),
            Pos2::new(area.right() - PAD, area.bottom() - FOOTER_H),
        );
        ui.painter().rect_filled(panel, 0.0, theme::rgb(0xf0f0ea));

        match self.tab {
            SysTab::General => self.general_tab(ui, ctx.assets, panel, &ctx.user_name),
            SysTab::ComputerName => self.computer_name_tab(ui, panel),
            SysTab::Hardware => self.hardware_tab(ui, ctx, panel),
            SysTab::Advanced => self.advanced_tab(ui, panel),
            SysTab::Restore => self.restore_tab(ui, panel),
            SysTab::Updates => self.updates_tab(ui, panel),
            SysTab::Remote => self.remote_tab(ui, panel),
        }

        self.footer(ui, ctx, area);
        if self.show_environment {
            draw_environment_window(ui, &mut self.show_environment);
        }
    }
}

impl SystemProperties {
    /// Moves a finished hardware report into `self.info`, if one arrived.
    ///
    /// # Side effects
    ///
    /// Requests a repaint every 100 ms until the first report lands, so the
    /// General tab fills itself in without the user moving the mouse.
    fn receive_hardware_report(&mut self, egui_ctx: &egui::Context) {
        if let Ok(info) = self.pending_info.try_recv() {
            self.info = info;
        }
        if self.info.source.is_none() {
            egui_ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    /// Lays the tabs into as many rows as the width needs (XP uses two here).
    ///
    /// # Returns
    ///
    /// The total strip height, so the body panel can be placed below it.
    fn tab_strip(&mut self, ui: &mut Ui, area: Rect) -> f32 {
        let font = FontId::proportional(11.0);
        let rows = tab_rows(ui, &font, area.width() - 2.0 * PAD);
        let strip_height = rows.len() as f32 * TAB_ROW_H;
        let strip = TabStrip {
            area,
            last_row: rows.len().saturating_sub(1),
            baseline: area.top() + strip_height,
        };
        paint_strip_baseline(ui, area, strip.baseline);

        for (row_index, row) in rows.iter().enumerate() {
            paint_tab_row(ui, &strip, row, row_index, &mut self.tab, &font);
        }
        strip_height
    }

    /// Draws the General page: the OS lock-up, registration, and the host summary.
    fn general_tab(&mut self, ui: &mut Ui, assets: &mut Assets, panel: Rect, username: &str) {
        let center_x = panel.center().x;
        let left = panel.left() + 12.0;

        let logo_bottom = paint_logo(ui, assets, panel, center_x);
        let mut y = paint_edition_block(ui, center_x, logo_bottom + 8.0);

        divider(ui, panel, y);
        y += 12.0;

        let name = if username.is_empty() {
            "User"
        } else {
            username
        };
        y = paint_registered_to(ui, left, y, name);
        paint_computer_summary(ui, panel, left, y, &self.info);
    }

    /// Draws the Computer Name page: description field, name and workgroup.
    fn computer_name_tab(&mut self, ui: &mut Ui, panel: Rect) {
        let left = panel.left() + 12.0;
        let wrap_width = panel.width() - 24.0;

        let mut y = panel.top() + 12.0;
        y = wrapped(ui, left, y, wrap_width, COMPUTER_NAME_INTRO, Color32::BLACK) + 12.0;
        y = self.paint_description_field(ui, panel, left, y);

        let host = self
            .info
            .hostname
            .clone()
            .unwrap_or_else(|| DEFAULT_HOSTNAME.to_owned());
        y = group_box(ui, left, y, &host, "Full computer name") + 10.0;
        y = group_box(ui, left, y, DEFAULT_WORKGROUP, "Workgroup") + 14.0;

        paint_name_buttons(ui, left, y);
    }

    /// Draws the computer-description caption, field and hint.
    ///
    /// # Returns
    ///
    /// The y coordinate below the hint.
    fn paint_description_field(&mut self, ui: &mut Ui, panel: Rect, left: f32, y: f32) -> f32 {
        ui.painter().text(
            Pos2::new(left, y),
            Align2::LEFT_TOP,
            "Computer description:",
            FontId::proportional(11.0),
            Color32::BLACK,
        );
        let field = Rect::from_min_size(
            Pos2::new(left + 130.0, y - 3.0),
            Vec2::new(panel.width() - 150.0, 19.0),
        );
        ui.painter().rect_filled(field, 0.0, Color32::WHITE);
        ui.painter().rect_stroke(
            field,
            0.0,
            Stroke::new(1.0, theme::rgb(0x7f9db9)),
            StrokeKind::Inside,
        );
        ui.put(
            field.shrink2(Vec2::new(3.0, 1.0)),
            egui::TextEdit::singleline(&mut self.description)
                .font(FontId::proportional(11.0))
                .frame(egui::Frame::NONE)
                .desired_width(field.width()),
        );
        wrapped(
            ui,
            left + 130.0,
            y + 20.0,
            panel.width() - 150.0,
            DESCRIPTION_HINT,
            theme::rgb(0x666666),
        ) + 16.0
    }

    /// Draws the Hardware page: the Devices entry points and hardware profiles.
    fn hardware_tab(&mut self, ui: &mut Ui, ctx: &mut AppCtx, panel: Rect) {
        let y = paint_devices_group(ui, ctx, panel);
        paint_profiles_group(ui, panel, y);
    }

    /// Draws the Advanced page: four entry points, one of which opens the
    /// environment-variable window.
    fn advanced_tab(&mut self, ui: &mut Ui, panel: Rect) {
        let left = panel.left() + 12.0;
        let wrap_width = panel.width() - 100.0;
        let mut y = panel.top() + 12.0;

        for (title, description) in ADVANCED_GROUPS {
            y = group_header(ui, left, y, title, fonts::bold(11.0));
            y = wrapped(ui, left, y + 2.0, wrap_width, description, Color32::BLACK) + 6.0;
            y += self.paint_advanced_button(ui, left, y, title);
        }
    }

    /// Draws one Advanced-page button and returns the vertical space it used.
    ///
    /// Only the Environment Variables entry is live; the other three are drawn
    /// in their disabled state because the port has no dialogs behind them.
    fn paint_advanced_button(&mut self, ui: &mut Ui, left: f32, y: f32, title: &str) -> f32 {
        let is_environment = title == "Environment Variables";
        let label = if is_environment {
            "Environment Variables"
        } else {
            "Settings"
        };
        let width = if is_environment { 150.0 } else { 96.0 };
        let rect = Rect::from_min_size(Pos2::new(left, y), Vec2::new(width, ROW_H));
        if button(ui, rect, label, !is_environment) {
            self.show_environment = true;
        }
        ROW_H + 14.0
    }

    /// Draws the System Restore page: the explanation and the off switch.
    fn restore_tab(&mut self, ui: &mut Ui, panel: Rect) {
        let left = panel.left() + 12.0;
        let wrap_width = panel.width() - 24.0;
        let y = wrapped(
            ui,
            left,
            panel.top() + 12.0,
            wrap_width,
            RESTORE_TEXT,
            Color32::BLACK,
        );
        if checkbox(
            ui,
            Pos2::new(left, y + 16.0),
            self.restore_off,
            "Turn off System Restore on all drives",
        ) {
            self.restore_off = !self.restore_off;
        }
    }

    /// Draws the Automatic Updates page: four exclusive choices and a note.
    fn updates_tab(&mut self, ui: &mut Ui, panel: Rect) {
        let left = panel.left() + 12.0;
        let wrap_width = panel.width() - 24.0;
        let mut y = panel.top() + 12.0;

        for (index, label) in UPDATES_OPTIONS.iter().enumerate() {
            if radio(ui, Pos2::new(left, y), self.updates == index, label) {
                self.updates = index;
            }
            y += 20.0;
        }
        wrapped(
            ui,
            left,
            y + 4.0,
            wrap_width,
            UPDATES_NOTE,
            theme::rgb(0x666666),
        );
    }

    /// Draws the Remote page: Remote Assistance and Remote Desktop groups.
    fn remote_tab(&mut self, ui: &mut Ui, panel: Rect) {
        let left = panel.left() + 12.0;
        let wrap_width = panel.width() - 24.0;

        let mut y = group_header(
            ui,
            left,
            panel.top() + 12.0,
            "Remote Assistance",
            fonts::bold(11.0),
        );
        y = wrapped(
            ui,
            left,
            y + 2.0,
            wrap_width,
            REMOTE_ASSISTANCE_TEXT,
            Color32::BLACK,
        ) + 6.0;
        if checkbox(
            ui,
            Pos2::new(left, y),
            self.remote_assistance,
            REMOTE_ASSISTANCE_TEXT,
        ) {
            self.remote_assistance = !self.remote_assistance;
        }
        y += 28.0;

        y = group_header(ui, left, y, "Remote Desktop", fonts::bold(11.0));
        // The paragraph sits two pixels below the heading but the check box
        // clears it by eighteen, as the original dialog lay it out.
        y = wrapped(
            ui,
            left,
            y + 2.0,
            wrap_width,
            REMOTE_DESKTOP_TEXT,
            Color32::BLACK,
        ) + 22.0;
        if checkbox(
            ui,
            Pos2::new(left, y),
            self.remote_desktop,
            REMOTE_DESKTOP_TEXT,
        ) {
            self.remote_desktop = !self.remote_desktop;
        }
    }

    /// Draws the OK / Cancel / Apply row.
    ///
    /// Apply stays disabled, as it does before any page here can be edited;
    /// OK and Cancel both close the window.
    fn footer(&mut self, ui: &mut Ui, ctx: &mut AppCtx, area: Rect) {
        let y = area.bottom() - 30.0;
        let mut x = area.right() - 12.0;
        for (label, closes) in [("Apply", false), ("Cancel", true), ("OK", true)] {
            let width = 75.0;
            let rect = Rect::from_min_size(Pos2::new(x - width, y), Vec2::new(width, ROW_H));
            x -= width + 8.0;
            if button(ui, rect, label, label == "Apply") && closes {
                ctx.request_close();
            }
        }
    }
}

/// The four Advanced-page entry points, in strip order.
const ADVANCED_GROUPS: [(&str, &str); 4] = [
    (
        "Performance",
        "Visual effects, processor scheduling, memory usage, and virtual memory",
    ),
    ("User Profiles", "Desktop settings related to your logon"),
    (
        "Startup and Recovery",
        "System startup, system failure, and debugging information",
    ),
    (
        "Environment Variables",
        "Environment variables that are active for this session",
    ),
];

/// The Automatic Updates choices, most automatic first.
const UPDATES_OPTIONS: [&str; 4] = [
    "Automatic (recommended)",
    "Download updates for me, but let me choose when to install them",
    "Notify me but don't automatically download or install them",
    "Turn off Automatic Updates",
];

/// The vertical geometry shared by every row of the tab strip.
struct TabStrip {
    /// The dialog area the strip is laid out in.
    area: Rect,
    /// Index of the bottom row, the only row whose selected tab merges into
    /// the body panel.
    last_row: usize,
    /// Y coordinate of the strip's bottom edge, where the divider sits.
    baseline: f32,
}

impl TabStrip {
    /// Returns the top edge of the given row.
    fn row_top(&self, row_index: usize) -> f32 {
        self.area.top() + row_index as f32 * TAB_ROW_H
    }
}

/// Packs the tab indices into rows that fit `max_width`.
///
/// Exists because XP's strip wraps to a second row at this dialog width, and
/// the body panel is placed below whatever height that produces.
fn tab_rows(ui: &Ui, font: &FontId, max_width: f32) -> Vec<Vec<usize>> {
    let mut rows: Vec<Vec<usize>> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    let mut row_width = 0.0;

    for (index, (label, _)) in TABS.iter().enumerate() {
        let width = measure(ui, label, font) + TAB_LABEL_PAD;
        if !current.is_empty() && row_width + width > max_width {
            rows.push(std::mem::take(&mut current));
            row_width = 0.0;
        }
        current.push(index);
        row_width += width + TAB_GAP;
    }
    if !current.is_empty() {
        rows.push(current);
    }
    rows
}

/// Draws the strip's divider, which the body panel's top edge continues.
fn paint_strip_baseline(ui: &Ui, area: Rect, baseline: f32) {
    ui.painter().line_segment(
        [
            Pos2::new(area.left() + PAD, baseline),
            Pos2::new(area.right() - PAD, baseline),
        ],
        Stroke::new(1.0, theme::rgb(0x919b9c)),
    );
}

/// Draws one row of tabs and records the page the user selected.
fn paint_tab_row(
    ui: &mut Ui,
    strip: &TabStrip,
    row: &[usize],
    row_index: usize,
    selected: &mut SysTab,
    font: &FontId,
) {
    let mut x = strip.area.left() + PAD;

    for &index in row {
        let (label, tab) = TABS[index];
        let width = measure(ui, label, font) + TAB_LABEL_PAD;
        let is_selected = tab == *selected;
        let rect = tab_rect(x, strip.row_top(row_index), width, is_selected);
        let response = ui.interact(rect, Id::new(("sys-tab", index)), Sense::click());
        if response.clicked() {
            *selected = tab;
        }
        if is_selected {
            paint_selected_tab(ui, rect, strip, row_index);
        } else {
            paint_unselected_tab(ui, rect, response.hovered());
        }
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            label,
            font.clone(),
            Color32::BLACK,
        );
        x += width + TAB_GAP;
    }
}

/// The rectangle of one tab.
///
/// An unselected tab is two pixels shorter and drops two pixels down, which is
/// what makes the selected tab look like it is in front.
fn tab_rect(x: f32, top: f32, width: f32, selected: bool) -> Rect {
    if selected {
        return Rect::from_min_size(Pos2::new(x, top), Vec2::new(width, TAB_ROW_H));
    }
    Rect::from_min_size(Pos2::new(x, top + 2.0), Vec2::new(width, TAB_ROW_H - 2.0))
}

/// Paints the selected tab and, on the bottom row, merges it into the body.
fn paint_selected_tab(ui: &Ui, rect: Rect, strip: &TabStrip, row_index: usize) {
    theme::vgrad(ui.painter(), rect, Color32::WHITE, Color32::WHITE);
    ui.painter().rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, theme::rgb(0x919b9c)),
        StrokeKind::Inside,
    );
    if row_index != strip.last_row {
        return;
    }
    ui.painter().rect_filled(
        Rect::from_min_max(
            Pos2::new(rect.left() + 1.0, strip.baseline - 1.5),
            Pos2::new(rect.right() - 1.0, strip.baseline + 1.0),
        ),
        0.0,
        Color32::WHITE,
    );
}

/// Paints an inactive tab, brightening it while the pointer is over it.
fn paint_unselected_tab(ui: &Ui, rect: Rect, hovered: bool) {
    let top = if hovered {
        Color32::WHITE
    } else {
        theme::rgb(0xECECE0)
    };
    let bottom = if hovered {
        theme::rgb(0xF3F2EC)
    } else {
        theme::rgb(0xD6D5CB)
    };
    theme::vgrad(ui.painter(), rect, top, bottom);
    ui.painter().rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, theme::rgb(0x919b9c)),
        StrokeKind::Inside,
    );
}

/// The embedded Windows lock-up drawn at the top of the General tab.
const LOGO_KEY: &str = "boot/xp_loading_logo.jpg";

/// Draws the General tab's Windows logo, centred, and returns its bottom edge.
fn paint_logo(ui: &Ui, assets: &mut Assets, panel: Rect, center_x: f32) -> f32 {
    let logo_width = 200.0;
    let logo_height = assets
        .size(ui.ctx(), LOGO_KEY)
        .map(|size| logo_width * size.y / size.x.max(1.0))
        .unwrap_or(110.0);
    let logo = Rect::from_min_size(
        Pos2::new(center_x - logo_width / 2.0, panel.top() + 8.0),
        Vec2::new(logo_width, logo_height),
    );
    assets.image_fit(ui.painter(), LOGO_KEY, logo);
    logo.bottom()
}

/// Draws the product, edition, version and service-pack lines plus copyright.
///
/// # Returns
///
/// The y coordinate below the copyright line.
fn paint_edition_block(ui: &Ui, center_x: f32, mut y: f32) -> f32 {
    for (index, line) in [OS_PRODUCT, OS_EDITION, OS_VERSION, OS_SERVICE_PACK]
        .iter()
        .enumerate()
    {
        let font = if index == 0 {
            fonts::bold(12.0)
        } else {
            FontId::proportional(11.0)
        };
        ui.painter().text(
            Pos2::new(center_x, y),
            Align2::CENTER_TOP,
            *line,
            font,
            Color32::BLACK,
        );
        y += 16.0;
    }
    ui.painter().text(
        Pos2::new(center_x, y),
        Align2::CENTER_TOP,
        OS_COPYRIGHT,
        FontId::proportional(10.0),
        theme::rgb(0x444444),
    );
    y + 18.0
}

/// Draws the "Registered to" caption, the user name and the product name.
///
/// # Returns
///
/// The y coordinate below the last line.
fn paint_registered_to(ui: &Ui, left: f32, mut y: f32, user_name: &str) -> f32 {
    ui.painter().text(
        Pos2::new(left, y),
        Align2::LEFT_TOP,
        "Registered to:",
        fonts::bold(11.0),
        Color32::BLACK,
    );
    y += 16.0;
    ui.painter().text(
        Pos2::new(left + 12.0, y),
        Align2::LEFT_TOP,
        user_name,
        FontId::proportional(11.0),
        Color32::BLACK,
    );
    y += 15.0;
    ui.painter().text(
        Pos2::new(left + 12.0, y),
        Align2::LEFT_TOP,
        "WineXP",
        FontId::proportional(11.0),
        Color32::BLACK,
    );
    y + 22.0
}

/// Draws the detected CPU, RAM and detection source.
///
/// # Returns
///
/// The y coordinate below the summary.
fn paint_computer_summary(ui: &Ui, panel: Rect, left: f32, mut y: f32, info: &SystemInfo) -> f32 {
    ui.painter().text(
        Pos2::new(left, y),
        Align2::LEFT_TOP,
        "Computer:",
        fonts::bold(11.0),
        Color32::BLACK,
    );
    y += 16.0;
    y = wrapped(
        ui,
        left + 12.0,
        y,
        panel.width() - 36.0,
        &info.cpu_line(),
        Color32::BLACK,
    ) + 3.0;

    let ram = info
        .ram_total_gb()
        .map(|gigabytes| format!("{gigabytes:.2} GB of RAM"))
        .unwrap_or_else(|| "Unknown amount of RAM".to_owned());
    ui.painter().text(
        Pos2::new(left + 12.0, y),
        Align2::LEFT_TOP,
        ram,
        FontId::proportional(11.0),
        Color32::BLACK,
    );
    y += 18.0;

    let Some(source) = &info.source else {
        return y;
    };
    ui.painter().text(
        Pos2::new(left, y),
        Align2::LEFT_TOP,
        format!("Hardware detected via {source}"),
        FontId::proportional(10.0),
        theme::rgb(0x666666),
    );
    y
}

/// Draws the Computer Name page's two inert buttons.
fn paint_name_buttons(ui: &mut Ui, left: f32, y: f32) {
    let mut x = left;
    for label in ["Change...", "Network ID"] {
        let width = 96.0;
        let rect = Rect::from_min_size(Pos2::new(x, y), Vec2::new(width, ROW_H));
        button(ui, rect, label, true);
        x += width + 8.0;
    }
}

/// Draws the Hardware page's Devices group and returns the y below it.
fn paint_devices_group(ui: &mut Ui, ctx: &mut AppCtx, panel: Rect) -> f32 {
    let left = panel.left() + 12.0;
    let right = panel.right() - 12.0;
    let wrap_width = panel.width() - 24.0;

    let mut y = group_header(ui, left, panel.top() + 12.0, "Devices", fonts::bold(11.0));
    y = wrapped(ui, left, y + 2.0, wrap_width, DEVICES_TEXT, Color32::BLACK) + 8.0;

    let button_width = (right - left + 8.0) / 3.0 - 8.0;
    let mut x = left;
    for label in [
        "Device Manager...",
        "Driver Signing...",
        "Windows Update...",
    ] {
        let rect = Rect::from_min_size(Pos2::new(x, y), Vec2::new(button_width, ROW_H));
        if button(ui, rect, label, label == "Driver Signing...") {
            ctx.launch.push(devices_launch_target(label).to_owned());
        }
        x += button_width + 8.0;
    }
    y + ROW_H + 20.0
}

/// Maps a Devices-group button caption onto the applet it opens.
fn devices_launch_target(label: &str) -> &'static str {
    if label == "Device Manager..." {
        return "Device Manager";
    }
    "Windows Update"
}

/// Draws the Hardware page's Hardware Profiles group.
fn paint_profiles_group(ui: &mut Ui, panel: Rect, y: f32) {
    let left = panel.left() + 12.0;
    let right = panel.right() - 12.0;
    let wrap_width = panel.width() - 24.0;
    let button_width = (right - left + 8.0) / 3.0 - 8.0;

    group_header(ui, left, y, "Hardware Profiles", fonts::bold(11.0));
    let below = wrapped(
        ui,
        left,
        y + 18.0,
        wrap_width,
        PROFILES_TEXT,
        Color32::BLACK,
    ) + 8.0;
    button(
        ui,
        Rect::from_min_size(Pos2::new(left, below), Vec2::new(button_width, ROW_H)),
        "Hardware Profiles...",
        true,
    );
}

/// Draws the read-only environment-variable window.
///
/// The list is a snapshot of the host environment rather than a Wine
/// environment, and the window says so, because editing it would be a lie.
fn draw_environment_window(ui: &mut Ui, open: &mut bool) {
    egui::Window::new("Environment Variables")
        .open(open)
        .default_size(Vec2::new(500.0, 360.0))
        .show(ui.ctx(), |ui| {
            ui.label("Host environment (read-only). Wine applications inherit these values.");
            egui::ScrollArea::both().show(ui, |ui| {
                let mut variables: Vec<_> = std::env::vars_os().collect();
                variables.sort();
                egui::Grid::new("system-environment")
                    .striped(true)
                    .show(ui, |ui| draw_environment_rows(ui, &variables));
            });
        });
}

/// Fills the environment grid: a header row, then one row per variable.
fn draw_environment_rows(ui: &mut Ui, variables: &[(std::ffi::OsString, std::ffi::OsString)]) {
    ui.strong("Variable");
    ui.strong("Value");
    ui.end_row();
    for (key, value) in variables {
        ui.label(key.to_string_lossy());
        ui.label(value.to_string_lossy());
        ui.end_row();
    }
}

// --- shared drawing helpers --------------------------------------------------

/// Draws the two-tone rule that separates the OS lock-up from the registration.
fn divider(ui: &Ui, panel: Rect, y: f32) {
    ui.painter().line_segment(
        [
            Pos2::new(panel.left() + 12.0, y),
            Pos2::new(panel.right() - 12.0, y),
        ],
        Stroke::new(1.0, theme::rgb(0xc0c0c0)),
    );
    ui.painter().line_segment(
        [
            Pos2::new(panel.left() + 12.0, y + 1.0),
            Pos2::new(panel.right() - 12.0, y + 1.0),
        ],
        Stroke::new(1.0, Color32::WHITE),
    );
}

/// Draws a bold group heading and returns the y coordinate below it.
fn group_header(ui: &Ui, x: f32, y: f32, text: &str, font: FontId) -> f32 {
    ui.painter().text(
        Pos2::new(x, y),
        Align2::LEFT_TOP,
        text,
        font,
        Color32::BLACK,
    );
    y + 17.0
}

/// Draws a caption with its value beneath it (used on Computer Name).
///
/// # Returns
///
/// The y coordinate below the value.
fn group_box(ui: &Ui, x: f32, y: f32, value: &str, caption: &str) -> f32 {
    ui.painter().text(
        Pos2::new(x, y),
        Align2::LEFT_TOP,
        caption,
        FontId::proportional(11.0),
        theme::rgb(0x333333),
    );
    ui.painter().text(
        Pos2::new(x + 12.0, y + 15.0),
        Align2::LEFT_TOP,
        value,
        FontId::proportional(11.0),
        Color32::BLACK,
    );
    y + 32.0
}

/// Draws a wrapped paragraph and returns the y coordinate below it.
fn wrapped(ui: &Ui, x: f32, y: f32, width: f32, text: &str, color: Color32) -> f32 {
    let galley = ui
        .painter()
        .layout(text.to_owned(), FontId::proportional(11.0), color, width);
    let height = galley.size().y;
    ui.painter().galley(Pos2::new(x, y), galley, color);
    y + height
}

/// Draws a themed push button and reports whether it was clicked.
///
/// A disabled button takes a hover-only sense, so it paints its greyed face but
/// never reports a click.
fn button(ui: &mut Ui, rect: Rect, label: &str, disabled: bool) -> bool {
    let response = ui.interact(
        rect,
        Id::new(("sys-btn", label, rect.left() as i32, rect.top() as i32)),
        Sense::click(),
    );
    let hovered = !disabled && response.hovered();
    paint_button_face(ui, rect, hovered, disabled);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        fonts::bold(11.0),
        if disabled {
            Color32::from_gray(150)
        } else {
            Color32::BLACK
        },
    );
    response.clicked() && !disabled
}

/// Paints the bevelled face of a push button.
fn paint_button_face(ui: &Ui, rect: Rect, hovered: bool, disabled: bool) {
    ui.painter().rect_filled(rect, 3.0, theme::rgb(0xefeee7));
    let top = if hovered {
        theme::rgb(0xfdf5e8)
    } else {
        Color32::from_rgb(0xf7, 0xf7, 0xf4)
    };
    let bottom = if hovered {
        theme::rgb(0xf6cf9c)
    } else {
        Color32::from_rgb(0xde, 0xdf, 0xd7)
    };
    theme::vgrad(ui.painter(), rect.shrink(1.0), top, bottom);
    ui.painter().rect_stroke(
        rect,
        3.0,
        Stroke::new(
            1.0,
            if disabled {
                theme::rgb(0x9a9a90)
            } else {
                theme::rgb(0x003c74)
            },
        ),
        StrokeKind::Inside,
    );
}

/// Draws a check box with its label and reports whether it was clicked.
fn checkbox(ui: &mut Ui, pos: Pos2, checked: bool, label: &str) -> bool {
    let box_rect = Rect::from_min_size(Pos2::new(pos.x, pos.y + 1.0), Vec2::splat(13.0));
    let response = ui.interact(
        Rect::from_min_size(
            pos,
            Vec2::new(
                13.0 + 6.0 + measure(ui, label, &FontId::proportional(11.0)),
                16.0,
            ),
        ),
        Id::new(("sys-check", label)),
        Sense::click(),
    );
    ui.painter().rect_filled(box_rect, 0.0, Color32::WHITE);
    ui.painter().rect_stroke(
        box_rect,
        0.0,
        Stroke::new(1.0, theme::rgb(0x7f9db9)),
        StrokeKind::Inside,
    );
    if checked {
        paint_check_mark(ui, box_rect);
    }
    ui.painter().text(
        Pos2::new(box_rect.right() + 6.0, pos.y + 8.0),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(11.0),
        Color32::BLACK,
    );
    response.clicked()
}

/// Draws the tick inside a checked box.
fn paint_check_mark(ui: &Ui, box_rect: Rect) {
    let center = box_rect.center();
    ui.painter().line_segment(
        [
            Pos2::new(center.x - 4.0, center.y),
            Pos2::new(center.x - 1.0, center.y + 3.0),
        ],
        Stroke::new(2.0, theme::rgb(0x1a1a1a)),
    );
    ui.painter().line_segment(
        [
            Pos2::new(center.x - 1.0, center.y + 3.0),
            Pos2::new(center.x + 4.0, center.y - 3.0),
        ],
        Stroke::new(2.0, theme::rgb(0x1a1a1a)),
    );
}

/// Draws a radio button with its label and reports whether it was clicked.
fn radio(ui: &mut Ui, pos: Pos2, selected: bool, label: &str) -> bool {
    let center = Pos2::new(pos.x + 6.5, pos.y + 8.0);
    let response = ui.interact(
        Rect::from_min_size(
            pos,
            Vec2::new(
                13.0 + 6.0 + measure(ui, label, &FontId::proportional(11.0)),
                16.0,
            ),
        ),
        Id::new(("sys-radio", label)),
        Sense::click(),
    );
    ui.painter().circle_filled(center, 6.5, Color32::WHITE);
    ui.painter()
        .circle_stroke(center, 6.5, Stroke::new(1.0, theme::rgb(0x7f9db9)));
    if selected {
        ui.painter()
            .circle_filled(center, 3.0, theme::rgb(0x1a1a1a));
    }
    ui.painter().text(
        Pos2::new(center.x + 10.0, center.y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(11.0),
        Color32::BLACK,
    );
    response.clicked()
}

/// Measures the pixel width of `text` at `font` without wrapping.
fn measure(ui: &Ui, text: &str, font: &FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), font.clone(), Color32::BLACK)
        .size()
        .x
}
