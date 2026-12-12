//! Device Manager — XP-style device tree backed by Linux sysfs.
//!
//! Read-only by design: the tree lists what the host kernel reports under
//! `/sys/class` and `/sys/bus`, and no attempt is made to disable hardware or
//! change a Linux driver. Windows driver status is not available inside a Wine
//! prefix, so the properties sheet says so instead of inventing one.

use crate::apps::{place, AppCtx, XpApp};
use egui::{Color32, Rect, Vec2};
use std::path::{Path, PathBuf};

/// Height of the status strip along the bottom edge.
const FOOTER_H: f32 = 24.0;

/// sysfs attribute files copied into a device's properties sheet when present.
const DETAIL_KEYS: [&str; 12] = [
    "vendor",
    "device",
    "class",
    "manufacturer",
    "product",
    "idVendor",
    "idProduct",
    "address",
    "operstate",
    "size",
    "removable",
    "modalias",
];

/// One enumerated device.
struct Device {
    /// XP category the device is listed under.
    category: &'static str,
    /// Human-readable name taken from sysfs, falling back to the node id.
    name: String,
    /// sysfs path the device was read from, shown as a tooltip.
    path: String,
    /// Kernel driver bound to the device, or `Not reported`.
    driver: String,
    /// Extra attribute rows shown on the properties sheet.
    details: Vec<(String, String)>,
}

/// Device Manager window state.
///
/// # Invariants
///
/// * `devices` is only rebuilt by [`DeviceManager::refresh`], so `selected` is
///   safe to keep between frames; a refresh clears it because the indices move.
/// * `loaded` guards the one-time enumeration so the tree does not re-walk
///   sysfs on every frame.
#[derive(Default)]
pub struct DeviceManager {
    /// Devices found by the last enumeration, sorted by category then name.
    devices: Vec<Device>,
    /// Whether the tree has been populated at least once.
    loaded: bool,
    /// Index into `devices` of the highlighted row.
    selected: Option<usize>,
    /// Whether the properties sheet is open.
    properties: bool,
}

/// Device categories, paired with the sysfs directory that reports them.
///
/// The order is the XP tree order and is shown as-is, so it is deliberately not
/// sorted.
const CATEGORIES: &[(&str, &str)] = &[
    ("Display adapters", "/sys/class/drm"),
    ("Disk drives", "/sys/class/block"),
    ("Network adapters", "/sys/class/net"),
    ("Sound, video and game controllers", "/sys/class/sound"),
    ("Human Interface Devices", "/sys/class/input"),
    ("Universal Serial Bus controllers", "/sys/bus/usb/devices"),
    ("System devices", "/sys/bus/pci/devices"),
];

/// Reads one sysfs attribute, trimmed, treating empty files as absent.
fn read(path: &Path, key: &str) -> Option<String> {
    std::fs::read_to_string(path.join(key))
        .ok()
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

/// Whether one sysfs entry belongs in the device list.
///
/// Filters out DRM connectors (only `cardN` is a display adapter), non-`input`
/// and non-`card` class entries, disk partitions, and loopback block devices —
/// all of which would otherwise appear as phantom hardware.
fn is_candidate(directory: &str, path: &Path, id: &str) -> bool {
    if directory.ends_with("drm") && (!id.starts_with("card") || id.contains('-')) {
        return false;
    }
    if directory.ends_with("input") && !id.starts_with("input") {
        return false;
    }
    if directory.ends_with("sound") && !id.starts_with("card") {
        return false;
    }
    if directory.ends_with("block") && (path.join("partition").exists() || id.starts_with("loop")) {
        return false;
    }
    true
}

/// Picks the node that carries the device attributes.
///
/// Class entries are symlinks to a class directory whose attributes live one
/// level down in `device/`; bus entries already are the device node.
fn device_directory(path: &Path) -> PathBuf {
    let nested = path.join("device");
    if nested.exists() {
        nested
    } else {
        path.to_path_buf()
    }
}

/// Resolves the device's display name from the first attribute that has one.
fn device_name(path: &Path, device_path: &Path, id: &str) -> String {
    read(path, "name")
        .or_else(|| read(path, "product"))
        .or_else(|| read(device_path, "model"))
        .or_else(|| read(device_path, "name"))
        .unwrap_or_else(|| id.to_owned())
}

/// Names the kernel driver bound to the device, when the host exposes one.
fn device_driver(device_path: &Path) -> String {
    std::fs::read_link(device_path.join("driver"))
        .ok()
        .and_then(|target| {
            target
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "Not reported".to_owned())
}

/// Collects the identity and attribute rows shown on the properties sheet.
fn device_details(path: &Path, device_path: &Path, id: &str) -> Vec<(String, String)> {
    let mut details = vec![
        ("Device ID".to_owned(), id.to_owned()),
        ("Location".to_owned(), path.display().to_string()),
    ];
    for key in DETAIL_KEYS {
        if let Some(value) = read(path, key).or_else(|| read(device_path, key)) {
            details.push((key.to_owned(), value));
        }
    }
    details
}

/// Builds one [`Device`] from a sysfs entry.
fn describe(category: &'static str, path: PathBuf, id: String) -> Device {
    let device_path = device_directory(&path);
    Device {
        category,
        name: device_name(&path, &device_path, &id),
        driver: device_driver(&device_path),
        details: device_details(&path, &device_path, &id),
        path: path.display().to_string(),
    }
}

impl DeviceManager {
    /// Re-enumerates the host's devices, replacing the tree.
    ///
    /// # Side effects
    ///
    /// Clears the selection because indices are rebuilt, and walks sysfs once
    /// per category. Missing categories are skipped silently: a container or a
    /// kernel without that class simply has nothing to list.
    fn refresh(&mut self) {
        self.devices.clear();
        self.selected = None;
        for &(category, directory) in CATEGORIES {
            self.collect_category(category, directory);
        }
        self.devices
            .sort_by(|a, b| (a.category, &a.name).cmp(&(b.category, &b.name)));
        self.loaded = true;
    }

    /// Adds every reportable device from one sysfs directory.
    fn collect_category(&mut self, category: &'static str, directory: &'static str) {
        let Ok(entries) = std::fs::read_dir(directory) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let id = entry.file_name().to_string_lossy().into_owned();
            if !is_candidate(directory, &path, &id) {
                continue;
            }
            self.devices.push(describe(category, path, id));
        }
    }

    /// Draws the menu bar.
    fn draw_menu_bar(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        ui.horizontal(|ui| {
            self.draw_file_menu(ui, ctx);
            self.draw_action_menu(ui);
            self.draw_help_menu(ui, ctx);
        });
    }

    /// Draws the File menu.
    fn draw_file_menu(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        ui.menu_button("File", |ui| {
            if ui.button("Exit").clicked() {
                ctx.request_close();
                ui.close();
            }
        });
    }

    /// Draws the Action menu.
    fn draw_action_menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("Action", |ui| {
            if ui.button("Scan for hardware changes").clicked() {
                self.refresh();
                ui.close();
            }
            if ui
                .add_enabled(self.selected.is_some(), egui::Button::new("Properties"))
                .clicked()
            {
                self.properties = true;
                ui.close();
            }
        });
    }

    /// Draws the Help menu.
    fn draw_help_menu(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        ui.menu_button("Help", |ui| {
            if ui.button("Help and Support").clicked() {
                ctx.launch.push("Help and Support".to_owned());
                ui.close();
            }
        });
    }

    /// Draws the Scan and Properties buttons below the menu bar.
    fn draw_toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button("Scan for hardware changes").clicked() {
                self.refresh();
            }
            if ui
                .add_enabled(self.selected.is_some(), egui::Button::new("Properties"))
                .clicked()
            {
                self.properties = true;
            }
        });
    }

    /// Draws the scrolling device tree.
    ///
    /// The scroll height is measured from the cursor at call time to the footer,
    /// which keeps the tree from overlapping the status strip when the window is
    /// resized.
    fn draw_tree(&mut self, ui: &mut egui::Ui, user_name: &str, area: Rect) {
        let tree_height = (area.bottom() - FOOTER_H - ui.cursor().top()).max(1.0);
        egui::ScrollArea::both()
            .id_salt("device-manager-tree")
            .max_height(tree_height)
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                ui.set_min_width((area.width() - 16.0).max(1.0));
                egui::CollapsingHeader::new(user_name)
                    .default_open(true)
                    .show(ui, |ui| self.draw_categories(ui));
            });
    }

    /// Draws one header per XP device category.
    fn draw_categories(&mut self, ui: &mut egui::Ui) {
        for &(category, _) in CATEGORIES {
            egui::CollapsingHeader::new(category).show(ui, |ui| self.draw_category(ui, category));
        }
    }

    /// Draws every device in one category, or its empty-state caption.
    ///
    /// Indices are collected before any row is drawn so the device list can stay
    /// borrowed immutably while selecting mutates the window.
    fn draw_category(&mut self, ui: &mut egui::Ui, category: &str) {
        let indices: Vec<usize> = self
            .devices
            .iter()
            .enumerate()
            .filter(|(_, device)| device.category == category)
            .map(|(index, _)| index)
            .collect();
        if indices.is_empty() {
            ui.label("No devices reported by host.");
            return;
        }
        for index in indices {
            self.draw_device_row(ui, index);
        }
    }

    /// Draws one device row and applies a click or double-click to it.
    fn draw_device_row(&mut self, ui: &mut egui::Ui, index: usize) {
        let Some(device) = self.devices.get(index) else {
            return;
        };
        let response = ui.selectable_label(self.selected == Some(index), &device.name);
        let response = response.on_hover_text(&device.path);
        let clicked = response.clicked();
        let double_clicked = response.double_clicked();
        if !clicked && !double_clicked {
            return;
        }
        self.selected = Some(index);
        if double_clicked {
            self.properties = true;
        }
    }

    /// Draws the properties sheet for the selected device.
    fn draw_properties(&mut self, ui: &mut egui::Ui) {
        if !self.properties {
            return;
        }
        let Some(index) = self.selected else {
            return;
        };
        let Some(device) = self.devices.get(index) else {
            return;
        };
        egui::Window::new(format!("{} Properties", device.name))
            .id(egui::Id::new("device-properties"))
            .open(&mut self.properties)
            .collapsible(false)
            .default_size(Vec2::new(420.0, 320.0))
            .show(ui.ctx(), |ui| draw_property_body(ui, device));
    }
}

/// Draws the status strip that states the applet is read-only.
fn draw_footer(ui: &mut egui::Ui, area: Rect) {
    let footer = Rect::from_min_max(egui::pos2(area.left(), area.bottom() - FOOTER_H), area.max);
    place(ui, footer, |ui| {
        ui.label("Host hardware • read-only • Wine does not manage Linux drivers");
    });
}

/// Draws the properties sheet body for one device.
fn draw_property_body(ui: &mut egui::Ui, device: &Device) {
    ui.heading(&device.name);
    ui.label(format!("Device type: {}", device.category));
    ui.label(format!("Driver: {}", device.driver));
    ui.separator();
    ui.label("Device status: Enumerated by the host. Windows driver status is not available.");
    ui.separator();
    egui::ScrollArea::both().max_height(220.0).show(ui, |ui| {
        egui::Grid::new("device-details")
            .striped(true)
            .show(ui, |ui| draw_detail_rows(ui, device));
    });
}

/// Draws the attribute rows of the properties sheet.
fn draw_detail_rows(ui: &mut egui::Ui, device: &Device) {
    for (key, value) in &device.details {
        ui.label(key);
        ui.label(value);
        ui.end_row();
    }
}

impl XpApp for DeviceManager {
    /// Draws the window: menu, toolbar, device tree and status strip.
    ///
    /// The tree is enumerated on first paint rather than at construction so the
    /// applet opens instantly and a slow sysfs walk cannot delay the shell.
    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        if !self.loaded {
            self.refresh();
        }
        let area = ctx.content_rect;
        ui.painter().rect_filled(area, 0.0, Color32::WHITE);
        place(ui, area, |ui| {
            self.draw_menu_bar(ui, ctx);
            ui.separator();
            self.draw_toolbar(ui);
            self.draw_tree(ui, &ctx.user_name, area);
            draw_footer(ui, area);
        });
        self.draw_properties(ui);
    }
}
