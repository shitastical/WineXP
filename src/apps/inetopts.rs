//! Internet Options — functional preferences for the WebKit-backed IE shell.
//!
//! This dialog is the only place that edits [`BrowserSettings`]. It writes
//! through [`Settings::try_save`], and the open browser picks the change up on
//! its next one-second preference poll, so the two never disagree about what
//! is on disk.
//!
//! The tabs mirror the XP applet. Only General and Advanced change anything:
//! the rest state plainly what this port does instead of pretending to offer
//! controls it does not implement.

use crate::apps::{place, AppCtx, XpApp};
use crate::core::settings::{BrowserSettings, Settings};
use egui::{Rect, Vec2};

/// The seven tab captions, in XP's order.
///
/// Shared by the tab strip and by the keyboard handler so the wrap-around tab
/// count cannot drift from the labels actually drawn.
const TABS: [&str; 7] = [
    "General",
    "Security",
    "Privacy",
    "Content",
    "Connections",
    "Programs",
    "Advanced",
];

/// Internet Options: an editable copy of the browser preferences.
///
/// # Invariants
///
/// * `original` mirrors what is on disk; `Apply` is enabled only while
///   `options` differs from it, and a successful save copies `options` across.
/// * `message` is the last user-facing outcome. A non-empty message after `OK`
///   keeps the dialog open so a failed save stays readable.
pub struct InternetOptions {
    /// Index of the selected tab.
    tab: usize,
    /// The edited copy of the browser preferences.
    options: BrowserSettings,
    /// The on-disk values the edits are compared against.
    original: BrowserSettings,
    /// Last outcome shown under the tab body; empty means nothing to report.
    message: String,
}

impl Default for InternetOptions {
    /// Loads the current preferences and keeps an untouched copy for `Apply`.
    fn default() -> Self {
        let options = Settings::load().browser;
        Self {
            tab: 0,
            original: options.clone(),
            options,
            message: String::new(),
        }
    }
}

impl InternetOptions {
    /// Writes the edited values back, leaving bookmarks and history alone.
    ///
    /// # Side effects
    ///
    /// Rewrites the settings file. A read-only install or a failed write leaves
    /// `original` untouched and reports the reason in [`Self::message`], so the
    /// dialog can stay open.
    fn apply(&mut self) {
        let mut settings = Settings::load();
        if settings.read_only {
            self.message = "Settings belong to a newer WineXP and cannot be changed.".to_owned();
            return;
        }
        // Preserve favorites/history added by an open browser since this dialog opened.
        settings.browser.homepage = self.options.homepage.clone();
        settings.browser.javascript = self.options.javascript;
        settings.browser.zoom = self.options.zoom;
        if let Err(error) = settings.try_save() {
            self.message = format!("Windows could not save Internet settings. {error}");
            return;
        }
        self.original = self.options.clone();
        self.message.clear();
    }

    /// Handles Escape and the tab-navigation keys.
    ///
    /// # Returns
    ///
    /// `true` when Escape closed the dialog, so the caller stops drawing.
    fn handle_keys(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) -> bool {
        let escape = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if ctx.focused && escape {
            ctx.request_close();
            return true;
        }
        if ctx.focused {
            crate::ui::theme::dialog_tab_navigation(ui, &mut self.tab, TABS.len());
        }
        false
    }

    /// Paints the tab strip, the selected tab's body, and any message.
    fn draw_body(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx, area: Rect) {
        place(ui, tab_body_rect(area), |ui| {
            crate::ui::theme::dialog_style(ui);
            crate::ui::theme::dialog_tabs(ui, &TABS, &mut self.tab);
            self.draw_selected_tab(ui, ctx);
            if !self.message.is_empty() {
                ui.label(&self.message);
            }
        });
    }

    /// Dispatches to the painter for the selected tab.
    fn draw_selected_tab(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        match self.tab {
            0 => self.draw_general_tab(ui),
            1 => draw_security_tab(ui),
            2 => draw_privacy_tab(ui),
            3 => draw_content_tab(ui),
            4 => draw_connections_tab(ui, &mut self.message),
            5 => draw_programs_tab(ui, ctx),
            _ => self.draw_advanced_tab(ui),
        }
    }

    /// The General tab: home page and the history store.
    fn draw_general_tab(&mut self, ui: &mut egui::Ui) {
        ui.group(|ui| self.draw_home_page_group(ui));
        ui.add_space(12.0);
        ui.group(|ui| self.draw_history_group(ui));
    }

    /// The "Home page" group: address field and the two preset buttons.
    fn draw_home_page_group(&mut self, ui: &mut egui::Ui) {
        ui.strong("Home page");
        ui.label("You can change which page to use for your home page.");
        ui.horizontal(|ui| {
            ui.label("Address:");
            ui.text_edit_singleline(&mut self.options.homepage);
        });
        ui.horizontal(|ui| {
            if ui.button("Use Default").clicked() {
                self.options.homepage = BrowserSettings::default().homepage;
            }
            if ui.button("Use Blank").clicked() {
                self.options.homepage = "about:blank".to_owned();
            }
        });
    }

    /// The "History" group: says where the list lives and offers to clear it.
    fn draw_history_group(&mut self, ui: &mut egui::Ui) {
        ui.strong("History");
        ui.label("History is stored by WineXP, separate from Wine's Internet Explorer.");
        if ui.button("Clear History").clicked() {
            self.clear_history();
        }
    }

    /// Empties the persisted browsing history and reports the outcome.
    ///
    /// # Side effects
    ///
    /// Rewrites the settings file. The in-memory copy is only cleared once the
    /// write succeeded, so a failed save does not look like it worked.
    fn clear_history(&mut self) {
        let mut settings = Settings::load();
        settings.browser.history.clear();
        match settings.try_save() {
            Ok(()) => {
                self.options.history.clear();
                self.message = "Browsing history cleared.".to_owned();
            }
            Err(error) => {
                self.message = format!("Windows could not clear browsing history. {error}");
            }
        }
    }

    /// The Advanced tab: the two settings the WebKit helper understands.
    fn draw_advanced_tab(&mut self, ui: &mut egui::Ui) {
        ui.strong("Browsing");
        ui.checkbox(&mut self.options.javascript, "Enable JavaScript");
        ui.horizontal(|ui| {
            ui.label("Page zoom:");
            ui.add(egui::Slider::new(&mut self.options.zoom, 0.5..=2.0).step_by(0.1));
        });
        if ui.button("Restore Defaults").clicked() {
            self.options.javascript = true;
            self.options.zoom = 1.0;
        }
    }

    /// Paints the OK / Cancel / Apply row along the bottom edge.
    fn draw_buttons(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx, area: Rect) {
        place(ui, button_row_rect(area), |ui| {
            crate::ui::theme::dialog_style(ui);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.draw_button_row(ui, ctx);
            });
        });
    }

    /// Draws Apply, Cancel, and OK in right-to-left layout order.
    ///
    /// `OK` closes only when the save left no message behind; otherwise the
    /// dialog stays up with the failure visible.
    fn draw_button_row(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        let apply_enabled = self.options != self.original;
        if crate::ui::theme::dialog_button(ui, "Apply", apply_enabled).clicked() {
            self.apply();
        }
        if crate::ui::theme::dialog_button(ui, "Cancel", true).clicked() {
            ctx.request_close();
        }
        if crate::ui::theme::dialog_button(ui, "OK", true).clicked() {
            self.apply();
            if self.message.is_empty() {
                ctx.request_close();
            }
        }
    }
}

impl XpApp for InternetOptions {
    /// Runs the dialog: keys, background, tab body, then the button row.
    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        if self.handle_keys(ui, ctx) {
            return;
        }
        let area = ctx.content_rect;
        ui.painter()
            .rect_filled(area, 0.0, crate::ui::theme::rgb(0xece9d8));
        self.draw_body(ui, ctx, area);
        self.draw_buttons(ui, ctx, area);
    }
}

/// The rectangle holding the tab strip and the selected tab's body.
fn tab_body_rect(area: Rect) -> Rect {
    Rect::from_min_max(area.min + Vec2::splat(8.0), area.max - Vec2::new(8.0, 42.0))
}

/// The rectangle holding the OK / Cancel / Apply row.
fn button_row_rect(area: Rect) -> Rect {
    Rect::from_min_max(
        egui::pos2(area.left() + 8.0, area.bottom() - 32.0),
        area.max - Vec2::splat(8.0),
    )
}

/// The Security tab: states how trust and downloads actually work here.
fn draw_security_tab(ui: &mut egui::Ui) {
    ui.heading("Security");
    ui.label("WebKit validates HTTPS using the Linux trust store. XP security-zone emulation is not implemented.");
    ui.label("Downloaded programs run in your Wine prefix and have your Linux user permissions. Wine is not a sandbox.");
}

/// The Privacy tab: states that WebKit owns the profile data.
fn draw_privacy_tab(ui: &mut egui::Ui) {
    ui.heading("Privacy");
    ui.label("Private profile data currently lives in WebKit's default user data directories. Per-browser cookie/privacy controls are not implemented yet.");
}

/// The Content tab: points at Advanced and the system certificate store.
fn draw_content_tab(ui: &mut egui::Ui) {
    ui.heading("Content");
    ui.label("JavaScript and page zoom can be configured under Advanced. Certificates are managed by the Linux trust store.");
}

/// The Connections tab: explains that the host network is used, and opens
/// Wine's own settings for Wine applications.
fn draw_connections_tab(ui: &mut egui::Ui, message: &mut String) {
    ui.heading("Connections");
    ui.label("This browser uses your Linux network and system proxy configuration.");
    if ui.button("Wine Internet Settings...").clicked() {
        *message = match crate::platform::wine::run_command("control.exe inetcpl.cpl") {
            Ok(()) => "Opened Wine's Internet settings (for Wine applications).".to_owned(),
            Err(error) => error.to_string(),
        };
    }
}

/// The Programs tab: shortcuts to the two applets that own associations.
fn draw_programs_tab(ui: &mut egui::Ui, ctx: &mut AppCtx) {
    ui.heading("Programs");
    ui.label("Downloaded files are opened through Wine's real file associations.");
    if ui.button("Wine Configuration...").clicked() {
        ctx.launch.push("Wine Configuration".to_owned());
    }
    if ui.button("Add or Remove Programs...").clicked() {
        ctx.launch.push("Add or Remove Programs".to_owned());
    }
}
