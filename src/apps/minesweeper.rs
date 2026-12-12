//! Minesweeper — faithful port of `apps/Minesweeper`.
//!
//! The module owns the whole game: the board, the mine layout, the timer, the
//! score digits, and the Game/Help menus. It follows the original's three
//! difficulties and its three-state marking cycle (cover → flag → question),
//! including the rule that the first click is always safe.
//!
//! `Minesweeper` is stored by the shell as a boxed [`crate::apps::XpApp`], so it
//! keeps all mutable state in its own fields and paints only into the content
//! rectangle it is handed.

use std::time::Instant;

use egui::{Color32, Id, Pos2, Rect, Sense, Vec2};

use crate::apps::{AppCtx, XpApp};
use crate::ui::menu::{self, DropdownMenu, DropdownState, MenuItem, Symbol};
use crate::ui::theme;

/// The three built-in board sizes offered by the Game menu.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Difficulty {
    /// 9×9 with 10 mines.
    Beginner,
    /// 16×16 with 40 mines.
    Intermediate,
    /// 30×16 with 99 mines, the classic expert board.
    Expert,
}

impl Difficulty {
    /// Returns the board's `(rows, columns, mines)` for this difficulty.
    fn config(self) -> (usize, usize, usize) {
        match self {
            Difficulty::Beginner => (9, 9, 10),
            Difficulty::Intermediate => (16, 16, 40),
            Difficulty::Expert => (16, 30, 99),
        }
    }
}

/// Where the game stands, which decides what a click does and which face is
/// drawn on the reset button.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    /// No cell has been opened yet; the first click lays the mines.
    New,
    /// Mines are laid and the timer is running.
    Started,
    /// A mine was opened; the board is frozen and revealed.
    Died,
    /// Every safe cell is open; all mines are flagged.
    Won,
}

/// What one cell currently shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CeilState {
    /// Unopened and unmarked.
    Cover,
    /// Marked with a flag.
    Flag,
    /// Marked with a question mark.
    Unknown,
    /// Opened, showing either a number or nothing.
    Open,
    /// A mine revealed after the game was lost.
    Mine,
    /// The mine the player actually opened.
    Die,
    /// A flag that turned out to be wrong.
    MisFlagged,
}

/// One cell: what it shows and how many mines surround it.
///
/// `mines_around` doubles as the mine marker: `-10` means "this cell is a mine"
/// (the original's sentinel), which keeps the neighbour counts non-negative for
/// every safe cell.
#[derive(Clone, Copy)]
struct Ceil {
    /// What the cell currently shows.
    state: CeilState,
    /// Neighbouring mine count, or `-10` when the cell itself is a mine.
    mines_around: i32,
}

/// The Minesweeper window: the board, the clock, and the menu state.
pub struct Minesweeper {
    /// Board size currently in play.
    difficulty: Difficulty,
    /// Whether the game is new, running, lost, or won.
    status: Status,
    /// Board height in cells.
    rows: usize,
    /// Board width in cells.
    columns: usize,
    /// Number of mines laid on the first click.
    mines: usize,
    /// The board, stored row-major.
    ceils: Vec<Ceil>,
    /// Seconds shown on the right-hand display.
    seconds: u32,
    /// When the displayed second was last banked, so the clock survives frames
    /// where no whole second has elapsed.
    last_tick: Instant,
    /// Open dropdown state shared by the menu bar.
    dropdown: DropdownState,
}

impl Minesweeper {
    /// Creates a beginner board, which is what the shell opens by default.
    pub fn new() -> Self {
        Self::with_difficulty(Difficulty::Beginner)
    }

    /// Creates a fresh, unstarted board of the given size.
    fn with_difficulty(difficulty: Difficulty) -> Self {
        let (rows, columns, mines) = difficulty.config();
        Self {
            difficulty,
            status: Status::New,
            rows,
            columns,
            mines,
            ceils: vec![
                Ceil {
                    state: CeilState::Cover,
                    mines_around: 0
                };
                rows * columns
            ],
            seconds: 0,
            last_tick: Instant::now(),
            dropdown: DropdownState::default(),
        }
    }

    /// The grid's pixel size: 16 px per cell plus the 3 px bevel on each side.
    fn grid_size(&self) -> (f32, f32) {
        (
            (self.columns * 16) as f32 + 6.0,
            (self.rows * 16) as f32 + 6.0,
        )
    }

    /// Replaces the whole board with a fresh one of the given difficulty.
    fn reset(&mut self, difficulty: Difficulty) {
        *self = Self::with_difficulty(difficulty);
    }

    /// Returns the indexes of the up-to-eight cells around `index`.
    ///
    /// Out-of-bounds indexes are silently dropped, which is what lets the rest of
    /// the module treat every board edge uniformly.
    fn near_indexes(&self, index: usize) -> Vec<usize> {
        let rows = self.rows;
        let columns = self.columns;
        if index >= rows * columns {
            return Vec::new();
        }
        let row = index / columns;
        let column = index % columns;
        let mut out = Vec::with_capacity(8);
        for dy in -1i32..=1 {
            for dx in -1i32..=1 {
                if dy == 0 && dx == 0 {
                    continue;
                }
                let ny = row as i32 + dy;
                let nx = column as i32 + dx;
                if ny < 0 || ny >= rows as i32 || nx < 0 || nx >= columns as i32 {
                    continue;
                }
                out.push(ny as usize * columns + nx as usize);
            }
        }
        out
    }

    /// Lays the mines and starts the clock.
    ///
    /// `exclude` is the cell the player just clicked: it is removed from the
    /// candidate list before shuffling, which is how the original guarantees the
    /// first click never opens a mine.
    ///
    /// # Arguments
    ///
    /// * `exclude` - index of the first clicked cell.
    fn start_game(&mut self, exclude: usize) {
        let total = self.rows * self.columns;
        let mut candidates: Vec<usize> = (0..total).filter(|&i| i != exclude).collect();
        // Deterministic xorshift shuffle.
        let mut state = seed();
        for i in (1..candidates.len()).rev() {
            let j = (next_rand(&mut state) as usize) % (i + 1);
            candidates.swap(i, j);
        }
        for &chosen in candidates.iter().take(self.mines) {
            self.ceils[chosen].mines_around = -10;
            for near in self.near_indexes(chosen) {
                self.ceils[near].mines_around += 1;
            }
        }
        self.status = Status::Started;
        self.seconds = 0;
        self.last_tick = Instant::now();
    }

    /// Handles a left click on a cell: start the game, open it, or lose.
    fn open_ceil(&mut self, index: usize) {
        match self.status {
            Status::New => {
                self.start_game(index);
                self.flood_open(index);
            }
            Status::Started => self.open_started(index),
            _ => {}
        }
    }

    /// Opens one cell of an already-started game, or ends the game on a mine.
    fn open_started(&mut self, index: usize) {
        let ceil = self.ceils[index];
        if ceil.state == CeilState::Flag || ceil.state == CeilState::Open {
            return;
        }
        if ceil.mines_around < 0 {
            self.game_over(index);
            return;
        }
        self.flood_open(index);
    }

    /// Chording: clicking an opened number whose flags match opens its neighbours.
    fn chord(&mut self, index: usize) {
        if self.status != Status::Started {
            return;
        }
        let ceil = self.ceils[index];
        if ceil.state != CeilState::Open || ceil.mines_around <= 0 {
            return;
        }
        let near = self.near_indexes(index);
        let flags = near
            .iter()
            .filter(|&&i| self.ceils[i].state == CeilState::Flag)
            .count();
        if flags as i32 != ceil.mines_around {
            return;
        }
        if let Some(mine) = near
            .iter()
            .copied()
            .find(|&i| self.ceils[i].mines_around < 0 && self.ceils[i].state != CeilState::Flag)
        {
            self.game_over(mine);
            return;
        }
        for i in near {
            self.flood_open(i);
        }
    }

    /// Opens `index` and, when it has no neighbouring mines, everything reachable
    /// from it without crossing a number.
    ///
    /// The walk is iterative on purpose: an expert board's empty region can be
    /// hundreds of cells deep, and the original's recursion would be a stack risk
    /// here.
    fn flood_open(&mut self, index: usize) {
        let mut walked = vec![false; self.rows * self.columns];
        let mut stack = vec![index];
        let mut open = Vec::new();
        while let Some(i) = stack.pop() {
            if walked[i] {
                continue;
            }
            walked[i] = true;
            let ceil = self.ceils[i];
            if ceil.mines_around < 0 || ceil.state == CeilState::Flag {
                continue;
            }
            open.push(i);
            if ceil.mines_around == 0 {
                self.push_unwalked(&mut stack, i, &walked);
            }
        }
        for i in open {
            self.ceils[i].state = CeilState::Open;
        }
        if self.status == Status::Started && self.remaining_safe() == 0 {
            self.win();
        }
    }

    /// Queues the not-yet-walked neighbours of `index`.
    fn push_unwalked(&self, stack: &mut Vec<usize>, index: usize, walked: &[bool]) {
        for near in self.near_indexes(index) {
            if !walked[near] {
                stack.push(near);
            }
        }
    }

    /// Counts the cells that are still safe and unopened; zero means won.
    fn remaining_safe(&self) -> usize {
        self.ceils
            .iter()
            .filter(|c| c.state != CeilState::Open && c.mines_around >= 0)
            .count()
    }

    /// Reveals the board after the player opened a mine.
    fn game_over(&mut self, index: usize) {
        for ceil in &mut self.ceils {
            if ceil.mines_around < 0 && ceil.state != CeilState::Flag {
                ceil.state = CeilState::Mine;
            } else if ceil.state == CeilState::Flag && ceil.mines_around >= 0 {
                ceil.state = CeilState::MisFlagged;
            }
        }
        self.ceils[index].state = CeilState::Die;
        self.status = Status::Died;
    }

    /// Flags every mine and opens every safe cell, then marks the game won.
    fn win(&mut self) {
        for ceil in &mut self.ceils {
            ceil.state = if ceil.mines_around >= 0 {
                CeilState::Open
            } else {
                CeilState::Flag
            };
        }
        self.status = Status::Won;
    }

    /// Cycles a cell's mark: cover → flag → question → cover.
    ///
    /// Opened cells and finished games are ignored so a stray right click cannot
    /// reopen a revealed board.
    fn change_ceil_state(&mut self, index: usize) {
        let ceil = self.ceils[index];
        if ceil.state == CeilState::Open || matches!(self.status, Status::Won | Status::Died) {
            return;
        }
        self.ceils[index].state = match ceil.state {
            CeilState::Cover => CeilState::Flag,
            CeilState::Flag => CeilState::Unknown,
            CeilState::Unknown => CeilState::Cover,
            other => other,
        };
    }

    /// Mines minus flags, which is the number the left-hand display shows.
    fn remaining_mines(&self) -> i32 {
        let flags = self
            .ceils
            .iter()
            .filter(|c| matches!(c.state, CeilState::Flag | CeilState::MisFlagged))
            .count();
        self.mines as i32 - flags as i32
    }

    /// Builds the Game and Help menus, checking the difficulty in play.
    fn menus(&self) -> Vec<DropdownMenu> {
        let item = |text: &str, hotkey: &str| MenuItem::Item {
            icon: "",
            text: text.to_owned(),
            hotkey: hotkey.to_owned(),
            disabled: false,
            symbol: Symbol::None,
        };
        let mut game = vec![
            item("New", "F2"),
            MenuItem::Separator,
            item("Beginner", ""),
            item("Intermediate", ""),
            item("Expert", ""),
            item("Custom...", ""),
            MenuItem::Separator,
            item("Marks (?)", ""),
            item("Color", ""),
            item("Sound", ""),
            MenuItem::Separator,
            item("Best Times...", ""),
            MenuItem::Separator,
            item("Exit", ""),
        ];
        for (slot, difficulty) in [
            (2usize, Difficulty::Beginner),
            (3, Difficulty::Intermediate),
            (4, Difficulty::Expert),
        ] {
            if self.difficulty == difficulty {
                if let MenuItem::Item { symbol, .. } = &mut game[slot] {
                    *symbol = Symbol::Check;
                }
            }
        }
        vec![
            DropdownMenu {
                label: "Game",
                items: game,
            },
            DropdownMenu {
                label: "Help",
                items: vec![
                    item("Contents", "F1"),
                    item("Search for Help on...", ""),
                    item("Using Help", ""),
                    MenuItem::Separator,
                    item("About Minesweeper", ""),
                ],
            },
        ]
    }

    /// Applies one menu-bar selection.
    fn apply_menu_choice(&mut self, item: &str, ctx: &mut AppCtx) {
        match item {
            "Exit" => ctx.request_close(),
            "New" => {
                let difficulty = self.difficulty;
                self.reset(difficulty);
            }
            "Beginner" => self.reset(Difficulty::Beginner),
            "Intermediate" => self.reset(Difficulty::Intermediate),
            "Expert" => self.reset(Difficulty::Expert),
            _ => {}
        }
    }

    /// Draws the score panel: the mine counter, the timer, and the reset face.
    ///
    /// # Arguments
    ///
    /// * `primary_down` - whether the left button is held this frame, so a
    ///   press anywhere in the well can show the open-mouthed face.
    fn draw_score_bar(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &mut AppCtx,
        score: Rect,
        panel: Rect,
        primary_down: bool,
    ) {
        ui.painter().rect_filled(score, 1.0, theme::rgb(0xc0c0c0));
        ui.painter().rect_stroke(
            score,
            1.0,
            egui::Stroke::new(2.0, theme::rgb(0x808080)),
            egui::StrokeKind::Inside,
        );
        ui.painter().line_segment(
            [score.right_top(), score.right_bottom()],
            egui::Stroke::new(2.0, theme::rgb(0xf5f5f5)),
        );
        ui.painter().line_segment(
            [score.left_bottom(), score.right_bottom()],
            egui::Stroke::new(2.0, theme::rgb(0xf5f5f5)),
        );

        let digit_rect = Rect::from_min_size(
            Pos2::new(score.left() + 4.0, score.top() + 3.0),
            Vec2::new(40.0, 24.0),
        );
        draw_digits(ui, ctx.assets, digit_rect, self.remaining_mines());
        let seconds_rect = Rect::from_min_size(
            Pos2::new(score.right() - 7.0 - 40.0, score.top() + 3.0),
            Vec2::new(40.0, 24.0),
        );
        draw_digits(ui, ctx.assets, seconds_rect, self.seconds as i32);
        self.draw_face(ui, ctx, score, panel, primary_down);
    }

    /// Draws the smiley reset button and restarts the game when it is clicked.
    fn draw_face(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &mut AppCtx,
        score: Rect,
        panel: Rect,
        primary_down: bool,
    ) {
        let pointer = ui.ctx().input(|i| i.pointer.hover_pos());
        let face_outer = Rect::from_center_size(
            Pos2::new(score.center().x + 1.0, score.center().y),
            Vec2::splat(24.0),
        );
        let face_resp = ui.interact(face_outer, Id::new("mine-face"), Sense::click());
        let pressing_content =
            primary_down && pointer.is_some_and(|p| p.y > score.bottom() && panel.contains(p));
        let face_image = if pressing_content || face_resp.is_pointer_button_down_on() {
            "minesweeper/ohh.png"
        } else {
            match self.status {
                Status::Died => "minesweeper/dead.png",
                Status::Won => "minesweeper/win.png",
                _ => "minesweeper/smile.png",
            }
        };
        // Bevel: light top/left, dark bottom/right.
        let (light, dark) = (theme::rgb(0xf5f5f5), theme::rgb(0x808080));
        theme::bevel(ui.painter(), face_outer, light, dark);
        ui.painter()
            .rect_filled(face_outer.shrink(2.0), 0.0, theme::rgb(0xc0c0c0));
        ctx.assets
            .image_fit(ui.painter(), face_image, face_outer.shrink(3.0));
        if face_resp.clicked() {
            let difficulty = self.difficulty;
            self.reset(difficulty);
        }
    }

    /// Draws the grid bevel and every cell.
    fn draw_grid(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx, grid: Rect, primary_down: bool) {
        draw_grid_bevel(ui, grid);
        let cells_origin = Pos2::new(grid.left() + 3.0, grid.top() + 3.0);
        for row in 0..self.rows {
            for column in 0..self.columns {
                let index = row * self.columns + column;
                let rect = Rect::from_min_size(
                    Pos2::new(
                        cells_origin.x + column as f32 * 16.0,
                        cells_origin.y + row as f32 * 16.0,
                    ),
                    Vec2::splat(16.0),
                );
                self.draw_cell_at(ui, ctx, rect, index, primary_down);
            }
        }
    }

    /// Draws and handles one cell of the grid.
    fn draw_cell_at(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &mut AppCtx,
        rect: Rect,
        index: usize,
        primary_down: bool,
    ) {
        let response = ui.interact(rect, Id::new(("mine", index)), Sense::click());
        let ceil = self.ceils[index];
        let hovering = response.hovered()
            && primary_down
            && matches!(
                ceil.state,
                CeilState::Cover | CeilState::Unknown | CeilState::Open
            );
        let open_look = matches!(
            ceil.state,
            CeilState::Open | CeilState::Mine | CeilState::Die | CeilState::MisFlagged
        ) || hovering;
        draw_cell(ui, ctx.assets, rect, &ceil, open_look);

        if response.secondary_clicked() {
            self.change_ceil_state(index);
            return;
        }
        if !response.clicked() {
            return;
        }
        match ceil.state {
            CeilState::Open => self.chord(index),
            _ => self.open_ceil(index),
        }
    }
}

impl Default for Minesweeper {
    /// Opens the beginner board the shell shows at launch.
    fn default() -> Self {
        Self::new()
    }
}

impl XpApp for Minesweeper {
    /// The window is exactly large enough for the board plus the score panel.
    fn natural_size(&self) -> Option<Vec2> {
        let (grid_width, grid_height) = self.grid_size();
        // Content is `grid_height + 72`; the chrome then adds the 28px title bar
        // and the 3px bottom padding. Width keeps a little slack so
        // "Minesweeper" (bold 12) is not ellipsized in the three-button title
        // bar.
        let width = (grid_width + 19.0).max(175.0);
        Some(Vec2::new(
            width,
            grid_height + 72.0 + theme::TITLEBAR_H + 3.0,
        ))
    }

    /// Paints the options bar, the score panel and the grid.
    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut AppCtx) {
        self.advance_clock();

        let content = ctx.content_rect;
        let (grid_width, grid_height) = self.grid_size();

        let options = Rect::from_min_size(content.min, Vec2::new(content.width(), 20.0));
        ui.painter().rect_filled(options, 0.0, theme::rgb(0xece9d8));

        let menus = self.menus();
        if let Some(item) = menu::menu_bar(ui, ctx.assets, &mut self.dropdown, &menus, 20.0) {
            self.apply_menu_choice(&item, ctx);
        }

        let panel = Rect::from_min_size(
            Pos2::new(options.left(), options.bottom()),
            Vec2::new(grid_width + 13.0, grid_height + 52.0),
        );
        draw_panel_bevel(ui, panel);

        let primary_down = ui.ctx().input(|i| i.pointer.primary_down());
        let score = Rect::from_min_size(
            Pos2::new(panel.left() + 8.0, panel.top() + 8.0),
            Vec2::new(grid_width, 34.0),
        );
        self.draw_score_bar(ui, ctx, score, panel, primary_down);

        let grid = Rect::from_min_size(
            Pos2::new(panel.left() + 8.0, score.bottom() + 5.0),
            Vec2::new(grid_width, grid_height),
        );
        self.draw_grid(ui, ctx, grid, primary_down);
    }
}

impl Minesweeper {
    /// Adds the seconds that have passed since the last frame to the display.
    ///
    /// Only the whole seconds are banked, so the timer survives the many frames
    /// that fall short of a full second.
    fn advance_clock(&mut self) {
        if self.status != Status::Started {
            return;
        }
        let elapsed = self.last_tick.elapsed().as_secs() as u32;
        if elapsed == 0 {
            return;
        }
        self.seconds += elapsed;
        self.last_tick = Instant::now();
    }
}

/// Paints the raised body of the score panel and the sunken well around the grid.
fn draw_panel_bevel(ui: &egui::Ui, panel: Rect) {
    ui.painter().rect_filled(panel, 0.0, theme::rgb(0xc0c0c0));
    ui.painter().rect_filled(
        Rect::from_min_size(panel.min, Vec2::new(3.0, panel.height())),
        0.0,
        theme::rgb(0xf5f5f5),
    );
    ui.painter().rect_filled(
        Rect::from_min_size(panel.min, Vec2::new(panel.width(), 3.0)),
        0.0,
        theme::rgb(0xf5f5f5),
    );
}

/// Paints the grid's four bevel bars: dark top/left, light bottom/right.
fn draw_grid_bevel(ui: &egui::Ui, grid: Rect) {
    ui.painter().rect_filled(
        Rect::from_min_size(grid.min, Vec2::new(3.0, grid.height())),
        0.0,
        theme::rgb(0x808080),
    );
    ui.painter().rect_filled(
        Rect::from_min_size(grid.min, Vec2::new(grid.width(), 3.0)),
        0.0,
        theme::rgb(0x808080),
    );
    ui.painter().rect_filled(
        Rect::from_min_size(
            Pos2::new(grid.right() - 3.0, grid.top()),
            Vec2::new(3.0, grid.height()),
        ),
        0.0,
        theme::rgb(0xf5f5f5),
    );
    ui.painter().rect_filled(
        Rect::from_min_size(
            Pos2::new(grid.left(), grid.bottom() - 3.0),
            Vec2::new(grid.width(), 3.0),
        ),
        0.0,
        theme::rgb(0xf5f5f5),
    );
}

/// Paints one cell: opened cells are flat with a dark top/left edge, covered
/// cells are raised with a light top/left edge.
fn draw_cell(
    ui: &egui::Ui,
    assets: &mut crate::ui::assets::Assets,
    rect: Rect,
    ceil: &Ceil,
    open_look: bool,
) {
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, theme::rgb(0xc0c0c0));
    if open_look {
        painter.line_segment(
            [rect.left_top(), rect.right_top()],
            egui::Stroke::new(1.0, theme::rgb(0x808080)),
        );
        painter.line_segment(
            [rect.left_top(), rect.left_bottom()],
            egui::Stroke::new(1.0, theme::rgb(0x808080)),
        );
    } else {
        painter.line_segment(
            [rect.left_top(), rect.right_top()],
            egui::Stroke::new(2.0, theme::rgb(0xf5f5f5)),
        );
        painter.line_segment(
            [rect.left_top(), rect.left_bottom()],
            egui::Stroke::new(2.0, theme::rgb(0xf5f5f5)),
        );
        painter.line_segment(
            [rect.right_top(), rect.right_bottom()],
            egui::Stroke::new(2.0, theme::rgb(0x808080)),
        );
        painter.line_segment(
            [rect.left_bottom(), rect.right_bottom()],
            egui::Stroke::new(2.0, theme::rgb(0x808080)),
        );
    }

    if let Some(path) = cell_image(ceil) {
        // Images are drawn at their intrinsic size, anchored top-left.
        if let Some(size) = assets.size(ui.ctx(), path) {
            let draw = Rect::from_min_size(rect.min, size);
            assets.image(ui.painter(), path, draw);
        }
    }
}

/// The sprite a cell shows, or `None` for a covered cell with no mark.
fn cell_image(ceil: &Ceil) -> Option<&'static str> {
    match ceil.state {
        CeilState::Flag => Some("minesweeper/flag.png"),
        CeilState::MisFlagged => Some("minesweeper/misflagged.png"),
        CeilState::Mine => Some("minesweeper/mine-ceil.png"),
        CeilState::Die => Some("minesweeper/mine-death.png"),
        CeilState::Unknown => Some("minesweeper/question.png"),
        CeilState::Open => number_image(ceil.mines_around),
        CeilState::Cover => None,
    }
}

/// The digit sprite for an opened cell's neighbour count.
fn number_image(mines_around: i32) -> Option<&'static str> {
    match mines_around {
        0 => Some("empty.png"),
        1 => Some("minesweeper/open1.png"),
        2 => Some("minesweeper/open2.png"),
        3 => Some("minesweeper/open3.png"),
        4 => Some("minesweeper/open4.png"),
        5 => Some("minesweeper/open5.png"),
        6 => Some("minesweeper/open6.png"),
        7 => Some("minesweeper/open7.png"),
        8 => Some("minesweeper/open8.png"),
        _ => None,
    }
}

/// Paints the three-digit counter, with a leading minus sign when negative.
fn draw_digits(ui: &egui::Ui, assets: &mut crate::ui::assets::Assets, rect: Rect, number: i32) {
    // White bevel on the right/bottom of the display.
    ui.painter().line_segment(
        [rect.right_top(), rect.right_bottom()],
        egui::Stroke::new(1.0, Color32::WHITE),
    );
    ui.painter().line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        egui::Stroke::new(1.0, Color32::WHITE),
    );

    let digit_size = assets
        .size(ui.ctx(), "minesweeper/digit0.png")
        .unwrap_or(Vec2::new(13.0, 23.0));

    let (negative, digits) = counter_digits(number);
    let count = digits.len() as f32 + if negative { 1.0 } else { 0.0 };
    let mut x = rect.right() - count * digit_size.x;
    if negative {
        let draw = Rect::from_min_size(Pos2::new(x, rect.top()), digit_size);
        assets.image(ui.painter(), "minesweeper/digit-.png", draw);
        x += digit_size.x;
    }
    for digit in digits {
        let draw = Rect::from_min_size(Pos2::new(x, rect.top()), digit_size);
        assets.image(ui.painter(), digit_path(digit), draw);
        x += digit_size.x;
    }
}

/// Splits a counter value into its sign and at most three digits.
///
/// Negative counters are capped at 99 and positives at 999, matching the
/// original's three-character display.
fn counter_digits(number: i32) -> (bool, Vec<u32>) {
    if number < 0 {
        let magnitude = ((-number) % 100) as u32;
        let text = format!("{magnitude:02}");
        (true, text.chars().filter_map(|c| c.to_digit(10)).collect())
    } else {
        let value = number.min(999) as u32;
        let text = format!("{value:03}");
        (false, text.chars().filter_map(|c| c.to_digit(10)).collect())
    }
}

/// The sprite for one digit of the counter.
fn digit_path(digit: u32) -> &'static str {
    match digit {
        0 => "minesweeper/digit0.png",
        1 => "minesweeper/digit1.png",
        2 => "minesweeper/digit2.png",
        3 => "minesweeper/digit3.png",
        4 => "minesweeper/digit4.png",
        5 => "minesweeper/digit5.png",
        6 => "minesweeper/digit6.png",
        7 => "minesweeper/digit7.png",
        8 => "minesweeper/digit8.png",
        _ => "minesweeper/digit9.png",
    }
}

/// Seeds the xorshift generator from the wall clock, forced odd so it can never
/// be the all-zero fixed point.
fn seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9e3779b97f4a7c15)
        | 1
}

/// Steps the xorshift generator and returns its new value.
fn next_rand(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}
