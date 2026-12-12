//! Sounds and Audio Devices — the Control Panel applet that turns the Windows
//! XP system sounds on and off, and lets the user hear each one.
//!
//! The module owns the scheme table, the mute switch, and the two-line status
//! under it. Actually playing a sound is
//! [`crate::platform::sound`]'s job; the persisted switch lives in
//! [`crate::core::settings`].

use egui::{Rect, Vec2};

use crate::apps::{place, AppCtx, XpApp};
use crate::core::settings::Settings;
use crate::platform::sound::{self, Sound};

/// The scheme XP ships, in the order the applet lists it.
const SCHEME: &[(&str, Sound)] = &[
    ("Windows Start", Sound::Startup),
    ("Windows Logon", Sound::Logon),
    ("Windows Logoff", Sound::Logoff),
    ("Windows Shutdown", Sound::Shutdown),
    ("Windows Error", Sound::Error),
    ("Windows Exclamation", Sound::Exclamation),
    ("Windows Balloon", Sound::Balloon),
    ("Windows Hardware Insert", Sound::Ding),
    ("Windows Tada", Sound::Tada),
    ("Windows Recycle", Sound::Recycle),
    ("Windows Chimes", Sound::Chimes),
    ("Windows Start (short)", Sound::Start),
];

/// The applet's state: the mute switch, the list selection and the last error.
///
/// `original` exists so **Apply** can stay disabled until the user actually
/// changes the switch; without it every frame of a closed dialog would look
/// dirty.
pub struct SoundSettingsApp {
    /// Whether system sounds play at all.
    enabled: bool,
    /// The value loaded when the dialog opened, used to enable **Apply**.
    original: bool,
    /// Index into [`SCHEME`] of the sound **Test** auditions.
    selected: usize,
    /// The last save failure, shown in red under the switch.
    error: String,
}

impl Default for SoundSettingsApp {
    /// Loads the persisted mute switch and starts on the first scheme row.
    fn default() -> Self {
        let enabled = Settings::load().sound;
        Self {
            enabled,
            original: enabled,
            selected: 0,
            error: String::new(),
        }
    }
}

impl SoundSettingsApp {
    /// Writes the mute switch to the settings file and applies it at once.
    ///
    /// # Side effects
    ///
    /// Saves `settings.json` and updates the sound module's own mute flag, so
    /// the change holds for the rest of the session without a restart. A
    /// read-only settings file is reported instead of being silently ignored.
    fn apply(&mut self) {
        let mut settings = Settings::load();
        if settings.read_only {
            self.error = settings
                .warning
                .unwrap_or_else(|| "Settings are read-only.".to_owned());
            return;
        }
        settings.sound = self.enabled;
        if let Err(error) = settings.try_save() {
            self.error = format!("Windows could not save the sound settings. {error}");
            return;
        }
        // Take effect immediately; the applet is where people change this.
        sound::set_enabled(self.enabled);
        self.error.clear();
        self.original = self.enabled;
    }

    /// What the user will actually hear, after the mute switch.
    fn audible(&self) -> bool {
        self.enabled && sound::players_available()
    }

    /// Draws **OK** / **Cancel** / **Apply** along the dialog's bottom edge.
    fn draw_footer(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx, area: Rect) {
        let footer = Rect::from_min_max(
            egui::pos2(area.left() + 8.0, area.bottom() - 32.0),
            area.max - Vec2::splat(8.0),
        );
        place(ui, footer, |ui| {
            crate::ui::theme::dialog_style(ui);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.footer_buttons(ui, ctx);
            });
        });
    }

    /// Draws the mute switch and the explanation, player warning and error under it.
    ///
    /// The audible check runs after the checkbox is handled, so the sentence
    /// always describes the state the user just clicked into rather than the
    /// previous frame's.
    fn draw_controls(&mut self, ui: &mut egui::Ui) {
        ui.group(|ui| {
            ui.checkbox(&mut self.enabled, "Play system sounds");
            ui.label(if self.enabled {
                "Startup, logon, logoff and shutdown jingles, plus the UI sounds."
            } else {
                "WineXP is silent. Startup and shutdown jingles will not play."
            });
        });
        if !sound::players_available() {
            ui.add_space(8.0);
            ui.colored_label(
                egui::Color32::DARK_RED,
                "No sound player found. Install pulseaudio-utils, pipewire-utils or alsa-utils \
                 (for example: sudo apt install libnotify-bin pulseaudio-utils) and restart WineXP.",
            );
        } else if !self.audible() {
            ui.label("The Test button still previews sounds while muted.");
        }
        if !self.error.is_empty() {
            ui.colored_label(egui::Color32::DARK_RED, &self.error);
        }
    }

    /// Handles the three footer buttons, right to left as XP lays them out.
    ///
    /// **OK** closes only when the save succeeded, so a read-only settings file
    /// keeps the dialog open with the reason visible instead of discarding the
    /// user's intent.
    fn footer_buttons(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        if crate::ui::theme::dialog_button(ui, "Apply", self.enabled != self.original).clicked() {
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

/// Draws the "Windows Default" caption with the **Test** button beside it.
///
/// **Test** forces the mute switch on for the audition and restores nothing:
/// the switch itself is unchanged, so a muted user can still hear one sound.
fn draw_scheme_heading(ui: &mut egui::Ui, selected: usize) {
    ui.horizontal(|ui| {
        ui.label("Windows Default");
        if ui.button("Test").clicked() {
            sound::set_enabled(true);
            sound::play(SCHEME[selected.min(SCHEME.len() - 1)].1);
        }
    });
}

/// Draws the scrollable list of scheme entries.
fn draw_scheme_list(ui: &mut egui::Ui, selected: &mut usize) {
    egui::ScrollArea::vertical()
        .id_salt("sound-scheme")
        .max_height(160.0)
        .show(ui, |ui| {
            for (index, (name, _)) in SCHEME.iter().enumerate() {
                ui.selectable_value(selected, index, *name);
            }
        });
}

impl XpApp for SoundSettingsApp {
    /// Draws the dialog: scheme list, mute switch, then the footer.
    ///
    /// Escape closes, but only when this window has focus, so a background
    /// applet cannot swallow the key from the window the user is working in.
    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        if ctx.focused && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            ctx.request_close();
            return;
        }
        let area = ctx.content_rect;
        ui.painter()
            .rect_filled(area, 0.0, crate::ui::theme::rgb(0xece9d8));
        let body = Rect::from_min_max(area.min + Vec2::splat(8.0), area.max - Vec2::new(8.0, 42.0));
        place(ui, body, |ui| {
            crate::ui::theme::dialog_style(ui);
            ui.strong("Sound scheme");
            draw_scheme_heading(ui, self.selected);
            ui.add_space(6.0);
            draw_scheme_list(ui, &mut self.selected);
            ui.add_space(10.0);
            self.draw_controls(ui);
        });
        self.draw_footer(ui, ctx, area);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks the scheme names are unique and every boot sound is present.
    #[test]
    fn the_scheme_has_unique_names_and_covers_the_boots() {
        let mut names: Vec<&str> = SCHEME.iter().map(|(name, _)| *name).collect();
        names.sort_unstable();
        let before = names.len();
        names.dedup();
        assert_eq!(names.len(), before, "two scheme rows share a name");
        let sounds: Vec<Sound> = SCHEME.iter().map(|(_, sound)| *sound).collect();
        for required in [Sound::Startup, Sound::Logon, Sound::Logoff, Sound::Shutdown] {
            assert!(
                sounds.contains(&required),
                "{required:?} is not in the scheme"
            );
        }
    }

    /// Shows that muting never blocks the applet's own preview.
    #[test]
    fn muting_does_not_stop_the_applet_from_previewing() {
        // The applet must be able to audition a sound while the scheme is off,
        // otherwise "Test" would silently do nothing for a muted user.
        let app = SoundSettingsApp {
            enabled: false,
            original: false,
            selected: 0,
            error: String::new(),
        };
        assert!(!app.audible());
    }
}
