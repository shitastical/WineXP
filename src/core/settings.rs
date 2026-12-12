//! Shared platform data directory for persisted state
//! (`$XDG_DATA_HOME/winxp` or `~/.local/share/winxp`).
//!
//! Settings are the shell's memory between launches: the OOBE flag, the update
//! source, Explorer's folder behaviour, the browser profile, and sound. They are
//! stored as one pretty-printed JSON document so a user can inspect or repair it
//! by hand.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The schema version this build writes. A file from a *newer* WineXP is
/// refused rather than silently mis-read, and is never overwritten — that is
/// what stops a downgrade from eating a newer install's settings.
pub const SCHEMA: u32 = 1;

/// The shell's persisted settings (`settings.json` next to the account store).
#[derive(Clone, Serialize, Deserialize)]
pub struct Settings {
    /// Written by [`SCHEMA`].
    #[serde(default = "default_schema")]
    pub schema: u32,
    /// Set once the OOBE wizard has finished — Reborn XP's `oobepassed`, which
    /// decides between the OOBE wizard and the logon screen at boot.
    #[serde(default)]
    pub oobe_passed: bool,
    /// Where "Windows Update" looks for releases. `https://…` or `file://…`.
    #[serde(default)]
    pub update_source: Option<String>,
    /// The version the shell last started with, so a changed build can show the
    /// "Installing Windows Updates…" scene (Reborn XP's `lastKnownAppVersion`).
    #[serde(default)]
    pub last_version: Option<String>,
    /// Explorer/Folder Options preferences.
    #[serde(default)]
    pub folders: FolderOptions,
    /// Internet Explorer's homepage, history, and zoom.
    #[serde(default)]
    pub browser: BrowserSettings,
    /// Whether WineXP plays the Windows XP system sounds.
    #[serde(default = "default_sound")]
    pub sound: bool,
    /// Set when the file on disk is newer than this build understands.
    #[serde(skip)]
    pub warning: Option<String>,
    /// When set, [`Settings::save`] refuses to write, so a newer schema is safe.
    #[serde(skip)]
    pub read_only: bool,
}

/// Persisted browser preferences (WebKit is the engine; IE is the shell).
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BrowserSettings {
    /// Address bar target when Internet Explorer opens a new window.
    pub homepage: String,
    /// Bookmarked URLs, newest last.
    pub favorites: Vec<String>,
    /// Visited URLs, oldest first.
    pub history: Vec<String>,
    /// Whether page scripts may run in the renderer.
    pub javascript: bool,
    /// Page zoom factor applied by the shell, where 1.0 is 100%.
    pub zoom: f64,
}

impl Default for BrowserSettings {
    /// Google home page, no saved links, scripts on, 100 % zoom.
    fn default() -> Self {
        Self {
            homepage: "https://www.google.com/".to_owned(),
            favorites: Vec::new(),
            history: Vec::new(),
            javascript: true,
            zoom: 1.0,
        }
    }
}

/// Explorer preferences shared with the Folder Options applet.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FolderOptions {
    /// Show dotfiles and files marked hidden by the host.
    pub show_hidden: bool,
    /// Hide known extensions (`report.txt` shown as `report`).
    pub hide_extensions: bool,
    /// Open items with a single click instead of a double click.
    pub single_click: bool,
    /// Show the XP task pane on the left of Explorer windows.
    pub show_tasks: bool,
    /// Show the full path in the title bar instead of the folder name.
    pub full_path_title: bool,
}

impl Default for FolderOptions {
    /// XP's folder defaults: extensions hidden, task pane shown, double-click.
    fn default() -> Self {
        Self {
            show_hidden: false,
            hide_extensions: true,
            single_click: false,
            show_tasks: true,
            full_path_title: false,
        }
    }
}

/// The schema value written when a file predates the field.
fn default_schema() -> u32 {
    SCHEMA
}

/// Sound is on by default, matching a fresh XP installation.
fn default_sound() -> bool {
    true
}

impl Default for Settings {
    /// First-run settings: OOBE pending, stock folder/browser/sound values.
    fn default() -> Self {
        Self {
            schema: SCHEMA,
            oobe_passed: false,
            update_source: None,
            last_version: None,
            folders: FolderOptions::default(),
            browser: BrowserSettings::default(),
            sound: true,
            warning: None,
            read_only: false,
        }
    }
}

impl Settings {
    /// Loads the settings, guarding the schema version.
    ///
    /// Exists so a corrupt or newer file degrades into defaults with a visible
    /// [`Settings::warning`] instead of failing the shell's startup. A file from
    /// a newer build is additionally marked read-only so it is never overwritten.
    ///
    /// # Returns
    ///
    /// Always a usable value. Missing files yield [`Settings::default`].
    pub fn load() -> Self {
        let Ok(text) = std::fs::read_to_string(path()) else {
            return Self::default();
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
            return Self::with_warning("settings.json is not valid JSON; defaults are in use");
        };

        let found = value
            .get("schema")
            .and_then(|schema| schema.as_u64())
            .unwrap_or(0) as u32;
        if found > SCHEMA {
            return Self::from_newer_schema(found);
        }

        let mut settings: Self = serde_json::from_value(value).unwrap_or_default();
        settings.schema = SCHEMA;
        settings
    }

    /// Builds defaults carrying a warning the shell can show in a dialog.
    fn with_warning(message: &str) -> Self {
        Self {
            warning: Some(message.to_owned()),
            ..Self::default()
        }
    }

    /// Defaults that refuse to save, because the on-disk file is newer.
    fn from_newer_schema(found: u32) -> Self {
        Self {
            warning: Some(format!(
                "settings.json was written by a newer WineXP (schema {found}, this build knows \
                 {SCHEMA}); the file is left untouched and defaults are in use"
            )),
            read_only: true,
            ..Self::default()
        }
    }

    /// Writes the settings, unless the file belongs to a newer build.
    ///
    /// # Side effects
    ///
    /// Writes `settings.json`. A failure is reported on stderr instead of being
    /// hidden; callers that must surface it in the UI use
    /// [`Settings::try_save`].
    pub fn save(&self) {
        if let Err(error) = self.try_save() {
            eprintln!("WineXP: could not save settings: {error}");
        }
    }

    /// Persist atomically and report failure to dialogs instead of pretending
    /// Apply succeeded on a read-only/full filesystem.
    ///
    /// # Returns
    ///
    /// `Ok(())` once the renamed file is in place; the original file is left
    /// intact if any step fails.
    ///
    /// # Side effects
    ///
    /// Creates the data directory and writes then renames a temporary file.
    pub fn try_save(&self) -> std::io::Result<()> {
        if self.read_only {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "Settings belong to a newer WineXP and are read-only.",
            ));
        }

        std::fs::create_dir_all(data_dir())?;
        let temporary = temporary_path();
        let result = self.write_atomically(&temporary);
        if result.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        result
    }

    /// Writes to `temporary`, flushes it, then renames over the live file.
    fn write_atomically(&self, temporary: &Path) -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(temporary)?;
        file.write_all(&serde_json::to_vec_pretty(self)?)?;
        file.sync_all()?;
        std::fs::rename(temporary, path())
    }
}

/// The per-user application data directory.
pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("winxp")
}

/// The live settings file.
fn path() -> PathBuf {
    data_dir().join("settings.json")
}

/// A unique scratch name so two launches cannot collide on the temp file.
fn temporary_path() -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    data_dir().join(format!("settings-{}-{stamp}.tmp", std::process::id()))
}
