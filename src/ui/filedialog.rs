//! The shared Windows XP Open and Save As dialogs.
//!
//! Windows XP shows the same dialog for every application that opens or
//! saves a file: a "Look in" address bar, a list of the folder's contents in
//! four columns, a "File name" box, a "Files of type" filter and the Open /
//! Cancel pair. Notepad, Paint, WordPad, Explorer's "Open With" and Add or
//! Remove Programs' installer chooser all use it, so it lives here rather
//! than being drawn five times.
//!
//! The dialog works on the Wine prefix, through [`crate::platform::vfs`], so
//! the files it lists are the real ones and the path it hands back is a real
//! Windows path.

use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Vec2};

use crate::apps::AppCtx;
use crate::platform::vfs::{self, Vfs};
use crate::ui::theme;

/// The dialog face colour (`#ECE9D8`, the XP dialog background).
const FACE: Color32 = theme::rgb(0xece9d8);

/// The list view's border colour (`#7F9DB9` in the source markup).
const BORDER: Color32 = theme::rgb(0x7f9db9);

/// The width of the dialog, as Windows sizes it.
const WIDTH: f32 = 460.0;

/// The height of the dialog.
const HEIGHT: f32 = 340.0;

/// What the dialog is being used for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Choosing a file to open.
    Open,
    /// Choosing where to save a file.
    Save,
}

/// A file type filter, as the "Files of type" list shows them.
#[derive(Clone, Copy, Debug)]
pub struct FileType {
    /// The label shown in the list.
    pub label: &'static str,
    /// The extensions the filter accepts, without the dot.
    pub extensions: &'static [&'static str],
}

impl FileType {
    /// Whether a file name matches this filter.
    ///
    /// A filter with no extensions matches everything, which is how XP's
    /// "All Files" entry behaves.
    pub fn accepts(&self, name: &str) -> bool {
        if self.extensions.is_empty() {
            return true;
        }
        let extension = name
            .rsplit_once('.')
            .map(|(_, extension)| extension.to_ascii_lowercase())
            .unwrap_or_default();
        self.extensions.iter().any(|allowed| *allowed == extension)
    }
}

/// The filter list XP shows for "All Files".
pub const ALL_FILES: FileType = FileType {
    label: "All Files (*.*)",
    extensions: &[],
};

/// The filter for Windows programs.
pub const EXECUTABLES: FileType = FileType {
    label: "Windows Executable (*.exe)",
    extensions: &["exe", "com", "bat", "cmd", "msi"],
};

/// The filter for text documents.
pub const TEXT_FILES: FileType = FileType {
    label: "Text Documents (*.txt)",
    extensions: &["txt", "log", "ini", "inf"],
};

/// The filter for every kind of image XP knows.
pub const IMAGE_FILES: FileType = FileType {
    label: "All Picture Files",
    extensions: &["png", "jpg", "jpeg", "bmp", "gif", "ico", "tif", "tiff"],
};

/// The filters offered by the dialog, in the order XP lists them.
pub const FILTERS: &[FileType] = &[
    ALL_FILES,
    EXECUTABLES,
    TEXT_FILES,
    IMAGE_FILES,
    FileType {
        label: "Rich Text Format (*.rtf)",
        extensions: &["rtf", "rtfd"],
    },
    FileType {
        label: "HTML Document (*.htm;*.html)",
        extensions: &["htm", "html"],
    },
];

/// What the user chose.
#[derive(Clone, Debug)]
pub struct Choice {
    /// The chosen path, in XP form.
    pub path: String,
    /// True when the user asked to save over a file that already exists.
    ///
    /// The caller asks the user to confirm before overwriting, the way XP
    /// does, so the dialog only reports the intent.
    pub overwrite: bool,
}

/// The state of one open file dialog.
pub struct FileDialog {
    /// What the dialog is for.
    pub mode: Mode,
    /// The folder being listed, in XP path form.
    pub directory: String,
    /// The text in the "File name" box.
    pub file_name: String,
    /// The index of the selected filter in [`FILTERS`].
    pub filter: usize,
    /// The file the user selected in the list, if any.
    selected: Option<String>,
    /// The path the dialog is about to open or save, once confirmed.
    pub result: Option<Choice>,
    /// Whether the dialog is waiting for the user to confirm an overwrite.
    confirm_overwrite: bool,
    /// The message shown in the status strip.
    status: String,
}

impl FileDialog {
    /// A dialog that opens a file, starting in `directory`.
    pub fn open(directory: &str) -> Self {
        Self::new(Mode::Open, directory)
    }

    /// A dialog that saves a file, starting in `directory`.
    pub fn save(directory: &str, file_name: &str) -> Self {
        let mut dialog = Self::new(Mode::Save, directory);
        dialog.file_name = file_name.to_owned();
        dialog
    }

    /// Creates a dialog for either mode.
    fn new(mode: Mode, directory: &str) -> Self {
        Self {
            mode,
            directory: vfs::normalize_path(directory),
            file_name: String::new(),
            filter: 0,
            selected: None,
            result: None,
            confirm_overwrite: false,
            status: String::new(),
        }
    }

    /// The filter currently chosen.
    fn chosen_filter(&self) -> &'static FileType {
        FILTERS.get(self.filter).unwrap_or(&ALL_FILES)
    }

    /// The path the dialog would act on right now.
    ///
    /// A name typed into the "File name" box wins over the list selection,
    /// exactly as it does in XP.
    fn candidate(&self) -> Option<String> {
        let typed = self.file_name.trim();
        if !typed.is_empty() {
            let path = if vfs::is_absolute(typed) {
                typed.to_owned()
            } else {
                vfs::join(&self.directory, typed)
            };
            return Some(vfs::normalize_path(&path));
        }
        self.selected
            .as_ref()
            .map(|name| vfs::join(&self.directory, name))
    }

    /// Draws the dialog and reports what the user chose.
    ///
    /// The dialog is drawn inside `area`, the window's client area, and the
    /// caller keeps it open until a choice or a cancel comes back.
    pub fn draw(&mut self, ui: &mut egui::Ui, ctx: &AppCtx, area: Rect) {
        let panel = Rect::from_center_size(area.center(), Vec2::new(WIDTH, HEIGHT));
        ui.painter().rect_filled(area, 0.0, theme::rgba(0x000000, 60));
        ui.painter().rect_filled(panel, 0.0, FACE);
        ui.painter().rect_stroke(
            panel,
            0.0,
            Stroke::new(1.0, theme::rgb(0xffffff)),
            egui::StrokeKind::Inside,
        );

        self.draw_address(ui, panel);
        self.draw_list(ui, ctx, panel);
        self.draw_footer(ui, panel);
        if self.confirm_overwrite {
            self.draw_overwrite(ui, panel);
        }
    }

    /// The "Look in" bar: the folder path and the "Up one level" button.
    fn draw_address(&mut self, ui: &mut egui::Ui, panel: Rect) {
        let font = FontId::proportional(11.0);
        ui.painter().text(
            Pos2::new(panel.left() + 10.0, panel.top() + 18.0),
            Align2::LEFT_CENTER,
            "Look in:",
            font.clone(),
            Color32::BLACK,
        );

        let field = Rect::from_min_size(
            Pos2::new(panel.left() + 58.0, panel.top() + 8.0),
            Vec2::new(panel.width() - 150.0, 22.0),
        );
        ui.painter().rect_filled(field, 0.0, Color32::WHITE);
        ui.painter().rect_stroke(
            field,
            0.0,
            Stroke::new(1.0, theme::rgb(0x7f9db9)),
            egui::StrokeKind::Inside,
        );
        ui.painter().text(
            Pos2::new(field.left() + 4.0, field.center().y),
            Align2::LEFT_CENTER,
            theme::ellipsize(ui.painter(), &self.directory, &font, field.width() - 8.0),
            font.clone(),
            Color32::BLACK,
        );

        let up = Rect::from_min_size(
            Pos2::new(panel.right() - 84.0, panel.top() + 8.0),
            Vec2::new(76.0, 22.0),
        );
        if xp_button(ui, up, "Up one level", !self.directory.ends_with('/') || self.directory.len() > 3)
        {
            self.go_up();
        }
    }

    /// Moves the dialog one folder up.
    fn go_up(&mut self) {
        let parent = vfs::dirname(&self.directory);
        if parent != self.directory {
            self.directory = parent;
            self.selected = None;
        }
    }

    /// The file list, with the four columns XP shows.
    fn draw_list(&mut self, ui: &mut egui::Ui, ctx: &AppCtx, panel: Rect) {
        let list = Rect::from_min_size(
            Pos2::new(panel.left() + 10.0, panel.top() + 38.0),
            Vec2::new(panel.width() - 20.0, panel.height() - 118.0),
        );
        ui.painter().rect_filled(list, 0.0, Color32::WHITE);
        ui.painter().rect_stroke(
            list,
            0.0,
            Stroke::new(1.0, BORDER),
            egui::StrokeKind::Inside,
        );

        let entries = ctx.vfs.list(&self.directory).unwrap_or_default();
        let filter = self.chosen_filter();
        let mut picked = None;
        let mut double = None;
        egui::ScrollArea::vertical()
            .id_salt("winxp-file-dialog")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let width = ui.available_width();
                for entry in &entries {
                    if !filter.accepts(&entry.name) {
                        continue;
                    }
                    let row = ui.allocate_exact_size(Vec2::new(width, 18.0), Sense::click());
                    if row.clicked() {
                        picked = Some(entry.name.clone());
                        self.file_name = entry.name.clone();
                    }
                    if row.double_clicked() {
                        double = Some(entry.name.clone());
                    }
                    let selected = self.selected.as_deref() == Some(entry.name.as_str());
                    if selected {
                        ui.painter().rect_filled(row.rect, 0.0, theme::rgb(0x316ac5));
                    }
                    let foreground = if selected {
                        Color32::WHITE
                    } else {
                        Color32::BLACK
                    };
                    let font = FontId::proportional(11.0);
                    ui.painter().text(
                        Pos2::new(row.rect.left() + 4.0, row.rect.center().y),
                        Align2::LEFT_CENTER,
                        &entry.name,
                        font.clone(),
                        foreground,
                    );
                    ui.painter().text(
                        Pos2::new(list.right() - 130.0, row.rect.center().y),
                        Align2::RIGHT_CENTER,
                        if entry.is_dir {
                            String::new()
                        } else {
                            format_size(entry.size)
                        },
                        font.clone(),
                        foreground,
                    );
                    ui.painter().text(
                        Pos2::new(list.right() - 60.0, row.rect.center().y),
                        Align2::RIGHT_CENTER,
                        if entry.is_dir {
                            "File Folder".to_owned()
                        } else {
                            type_name(&entry.name)
                        },
                        font.clone(),
                        foreground,
                    );
                }
            });

        if let Some(name) = picked {
            self.selected = Some(name);
        }
        if let Some(name) = double {
            // A double click on a folder opens it, the way XP does.
            if ctx.vfs.is_dir(&vfs::join(&self.directory, &name)) {
                self.directory = vfs::join(&self.directory, &name);
                self.selected = None;
                self.file_name.clear();
            } else {
                self.file_name = name;
                self.accept();
            }
        }
    }

    /// The bottom band: the file name box, the filter and the buttons.
    fn draw_footer(&mut self, ui: &mut egui::Ui, panel: Rect) {
        let font = FontId::proportional(11.0);
        let base = panel.bottom() - 74.0;
        ui.painter().text(
            Pos2::new(panel.left() + 10.0, base + 11.0),
            Align2::LEFT_CENTER,
            "File name:",
            font.clone(),
            Color32::BLACK,
        );

        let name_field = Rect::from_min_size(
            Pos2::new(panel.left() + 72.0, base),
            Vec2::new(panel.width() - 200.0, 22.0),
        );
        let mut name = self.file_name.clone();
        egui::TextEdit::singleline(&mut name)
            .desired_width(name_field.width())
            .show(ui);
        self.file_name = name;

        let type_label = Pos2::new(panel.left() + 10.0, base + 38.0);
        ui.painter().text(
            type_label,
            Align2::LEFT_CENTER,
            "Files of type:",
            font.clone(),
            Color32::BLACK,
        );
        let type_field = Rect::from_min_size(
            Pos2::new(panel.left() + 90.0, base + 27.0),
            Vec2::new(panel.width() - 218.0, 22.0),
        );
        let mut filter = self.filter;
        egui::ComboBox::from_id_salt("winxp-file-type")
            .selected_text(FILTERS[filter].label)
            .width(type_field.width())
            .show_ui(ui, |ui| {
                for (index, entry) in FILTERS.iter().enumerate() {
                    ui.selectable_value(&mut filter, index, entry.label);
                }
            });
        self.filter = filter;

        let open_label = if self.mode == Mode::Save {
            "Save"
        } else {
            "Open"
        };
        let open = Rect::from_min_size(
            Pos2::new(panel.right() - 176.0, base + 24.0),
            Vec2::new(76.0, 23.0),
        );
        let cancel = Rect::from_min_size(
            Pos2::new(panel.right() - 94.0, base + 24.0),
            Vec2::new(76.0, 23.0),
        );
        if xp_button(ui, open, open_label, true).clicked() {
            self.accept();
        }
        if xp_button(ui, cancel, "Cancel", true).clicked() {
            self.result = None;
            self.status = String::new();
        }

        if !self.status.is_empty() {
            ui.painter().text(
                Pos2::new(panel.left() + 10.0, panel.bottom() - 8.0),
                Align2::LEFT_CENTER,
                &self.status,
                FontId::proportional(10.0),
                theme::rgba(0x000000, 150),
            );
        }
    }

    /// The "Confirm Save As" prompt XP shows before overwriting a file.
    fn draw_overwrite(&mut self, ui: &mut egui::Ui, panel: Rect) {
        let prompt = Rect::from_center_size(panel.center(), Vec2::new(300.0, 130.0));
        ui.painter().rect_filled(panel, 0.0, theme::rgba(0x000000, 90));
        ui.painter().rect_filled(prompt, 0.0, FACE);
        ui.painter().rect_stroke(
            prompt,
            0.0,
            Stroke::new(1.0, theme::rgb(0xffffff)),
            egui::StrokeKind::Inside,
        );
        ui.painter().text(
            Pos2::new(prompt.left() + 14.0, prompt.top() + 16.0),
            Align2::LEFT_CENTER,
            "Confirm Save As",
            FontId::proportional(11.0),
            Color32::BLACK,
        );
        ui.painter().text(
            Pos2::new(prompt.left() + 14.0, prompt.top() + 44.0),
            Align2::LEFT_CENTER,
            format!(
                "Do you want to replace '{}'?",
                self.file_name.trim()
            ),
            FontId::proportional(11.0),
            Color32::BLACK,
        );

        let yes = Rect::from_min_size(
            Pos2::new(prompt.right() - 162.0, prompt.bottom() - 34.0),
            Vec2::new(72.0, 23.0),
        );
        let no = Rect::from_min_size(
            Pos2::new(prompt.right() - 84.0, prompt.bottom() - 34.0),
            Vec2::new(72.0, 23.0),
        );
        if xp_button(ui, yes, "Yes", true).clicked() {
            self.confirm_overwrite = false;
            self.finish();
        }
        if xp_button(ui, no, "No", true).clicked() {
            self.confirm_overwrite = false;
        }
    }

    /// Acts on the current choice, asking before it overwrites a file.
    fn accept(&mut self) {
        let Some(path) = self.candidate() else {
            self.status = "Enter a file name.".to_owned();
            return;
        };
        if self.mode == Mode::Save && !self.confirm_overwrite {
            // The caller checks the filesystem; the dialog only asks once the
            // caller has told it the file is there.
            self.confirm_overwrite = true;
            return;
        }
        self.finish_with(path);
    }

    /// Records the choice without asking again.
    fn finish_with(&mut self, path: String) {
        self.result = Some(Choice {
            path,
            overwrite: self.confirm_overwrite,
        });
    }

    /// Records the choice of the file that was typed or picked.
    fn finish(&mut self) {
        if let Some(path) = self.candidate() {
            self.finish_with(path);
        }
    }

    /// Tells the dialog that the file it is about to write already exists.
    ///
    /// The caller checks the filesystem, because the dialog does not own it;
    /// the answer is the "Confirm Save As" prompt.
    pub fn file_exists(&self, vfs: &Vfs) -> bool {
        self.candidate().is_some_and(|path| vfs.exists(&path))
    }
}

/// The type column XP shows for a file.
fn type_name(name: &str) -> String {
    match name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default()
        .as_str()
    {
        "exe" | "com" => "Application",
        "txt" | "log" | "ini" => "Text Document",
        "htm" | "html" => "HTML Document",
        "rtf" => "Rich Text Format",
        "png" | "jpg" | "jpeg" | "bmp" | "gif" | "ico" => "Image",
        "wav" | "mp3" | "mid" => "Audio File",
        _ => "File",
    }
    .to_owned()
}

/// Formats a size the way Explorer's details view does.
fn format_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    if bytes < KB {
        return format!("{bytes} bytes");
    }
    let kilobytes = bytes / KB;
    if kilobytes < 1024 {
        return format!("{kilobytes} KB");
    }
    format!("{:.1} MB", bytes as f64 / (KB * KB) as f64)
}

/// Draws an XP dialog button and reports the click.
fn xp_button(ui: &mut egui::Ui, rect: Rect, label: &str, enabled: bool) -> egui::Response {
    let response = ui.interact(rect, egui::Id::new(("file-dialog-button", label)), Sense::click());
    let face = if !enabled {
        theme::rgb(0xece9d8)
    } else if response.hovered() {
        theme::rgb(0xffffff)
    } else {
        theme::rgb(0xece9d8)
    };
    ui.painter().rect_filled(rect, 2.0, face);
    ui.painter().rect_stroke(
        rect,
        2.0,
        Stroke::new(1.0, theme::rgb(0x003c74)),
        egui::StrokeKind::Inside,
    );
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(11.0),
        if enabled {
            Color32::BLACK
        } else {
            theme::rgba(0x000000, 120)
        },
    );
    if !enabled {
        response.clone().disable()
    } else {
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A typed name is resolved against the current folder.
    #[test]
    fn a_typed_name_becomes_a_path() {
        let mut dialog = FileDialog::open("C:/Windows");
        dialog.file_name = "notepad.exe".to_owned();
        assert_eq!(
            dialog.candidate().as_deref(),
            Some("C:/Windows/notepad.exe")
        );
    }

    /// An absolute name is used as it stands.
    #[test]
    fn an_absolute_name_is_kept() {
        let mut dialog = FileDialog::open("C:/Windows");
        dialog.file_name = "D:/setup.exe".to_owned();
        assert_eq!(dialog.candidate().as_deref(), Some("D:/setup.exe"));
    }

    /// A picked file wins over an empty name box.
    #[test]
    fn a_picked_file_is_used() {
        let mut dialog = FileDialog::open("C:/Windows");
        dialog.selected = Some("explorer.exe".to_owned());
        assert_eq!(
            dialog.candidate().as_deref(),
            Some("C:/Windows/explorer.exe")
        );
    }

    /// The filters accept the extensions they claim and nothing else.
    #[test]
    fn filters_select_by_extension() {
        assert!(EXECUTABLES.accepts("setup.exe"));
        assert!(EXECUTABLES.accepts("Setup.MSI"));
        assert!(!EXECUTABLES.accepts("notes.txt"));
        assert!(ALL_FILES.accepts("anything"));
        assert!(!TEXT_FILES.accepts("photo.png"));
    }

    /// Going up stops at the drive root.
    #[test]
    fn going_up_stops_at_the_drive_root() {
        let mut dialog = FileDialog::open("C:/Windows/System32");
        dialog.go_up();
        assert_eq!(dialog.directory, "C:/Windows");
        dialog.go_up();
        assert_eq!(dialog.directory, "C:/");
        dialog.go_up();
        assert_eq!(dialog.directory, "C:/");
    }
}
