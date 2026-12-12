//! Control Panel folder (classic view). Double-clicking an applet launches it;
//! applets we haven't built yet are listed but inert. The applet set follows
//! ReactOS's control panel registration (`dll/cpl/*`).

use egui::{Align2, Color32, FontId, Id, Pos2, Rect, Sense, Vec2};

use crate::apps::{AppCtx, XpApp};
use crate::ui::fonts;

/// One Control Panel entry: its icon, caption, and the app it opens.
struct Applet {
    /// Atlas key for the 32 × 32 icon.
    icon: &'static str,
    /// The caption drawn beside the icon.
    name: &'static str,
    /// Window title to launch, or `None` for an applet this port has not built.
    launch: Option<&'static str>,
}

/// The registered applets, in ReactOS's `dll/cpl/*` order.
///
/// The list is deliberately static: it mirrors what a stock XP Control Panel
/// shows, including the inert entries, so the folder never looks half-empty.
const APPLETS: &[Applet] = &[
    Applet {
        icon: "windowsIcons/300(32x32).png",
        name: "User Accounts",
        launch: Some("User Accounts"),
    },
    Applet {
        icon: "windowsIcons/846(32x32).png",
        name: "Wine Configuration",
        launch: Some("Wine Configuration"),
    },
    Applet {
        icon: "windowsIcons/680(32x32).png",
        name: "Display",
        launch: Some("Display Properties"),
    },
    Applet {
        icon: "windowsIcons/297(32x32).png",
        name: "Add or Remove Programs",
        launch: Some("Add or Remove Programs"),
    },
    Applet {
        icon: "windowsIcons/747(32x32).png",
        name: "Date and Time",
        launch: Some("Date and Time"),
    },
    Applet {
        icon: "windowsIcons/846(32x32).png",
        name: "Sounds and Audio Devices",
        launch: Some("Sounds and Audio Devices"),
    },
    Applet {
        icon: "windowsIcons/549(32x32).png",
        name: "Printers and Faxes",
        launch: None,
    },
    Applet {
        icon: "windowsIcons/309(32x32).png",
        name: "Network Connections",
        launch: None,
    },
    Applet {
        icon: "windowsIcons/58(16x16).png",
        name: "Keyboard",
        launch: None,
    },
    Applet {
        icon: "windowsIcons/196(32x32).png",
        name: "Mouse",
        launch: None,
    },
    Applet {
        icon: "windowsIcons/299(32x32).png",
        name: "Folder Options",
        launch: Some("Folder Options"),
    },
    Applet {
        icon: "windowsIcons/676(32x32).png",
        name: "System",
        launch: Some("System Properties"),
    },
    Applet {
        icon: "windowsIcons/308(32x32).png",
        name: "Fonts",
        launch: None,
    },
    Applet {
        icon: "windowsIcons/ie-paper.png",
        name: "Internet Options",
        launch: Some("Internet Options"),
    },
];

/// The Control Panel folder: which icon is selected, if any.
pub struct ControlPanel {
    /// Index into [`APPLETS`] of the highlighted entry.
    selected: Option<usize>,
}

impl Default for ControlPanel {
    /// Opens with nothing selected, as a freshly opened folder does.
    fn default() -> Self {
        Self { selected: None }
    }
}

impl XpApp for ControlPanel {
    /// Draws the folder and launches the applet the user opened.
    ///
    /// Selection lives in `self`, so the highlight is painted from the value the
    /// click just set and a single click reads immediately rather than a frame late.
    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        let area = ctx.content_rect;
        ui.painter().rect_filled(area, 0.0, Color32::WHITE);
        let categories = draw_category_pane(ui, area);
        let grid_left = categories.right() + 14.0;
        if let Some(name) = self.draw_icon_grid(ui, ctx, area, grid_left) {
            ctx.launch.push(name.to_owned());
        }
    }
}

impl ControlPanel {
    /// Draws the applet grid and returns the applet a double-click opened.
    ///
    /// Cells are laid out in reading order from the pane's right edge; the
    /// column count follows the window width, with at least one column so a very
    /// narrow window does not divide by zero.
    fn draw_icon_grid(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &mut AppCtx,
        area: Rect,
        grid_left: f32,
    ) -> Option<&'static str> {
        let cell_width = 180.0;
        let cell_height = 44.0;
        let columns = ((area.right() - grid_left - 10.0) / cell_width)
            .floor()
            .max(1.0) as usize;
        let mut launch = None;
        for (index, applet) in APPLETS.iter().enumerate() {
            let cell = applet_cell(area, grid_left, index, columns, cell_width, cell_height);
            if let Some(name) = self.draw_applet_cell(ui, ctx, cell, index, applet) {
                launch = Some(name);
            }
        }
        launch
    }

    /// Draws one applet cell and reports the launch it requests.
    ///
    /// The highlight is painted before the icon so the caption can pick its ink
    /// from the same `selected` value, which keeps both in step within a frame.
    fn draw_applet_cell(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &mut AppCtx,
        cell: Rect,
        index: usize,
        applet: &Applet,
    ) -> Option<&'static str> {
        let response = ui.interact(cell, Id::new(("cpl", index)), Sense::click());
        if response.clicked() {
            self.selected = Some(index);
        }
        let selected = self.selected == Some(index);
        if selected {
            ui.painter()
                .rect_filled(cell, 3.0, crate::ui::theme::rgb(0x316ac5));
        }
        let icon_rect = Rect::from_min_size(
            Pos2::new(cell.left() + 8.0, cell.center().y - 16.0),
            Vec2::splat(32.0),
        );
        ctx.assets.image_fit(ui.painter(), applet.icon, icon_rect);
        ui.painter().text(
            Pos2::new(cell.left() + 48.0, cell.center().y),
            Align2::LEFT_CENTER,
            applet.name,
            FontId::proportional(12.0),
            if selected {
                Color32::WHITE
            } else {
                Color32::BLACK
            },
        );
        if response.double_clicked() {
            return applet.launch;
        }
        None
    }
}

/// Paints the blue category strip down the left edge and returns its rectangle.
fn draw_category_pane(ui: &egui::Ui, area: Rect) -> Rect {
    let pane = Rect::from_min_size(area.min, Vec2::new(190.0, area.height()));
    crate::ui::theme::vgrad(
        ui.painter(),
        pane,
        crate::ui::theme::rgb(0x748aff),
        crate::ui::theme::rgb(0x4057d3),
    );
    ui.painter().text(
        Pos2::new(pane.left() + 12.0, pane.top() + 16.0),
        Align2::LEFT_CENTER,
        "Control Panel",
        fonts::bold(12.0),
        Color32::WHITE,
    );
    ui.painter().text(
        Pos2::new(pane.left() + 12.0, pane.top() + 38.0),
        Align2::LEFT_CENTER,
        "Pick a category or an icon.",
        FontId::proportional(11.0),
        Color32::WHITE,
    );
    pane
}

/// The rectangle of one grid cell, in reading order.
///
/// Exists so the grid walk and the cell painter share one layout rule instead of
/// each recomputing the row and column.
fn applet_cell(
    area: Rect,
    grid_left: f32,
    index: usize,
    columns: usize,
    cell_width: f32,
    cell_height: f32,
) -> Rect {
    let column = index % columns;
    let row = index / columns;
    Rect::from_min_size(
        Pos2::new(
            grid_left + column as f32 * cell_width,
            area.top() + 14.0 + row as f32 * cell_height,
        ),
        Vec2::new(cell_width - 8.0, cell_height - 6.0),
    )
}
