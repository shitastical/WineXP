//! Folder Options — General / View / File Types, shared with native Explorer.
//!
//! The three tabs edit [`FolderOptions`], the same struct Explorer reads when it
//! decides whether to show hidden files, hide known extensions, or print the
//! full path in a window caption. Keeping the dialog and the browser view on one
//! struct is why a change here takes effect in already-open Explorer windows.

use crate::apps::{place, AppCtx, XpApp};
use crate::core::settings::{FolderOptions, Settings};
use egui::{Rect, Vec2};

/// Folder Options: an editable copy of the folder preferences.
///
/// # Invariants
///
/// * `original` mirrors what is on disk; `Apply` is enabled only while
///   `options` differs from it, and a successful save copies `options` across.
/// * `error` is the last failure text; a non-empty value keeps `OK` from
///   closing the dialog so the user can read it.
pub struct FolderOptionsApp {
    /// Index of the selected tab.
    tab: usize,
    /// The edited copy of the folder preferences.
    options: FolderOptions,
    /// The on-disk values the edits are compared against.
    original: FolderOptions,
    /// Last failure shown above the buttons; empty means none.
    error: String,
}

impl Default for FolderOptionsApp {
    /// Loads the current preferences and keeps an untouched copy for `Apply`.
    fn default() -> Self {
        let options = Settings::load().folders;
        Self {
            tab: 0,
            original: options.clone(),
            options,
            error: String::new(),
        }
    }
}

impl FolderOptionsApp {
    /// Writes the edited values back to the settings file.
    ///
    /// # Side effects
    ///
    /// Rewrites the settings document. A read-only install or a failed write
    /// leaves `original` untouched and reports why in [`Self::error`].
    fn apply(&mut self) {
        let mut settings = Settings::load();
        if settings.read_only {
            self.error = settings
                .warning
                .unwrap_or_else(|| "Settings are read-only.".to_owned());
            return;
        }
        settings.folders = self.options.clone();
        if let Err(error) = settings.try_save() {
            self.error = format!("Windows could not save these folder settings. {error}");
            return;
        }
        self.error.clear();
        self.original = self.options.clone();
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
            crate::ui::theme::dialog_tab_navigation(ui, &mut self.tab, 3);
        }
        false
    }

    /// Paints the tab strip, the selected tab's body, and any failure text.
    fn draw_body(&mut self, ui: &mut egui::Ui, area: Rect) {
        let body = Rect::from_min_max(area.min + Vec2::splat(8.0), area.max - Vec2::new(8.0, 42.0));
        place(ui, body, |ui| {
            crate::ui::theme::dialog_style(ui);
            crate::ui::theme::dialog_tabs(ui, &["General", "View", "File Types"], &mut self.tab);
            self.draw_selected_tab(ui);
            if !self.error.is_empty() {
                ui.colored_label(egui::Color32::DARK_RED, &self.error);
            }
        });
    }

    /// Dispatches to the painter for the selected tab.
    fn draw_selected_tab(&mut self, ui: &mut egui::Ui) {
        match self.tab {
            0 => self.draw_general_tab(ui),
            1 => self.draw_view_tab(ui),
            _ => self.draw_file_types_tab(ui),
        }
    }

    /// The General tab: task-pane style and click behaviour.
    fn draw_general_tab(&mut self, ui: &mut egui::Ui) {
        ui.group(|ui| self.draw_tasks_group(ui));
        ui.add_space(12.0);
        ui.group(|ui| self.draw_click_group(ui));
        ui.add_space(12.0);
        self.draw_restore_button(ui);
    }

    /// The "Tasks" group: common tasks versus classic folders.
    fn draw_tasks_group(&mut self, ui: &mut egui::Ui) {
        ui.strong("Tasks");
        ui.radio_value(
            &mut self.options.show_tasks,
            true,
            "Show common tasks in folders",
        );
        ui.radio_value(
            &mut self.options.show_tasks,
            false,
            "Use Windows classic folders",
        );
    }

    /// The "Click items as follows" group: single or double click.
    fn draw_click_group(&mut self, ui: &mut egui::Ui) {
        ui.strong("Click items as follows");
        ui.radio_value(
            &mut self.options.single_click,
            true,
            "Single-click to open an item (point to select)",
        );
        ui.radio_value(
            &mut self.options.single_click,
            false,
            "Double-click to open an item (single-click to select)",
        );
    }

    /// The View tab: hidden files, known extensions, and the caption rule.
    fn draw_view_tab(&mut self, ui: &mut egui::Ui) {
        ui.strong("Advanced settings:");
        ui.group(|ui| self.draw_hidden_group(ui));
        ui.add_space(8.0);
        ui.label("These preferences apply to WineXP Explorer windows.");
        self.draw_restore_button(ui);
    }

    /// The hidden-files and caption rules from the View tab.
    fn draw_hidden_group(&mut self, ui: &mut egui::Ui) {
        ui.label("Hidden files and folders");
        ui.radio_value(
            &mut self.options.show_hidden,
            false,
            "Do not show hidden files and folders",
        );
        ui.radio_value(
            &mut self.options.show_hidden,
            true,
            "Show hidden files and folders",
        );
        ui.checkbox(
            &mut self.options.hide_extensions,
            "Hide extensions for known file types",
        );
        ui.checkbox(
            &mut self.options.full_path_title,
            "Display the full path in the title bar",
        );
    }

    /// The File Types tab: a read-only table of the registered extensions.
    fn draw_file_types_tab(&mut self, ui: &mut egui::Ui) {
        ui.strong("Registered file types");
        draw_file_type_table(ui);
        ui.separator();
        ui.label("Documents open using the associations in your Wine prefix.");
        if ui.button("Manage Wine associations...").clicked() {
            self.open_winecfg();
        }
    }

    /// Opens Wine's own configuration, reporting a spawn failure.
    fn open_winecfg(&mut self) {
        if let Err(error) = crate::platform::wine::run_command("winecfg") {
            self.error = error.to_string();
        }
    }

    /// The "Restore Defaults" button shared by two tabs.
    fn draw_restore_button(&mut self, ui: &mut egui::Ui) {
        if ui.button("Restore Defaults").clicked() {
            self.options = FolderOptions::default();
        }
    }

    /// Paints the OK / Cancel / Apply row along the bottom edge.
    fn draw_buttons(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx, area: Rect) {
        let footer = Rect::from_min_max(
            egui::pos2(area.left() + 8.0, area.bottom() - 32.0),
            area.max - Vec2::splat(8.0),
        );
        place(ui, footer, |ui| {
            crate::ui::theme::dialog_style(ui);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.draw_button_row(ui, ctx);
            });
        });
    }

    /// Draws Apply, Cancel, and OK in right-to-left layout order.
    ///
    /// `OK` closes only when the save left no error behind; otherwise the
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
            if self.error.is_empty() {
                ctx.request_close();
            }
        }
    }
}

impl XpApp for FolderOptionsApp {
    /// Runs the dialog: keys, background, tab body, then the button row.
    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        if self.handle_keys(ui, ctx) {
            return;
        }
        let area = ctx.content_rect;
        ui.painter()
            .rect_filled(area, 0.0, crate::ui::theme::rgb(0xece9d8));
        self.draw_body(ui, area);
        self.draw_buttons(ui, ctx, area);
    }
}

/// The read-only extension table shown by the File Types tab.
///
/// The pairs are the associations this port actually resolves, not the full
/// registry: anything else opens through Wine's own mapping.
fn draw_file_type_table(ui: &mut egui::Ui) {
    egui::Grid::new("file-type-list")
        .striped(true)
        .show(ui, |ui| {
            for (extension, description) in [
                ("EXE", "Application"),
                ("COM", "MS-DOS Application"),
                ("BAT", "MS-DOS Batch File"),
                ("TXT", "Text Document"),
                ("PNG", "PNG Image"),
                ("JPG", "JPEG Image"),
                ("BMP", "Bitmap Image"),
                ("RTF", "Rich Text Format"),
            ] {
                ui.label(extension);
                ui.label(description);
                ui.end_row();
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Escape closes only the copy of the dialog that owns focus.
    #[test]
    fn escape_only_cancels_the_focused_dialog() {
        for focused in [false, true] {
            let context = egui::Context::default();
            let mut app = FolderOptionsApp::default();
            let mut assets = crate::ui::assets::Assets::default();
            let mut accounts = crate::core::accounts::Accounts::default();
            let vfs = crate::platform::vfs::Vfs::default();
            let rect = Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(420.0, 440.0));
            let mut actx = AppCtx {
                assets: &mut assets,
                accounts: &mut accounts,
                vfs: &vfs,
                user_name: "Test".to_owned(),
                content_rect: rect,
                focused,
                now: chrono::Local::now(),
                close: false,
                launch: Vec::new(),
            };
            let input = egui::RawInput {
                screen_rect: Some(rect),
                events: vec![egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            };
            let mut output = context.run_ui(input, |ui| app.ui(ui, &mut actx));
            output.textures_delta.clear();
            assert_eq!(actx.close, focused);
        }
    }
}
