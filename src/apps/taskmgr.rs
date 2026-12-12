//! Windows Task Manager (`taskmgr.exe`).
//!
//! The window is the XP SP2 Task Manager, transcribed from the real dialog: the
//! `File Options View Windows Help` menu bar, the five tabs
//! (**Applications**, **Processes**, **Performance**, **Networking**, **Users**),
//! the two Performance graph boxes (`CPU Usage` / `PF Usage`) drawn as a black
//! field with a dotted green grid, the `Totals` / `Physical Memory (K)` /
//! `Kernel Memory (K)` panels, and the status bar under the list tabs
//! (`Processes: N   CPU Usage: X%   Commit Charge: N / N K`).
//!
//! Unlike the original, which reads the Win32 performance counters, this port
//! reads the **real host**:
//!
//! | Shown | Source |
//! |---|---|
//! | Process list (PID, name, memory, threads) | `/proc/<pid>/stat` and `/proc/<pid>/statm` |
//! | Owner filter ("Show processes from all users") | `/proc/<pid>` file owner vs `/proc/self` |
//! | CPU Usage graph | `cpu` line of `/proc/stat`, sampled once per update interval |
//! | PF Usage graph | `MemTotal` / `MemAvailable` of `/proc/meminfo` |
//! | Physical Memory (Total, Available, System Cache) | `MemTotal`, `MemAvailable`, `Cached` |
//! | Kernel Memory (Total, Paged, Nonpaged) | `Slab`, `SReclaimable` — Linux's closest kernel figures |
//!
//! Two rows the original has no equivalent for are deliberately omitted rather
//! than faked: `Handles` in the Totals panel, and the whole **Networking** tab,
//! which shows its authentic empty state ("No network adapters are installed on
//! this computer." — a Wine prefix here has no Windows adapter to report).
//! The **Applications** tab lists the shell's standard windows as `Running`; the
//! shell does not expose its live window list to an applet, so End Task and
//! Switch To explain that the shell owns those windows instead of pretending to
//! close them, while **New Task...** opens the real `Run` dialog ([`AppCtx::launch`]).
//!
//! Every read of `/proc` is best-effort: a process that exits mid-scan is skipped,
//! and nothing here allocates unbounded or panics on unreadable entries.

use std::collections::VecDeque;
use std::os::unix::fs::MetadataExt;
use std::time::{Duration, Instant};

use egui::{
    Align2, Color32, FontId, Id, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, Vec2,
};

use crate::apps::{AppCtx, XpApp};
use crate::ui::fonts;
use crate::ui::theme;

/// The caption the shell registers.
pub const WINDOW_TITLE: &str = "Windows Task Manager";
/// The XP Task Manager icon; the closest bundled `windowsIcons` graphic.
pub const WINDOW_ICON: &str = "windowsIcons/windows.png";

/// XP's Task Manager opens about this wide (`wm.setSize` equivalent).
pub const WINDOW_WIDTH: f32 = 400.0;
/// XP's Task Manager opens about this tall.
pub const WINDOW_HEIGHT: f32 = 440.0;

/// Rows of the menu bar, with the items each drops down.
const MENUS: [(&str, &[&str]); 5] = [
    ("File", &["New Task (Run...)", "Exit Task Manager"]),
    (
        "Options",
        &["Always On Top", "Minimize On Use", "Hide When Minimized"],
    ),
    (
        "View",
        &[
            "Refresh Now",
            "Update Speed: High",
            "Update Speed: Normal",
            "Update Speed: Low",
            "Update Speed: Paused",
            "Select Columns...",
        ],
    ),
    (
        "Windows",
        &[
            "Tile Horizontally",
            "Tile Vertically",
            "Minimize",
            "Maximize",
        ],
    ),
    (
        "Help",
        &["Task Manager Help Topics", "About Windows Task Manager"],
    ),
];

/// Height of the menu bar, in pixels.
const MENU_H: f32 = 20.0;
/// Height of the tab strip, in pixels.
const TAB_H: f32 = 22.0;
/// Height of the status bar, in pixels.
const STATUS_H: f32 = 20.0;

/// How many samples the graphs keep (one per update interval).
const GRAPH_POINTS: usize = 60;

/// Columns of dots in the graph grid, like the original.
const GRID_COLS: usize = 8;
/// Rows of dots in the graph grid, like the original.
const GRID_ROWS: usize = 6;

/// The five tabs, in the order the original shows them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    /// The shell's window list.
    Applications,
    /// The host process list read from `/proc`.
    Processes,
    /// CPU and page-file graphs plus the memory panels.
    Performance,
    /// The authentic "no adapters" empty state.
    Networking,
    /// The logged-on account.
    Users,
}

impl Tab {
    /// The caption drawn on the tab and used as its interaction id.
    fn label(self) -> &'static str {
        match self {
            Self::Applications => "Applications",
            Self::Processes => "Processes",
            Self::Performance => "Performance",
            Self::Networking => "Networking",
            Self::Users => "Users",
        }
    }
}

/// The five tabs in presentation order.
const TABS: [Tab; 5] = [
    Tab::Applications,
    Tab::Processes,
    Tab::Performance,
    Tab::Networking,
    Tab::Users,
];

/// One running process, as `/proc` reports it.
#[derive(Clone)]
struct Proc {
    /// The process id, also the tie-breaker when sorting by memory.
    pid: u32,
    /// The command name from `/proc/<pid>/stat`, already truncated by the kernel.
    name: String,
    /// Number of threads, field 20 of `stat`.
    threads: u32,
    /// Resident set size in KB (`statm` field 2, in 4 KiB pages).
    mem_kb: u64,
    /// Owned by the logged-on user rather than by root/system services.
    mine: bool,
}

/// One task on the Applications tab.
struct TaskRow {
    /// Window caption the shell would show.
    name: &'static str,
    /// XP's Not Responding / Running state; always `Running` here.
    status: &'static str,
}

/// One machine sample, taken every update interval.
#[derive(Clone, Copy, Default)]
struct Sample {
    /// Aggregate CPU busy percentage since the previous sample.
    cpu_percent: f32,
    /// Page-file usage percentage, derived from memory in use.
    pf_percent: f32,
    /// `MemTotal`.
    total_kb: u64,
    /// `MemAvailable`.
    available_kb: u64,
    /// `Cached`.
    cache_kb: u64,
    /// `Slab`: every kernel object page.
    slab_kb: u64,
    /// `SReclaimable`: the part of the slab the kernel can hand back.
    reclaimable_kb: u64,
    /// Total threads across every process seen.
    threads: u32,
    /// How many processes the scan produced.
    processes: usize,
}

/// An open menu, by index into [`MENUS`]; `None` when the bar is idle.
type OpenMenu = Option<usize>;

/// The Task Manager applet.
pub struct TaskManager {
    /// The active tab.
    tab: Tab,
    /// The tasks the Applications tab lists (see the module docs).
    tasks: Vec<TaskRow>,
    /// Selected row on the Applications tab.
    selected_task: Option<usize>,
    /// The host process list, biggest resident set first.
    procs: Vec<Proc>,
    /// Selected row on the Processes tab, as an index into the visible list.
    selected_proc: Option<usize>,
    /// Whether the Processes tab lists every user's processes.
    show_all_users: bool,
    /// `/proc/stat` counters from the previous sample, for the CPU delta.
    prev_busy: u64,
    /// All `/proc/stat` counters from the previous sample.
    prev_total: u64,
    /// The figures currently drawn.
    sample: Sample,
    /// CPU history, oldest first, capped at [`GRAPH_POINTS`].
    cpu_history: VecDeque<f32>,
    /// Page-file history, oldest first, capped at [`GRAPH_POINTS`].
    pf_history: VecDeque<f32>,
    /// When the last sample was taken; `None` forces one on the next frame.
    last_sample: Option<Instant>,
    /// Update Speed, in milliseconds; zero means Paused.
    speed_ms: u64,
    /// The open menu, if any.
    menu: OpenMenu,
    /// The About dialog (Help ▸ About Windows Task Manager).
    about: bool,
    /// Set by the menu commands that open the `Run` dialog; drained by `ui`
    /// into [`AppCtx::launch`], which is how an applet asks the shell to start
    /// another program.
    run_requested: bool,
    /// The status-bar override; empty means compute the tab's default text.
    status: String,
}

impl Default for TaskManager {
    /// Builds the applet with the shell's standard task list and one sample.
    fn default() -> Self {
        let mut app = Self {
            tab: Tab::Applications,
            tasks: initial_tasks(),
            selected_task: None,
            procs: Vec::new(),
            selected_proc: None,
            show_all_users: false,
            prev_busy: 0,
            prev_total: 0,
            sample: Sample::default(),
            cpu_history: VecDeque::new(),
            pf_history: VecDeque::new(),
            last_sample: None,
            speed_ms: 1000,
            menu: None,
            about: false,
            run_requested: false,
            status: String::new(),
        };
        app.sample_now();
        app
    }
}

/// The tasks shown for a freshly booted desktop, matching the original's list.
fn initial_tasks() -> Vec<TaskRow> {
    vec![
        TaskRow {
            name: "WineXP Desktop",
            status: "Running",
        },
        TaskRow {
            name: "My Computer",
            status: "Running",
        },
        TaskRow {
            name: "Internet Explorer",
            status: "Running",
        },
        TaskRow {
            name: "Minesweeper",
            status: "Running",
        },
        TaskRow {
            name: "Winamp",
            status: "Running",
        },
    ]
}

impl XpApp for TaskManager {
    /// Task Manager is a fixed-size dialog.
    fn natural_size(&self) -> Option<Vec2> {
        Some(Vec2::new(WINDOW_WIDTH, WINDOW_HEIGHT))
    }

    /// Draws one frame: sample, chrome, the active tab, then the status bar.
    fn ui(&mut self, ui: &mut Ui, ctx: &mut AppCtx) {
        let area = ctx.content_rect;
        let painter = ui.painter().clone();

        self.resample_if_due(ui);
        painter.rect_filled(area, 0.0, theme::rgb(0xece9d8));

        self.menu_bar(&painter, ui, area);
        let strip = tab_strip_rect(area);
        self.tabs(&painter, ui, strip);

        let panel = content_panel_rect(area, strip);
        paint_content_panel(&painter, panel);
        self.draw_active_tab(&painter, ui, panel);

        self.status_bar(&painter, area);
        if self.about {
            self.about_box(&painter, ui, area);
        }
        self.drain_run_request(ctx);
    }
}

/// The strip the five tabs are drawn into.
fn tab_strip_rect(area: Rect) -> Rect {
    Rect::from_min_size(
        Pos2::new(area.left(), area.top() + MENU_H),
        Vec2::new(area.width(), TAB_H),
    )
}

/// The white body shared by every tab.
fn content_panel_rect(area: Rect, strip: Rect) -> Rect {
    Rect::from_min_max(
        Pos2::new(area.left() + 2.0, strip.bottom()),
        Pos2::new(area.right() - 2.0, area.bottom() - STATUS_H),
    )
}

/// Draws the sunken white body every tab paints into.
fn paint_content_panel(painter: &Painter, panel: Rect) {
    painter.rect_filled(panel, 0.0, Color32::WHITE);
    painter.rect_stroke(
        panel,
        0.0,
        Stroke::new(1.0, theme::rgb(0x8f8f7e)),
        StrokeKind::Inside,
    );
}

impl TaskManager {
    /// Takes a sample when the Update Speed interval has elapsed.
    ///
    /// Also requests a repaint so the graphs advance while the user is idle;
    /// a paused speed does neither.
    fn resample_if_due(&mut self, ui: &Ui) {
        if self.speed_ms == 0 {
            return;
        }
        let due = self
            .last_sample
            .map(|last| last.elapsed() >= Duration::from_millis(self.speed_ms))
            .unwrap_or(true);
        if due {
            self.sample_now();
        }
        ui.ctx()
            .request_repaint_after(Duration::from_millis(self.speed_ms));
    }

    /// Turns a queued "open Run" request into a shell launch.
    fn drain_run_request(&mut self, ctx: &mut AppCtx) {
        if !self.run_requested {
            return;
        }
        self.run_requested = false;
        ctx.launch.push("Run...".to_owned());
    }

    /// Draws the tab selected in [`TaskManager::tab`].
    fn draw_active_tab(&mut self, painter: &Painter, ui: &mut Ui, panel: Rect) {
        match self.tab {
            Tab::Applications => self.applications(painter, ui, panel),
            Tab::Processes => self.processes(painter, ui, panel),
            Tab::Performance => self.performance(painter, panel),
            Tab::Networking => self.networking(painter, panel),
            Tab::Users => self.users(painter, panel),
        }
    }
}

// ---- sampling (the real host) ------------------------------------------------

impl TaskManager {
    /// Reads `/proc` once and stores the figures the tabs draw.
    fn sample_now(&mut self) {
        self.last_sample = Some(Instant::now());
        let cpu_percent = self.sample_cpu();
        let memory = read_memory();
        let pf_percent = page_file_percent(&memory, self.sample.pf_percent);
        let (procs, threads) = scan_processes();
        self.store_sample(cpu_percent, pf_percent, memory, procs, threads);
    }

    /// Computes CPU busy percentage from `/proc/stat`, advancing the deltas.
    ///
    /// Returns the previous value when the counters are unreadable or did not
    /// move, so the graph holds its last point instead of dropping to zero.
    fn sample_cpu(&mut self) -> f32 {
        let Ok(text) = std::fs::read_to_string("/proc/stat") else {
            return self.sample.cpu_percent;
        };
        let Some(line) = text.lines().next().filter(|line| line.starts_with("cpu ")) else {
            return self.sample.cpu_percent;
        };
        let values: Vec<u64> = line
            .split_whitespace()
            .skip(1)
            .filter_map(|field| field.parse().ok())
            .collect();

        // user nice system idle iowait irq softirq steal …
        let idle = values.get(3).copied().unwrap_or(0) + values.get(4).copied().unwrap_or(0);
        let total: u64 = values.iter().sum();
        let busy = total.saturating_sub(idle);
        let busy_delta = busy.saturating_sub(self.prev_busy);
        let total_delta = total.saturating_sub(self.prev_total);

        let cpu_percent = if total_delta == 0 {
            self.sample.cpu_percent
        } else {
            (busy_delta as f32 / total_delta as f32 * 100.0).clamp(0.0, 100.0)
        };
        self.prev_busy = busy;
        self.prev_total = total;
        cpu_percent
    }

    /// Stores one sample, appends it to the graphs and clamps the selection.
    fn store_sample(
        &mut self,
        cpu_percent: f32,
        pf_percent: f32,
        memory: Memory,
        procs: Vec<Proc>,
        threads: u32,
    ) {
        self.sample = Sample {
            cpu_percent,
            pf_percent,
            total_kb: memory.total_kb,
            available_kb: memory.available_kb,
            cache_kb: memory.cache_kb,
            slab_kb: memory.slab_kb,
            reclaimable_kb: memory.reclaimable_kb,
            threads,
            processes: procs.len(),
        };
        self.procs = procs;
        push_history(&mut self.cpu_history, cpu_percent);
        push_history(&mut self.pf_history, pf_percent);
        self.clamp_process_selection();
    }

    /// Drops a process selection that no longer points at a visible row.
    fn clamp_process_selection(&mut self) {
        let Some(selected) = self.selected_proc else {
            return;
        };
        if selected >= self.visible_process_count() {
            self.selected_proc = None;
        }
    }

    /// The processes the current "Show processes from all users" setting lists.
    /// Owned rows, so the caller can mutate the selection while drawing them.
    fn visible_procs(&self) -> Vec<Proc> {
        self.procs
            .iter()
            .filter(|proc_| self.show_all_users || proc_.mine)
            .cloned()
            .collect()
    }

    /// How many rows the Processes tab would list right now.
    fn visible_process_count(&self) -> usize {
        if self.show_all_users {
            self.procs.len()
        } else {
            self.procs.iter().filter(|proc_| proc_.mine).count()
        }
    }
}

/// Percent of physical memory in use, or `fallback` when memory is unknown.
fn page_file_percent(memory: &Memory, fallback: f32) -> f32 {
    if memory.total_kb == 0 {
        return fallback;
    }
    let used = memory.total_kb.saturating_sub(memory.available_kb);
    (used as f32 / memory.total_kb as f32 * 100.0).clamp(0.0, 100.0)
}

/// The `/proc/meminfo` fields this port uses.
#[derive(Default)]
struct Memory {
    /// `MemTotal`, in KiB.
    total_kb: u64,
    /// `MemAvailable`, or `MemFree` on kernels that predate it.
    available_kb: u64,
    /// `Cached`, the disk cache the kernel can drop.
    cache_kb: u64,
    /// `Slab`, every kernel object page.
    slab_kb: u64,
    /// `SReclaimable`, the reclaimable part of `Slab`.
    reclaimable_kb: u64,
}

impl Memory {
    /// Parses the `/proc/meminfo` keys this port needs, ignoring the rest.
    fn parse(text: &str) -> Self {
        let mut memory = Self::default();
        for line in text.lines() {
            let Some((key, rest)) = line.split_once(':') else {
                continue;
            };
            let value = rest
                .split_whitespace()
                .next()
                .and_then(|field| field.parse::<u64>().ok())
                .unwrap_or(0);
            memory.apply(key.trim(), value);
        }
        memory
    }

    /// Applies one meminfo key; unknown keys are deliberately ignored.
    fn apply(&mut self, key: &str, value: u64) {
        match key {
            "MemTotal" => self.total_kb = value,
            "MemAvailable" => self.available_kb = value,
            // Very old kernels have no MemAvailable; free + cached is close.
            "MemFree" => self.available_kb = self.available_kb.max(value),
            "Cached" => self.cache_kb = value,
            "Slab" => self.slab_kb = value,
            "SReclaimable" => self.reclaimable_kb = value,
            _ => {}
        }
    }
}

/// Reads and parses `/proc/meminfo`; a failed read yields zeroes.
fn read_memory() -> Memory {
    std::fs::read_to_string("/proc/meminfo")
        .map(|text| Memory::parse(&text))
        .unwrap_or_default()
}

/// Walks `/proc` and returns every readable process plus the thread total.
///
/// Processes that exit mid-scan are skipped rather than reported as errors:
/// a Task Manager that failed because one process vanished would be useless.
fn scan_processes() -> (Vec<Proc>, u32) {
    let my_uid = current_uid();
    let mut procs = Vec::new();
    let mut threads = 0u32;

    let Ok(entries) = std::fs::read_dir("/proc") else {
        return (procs, threads);
    };
    for entry in entries.flatten() {
        let Some(pid) = numeric_pid(&entry) else {
            continue;
        };
        let Some(proc_) = read_process(pid, entry.path().as_path(), my_uid) else {
            continue;
        };
        threads = threads.saturating_add(proc_.threads);
        procs.push(proc_);
    }

    // Biggest first, the ordering the Processes tab's Memory column implies.
    procs.sort_by(|a, b| b.mem_kb.cmp(&a.mem_kb).then(a.pid.cmp(&b.pid)));
    (procs, threads)
}

/// The pid in a `/proc` directory name, or `None` for non-process entries.
fn numeric_pid(entry: &std::fs::DirEntry) -> Option<u32> {
    entry
        .file_name()
        .to_str()
        .and_then(|name| name.parse::<u32>().ok())
}

/// Reads one process, returning `None` when it exited or is unreadable.
fn read_process(pid: u32, path: &std::path::Path, my_uid: Option<u32>) -> Option<Proc> {
    let stat = std::fs::read_to_string(path.join("stat")).ok()?;
    let (name, tail) = split_stat(&stat)?;
    // Field 20 (1-based) is `num_threads`, i.e. index 17 once the first two
    // fields are stripped with the comm.
    let threads = tail
        .get(17)
        .and_then(|field| field.parse::<u32>().ok())
        .unwrap_or(0);
    Some(Proc {
        pid,
        name,
        threads,
        mem_kb: resident_kb(path),
        mine: owner_matches(path, my_uid),
    })
}

/// Resident set size in KB, from `statm` field 2 (4 KiB pages).
fn resident_kb(path: &std::path::Path) -> u64 {
    std::fs::read_to_string(path.join("statm"))
        .ok()
        .and_then(|text| text.split_whitespace().nth(1)?.parse::<u64>().ok())
        .map(|pages| pages * 4)
        .unwrap_or(0)
}

/// Whether the process directory is owned by the logged-on user.
fn owner_matches(path: &std::path::Path, my_uid: Option<u32>) -> bool {
    let Some(uid) = my_uid else {
        return false;
    };
    std::fs::metadata(path)
        .map(|meta| meta.uid() == uid)
        .unwrap_or(false)
}

/// The uid of the shell process, the baseline for the owner filter.
fn current_uid() -> Option<u32> {
    std::fs::metadata("/proc/self").ok().map(|meta| meta.uid())
}

/// Splits `/proc/<pid>/stat` into the process name and its remaining fields.
///
/// `comm` is parenthesised and may itself contain spaces or parentheses, so the
/// name is taken between the first `(` and the **last** `)`.
fn split_stat(stat: &str) -> Option<(String, Vec<&str>)> {
    let open = stat.find('(')?;
    let close = stat.rfind(')')?;
    if close <= open {
        return None;
    }
    let name = stat[open + 1..close].to_owned();
    let tail = stat[close + 1..].split_whitespace().collect();
    Some((name, tail))
}

/// Appends one graph point, keeping the history at [`GRAPH_POINTS`] entries.
fn push_history(history: &mut VecDeque<f32>, value: f32) {
    history.push_back(value.clamp(0.0, 100.0));
    while history.len() > GRAPH_POINTS {
        history.pop_front();
    }
}

// ---- chrome ------------------------------------------------------------------

impl TaskManager {
    /// Draws the menu bar and, when one is open, its drop-down.
    fn menu_bar(&mut self, painter: &Painter, ui: &mut Ui, area: Rect) {
        let bar = Rect::from_min_size(area.min, Vec2::new(area.width(), MENU_H));
        theme::vgrad(painter, bar, theme::rgb(0xf7f7f4), theme::rgb(0xdedfd7));
        self.draw_menu_labels(painter, ui, bar);

        let Some(index) = self.menu else {
            return;
        };
        if let Some(row) = self.draw_menu_popup(painter, ui, bar, index) {
            self.menu = None;
            self.choose_menu_item(index, row);
        }
    }

    /// Paints the five labels, opening or closing a menu when one is clicked.
    fn draw_menu_labels(&mut self, painter: &Painter, ui: &mut Ui, bar: Rect) {
        let font = FontId::proportional(11.0);
        let mut x = bar.left() + 2.0;
        let mut clicked = None;

        for (index, (label, _)) in MENUS.iter().enumerate() {
            let width = measure(ui, label, &font) + 14.0;
            let rect = Rect::from_min_size(Pos2::new(x, bar.top()), Vec2::new(width, MENU_H));
            let response = ui.interact(rect, Id::new(("tm-menu", index)), Sense::click());
            let open = self.menu == Some(index);
            if open || response.hovered() {
                paint_menu_label_background(painter, rect, open);
            }
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                *label,
                font.clone(),
                if open { Color32::WHITE } else { Color32::BLACK },
            );
            if response.clicked() {
                clicked = Some(index);
            }
            x += width;
        }

        if let Some(index) = clicked {
            self.menu = (self.menu != Some(index)).then_some(index);
        }
    }

    /// Draws one open drop-down and returns the clicked row, if any.
    fn draw_menu_popup(
        &self,
        painter: &Painter,
        ui: &mut Ui,
        bar: Rect,
        index: usize,
    ) -> Option<usize> {
        let items = MENUS[index].1;
        let font = FontId::proportional(11.0);
        let item_h = 19.0;
        let width = items
            .iter()
            .map(|item| measure(ui, item, &font) + 44.0)
            .fold(120.0_f32, f32::max);
        let origin = Pos2::new(menu_origin_x(ui, bar, index), bar.bottom());
        let menu_rect =
            Rect::from_min_size(origin, Vec2::new(width, item_h * items.len() as f32 + 4.0));

        paint_popup_frame(painter, menu_rect);
        let mut chosen = None;
        for (row, item) in items.iter().enumerate() {
            let rect = popup_row_rect(menu_rect, row, item_h);
            let response = ui.interact(rect, Id::new(("tm-item", index, row)), Sense::click());
            paint_popup_row(painter, rect, item, response.hovered(), &font);
            if response.clicked() {
                chosen = Some(row);
            }
        }
        chosen
    }

    /// Runs the command a menu row stands for.
    fn choose_menu_item(&mut self, menu: usize, row: usize) {
        let item = MENUS
            .get(menu)
            .and_then(|(_, items)| items.get(row))
            .copied();
        match menu {
            0 => self.file_command(item),
            1 => self.options_command(item),
            2 => self.view_command(item),
            3 => self.windows_command(item),
            4 => self.help_command(item),
            _ => {}
        }
    }

    /// File: only New Task does something; the shell owns this window.
    fn file_command(&mut self, item: Option<&str>) {
        match item {
            Some("New Task (Run...)") => {
                self.run_requested = true;
                self.status = "Opening the Run dialog...".to_owned();
            }
            Some(_) => {
                self.status =
                    "The shell owns this window; close it from the desktop to exit.".to_owned();
            }
            None => {}
        }
    }

    /// Options: the toggles have no meaning without a shell API, and say so.
    fn options_command(&mut self, item: Option<&str>) {
        match item {
            Some("Always On Top") => {
                self.status = "Always On Top is always on in WineXP.".to_owned();
            }
            Some("Minimize On Use") => {
                self.status = concat!(
                    "Minimize On Use is not available: ",
                    "the shell has no minimize API for applets."
                )
                .to_owned();
            }
            Some(_) => {
                self.status = "The shell already hides the applet with the desktop.".to_owned();
            }
            None => {}
        }
    }

    /// View: refresh and the four update speeds.
    fn view_command(&mut self, item: Option<&str>) {
        match item {
            Some("Refresh Now") => {
                self.sample_now();
                self.status = "Refreshed.".to_owned();
            }
            Some("Update Speed: High") => self.set_speed(500),
            Some("Update Speed: Normal") => self.set_speed(1000),
            Some("Update Speed: Low") => self.set_speed(4000),
            Some("Update Speed: Paused") => {
                self.speed_ms = 0;
                self.status = "Update Speed: Paused.".to_owned();
            }
            Some(_) | None => {
                self.status =
                    "Select Columns... is not available: the columns shown are fixed by this port."
                        .to_owned();
            }
        }
    }

    /// Windows: the shell owns window placement, so explain rather than pretend.
    fn windows_command(&mut self, item: Option<&str>) {
        match item {
            Some("Minimize") | Some("Maximize") => {
                self.status = "The shell's window buttons do that on the window itself.".to_owned();
            }
            Some(_) | None => {
                self.status = "The shell tiles Windows XP windows, not these columns.".to_owned();
            }
        }
    }

    /// Help: About opens the dialog, topics are not installed.
    fn help_command(&mut self, item: Option<&str>) {
        match item {
            Some("About Windows Task Manager") => self.about = true,
            Some(_) | None => {
                self.status =
                    "Help topics are not installed. This is a Rust port of the Windows XP tool."
                        .to_owned();
            }
        }
    }

    /// Sets the refresh interval and reports the matching XP speed name.
    fn set_speed(&mut self, milliseconds: u64) {
        self.speed_ms = milliseconds;
        self.status = format!("Update Speed: {}.", speed_name(milliseconds));
    }

    /// Draws the five tabs and switches when one is clicked.
    fn tabs(&mut self, painter: &Painter, ui: &mut Ui, strip: Rect) {
        painter.rect_filled(strip, 0.0, theme::rgb(0xece9d8));
        let font = FontId::proportional(11.0);
        let mut x = strip.left() + 2.0;

        for tab in TABS {
            let width = measure(ui, tab.label(), &font) + 18.0;
            let rect =
                Rect::from_min_size(Pos2::new(x, strip.top()), Vec2::new(width, strip.height()));
            let response = ui.interact(rect, Id::new(("tm-tab", tab.label())), Sense::click());
            if response.clicked() {
                self.tab = tab;
            }
            paint_tab(painter, rect, tab.label(), self.tab == tab, &font);
            x += width + 2.0;
        }
    }

    /// Draws the status bar: the applet's message, or the tab's own figures.
    fn status_bar(&self, painter: &Painter, area: Rect) {
        let bar = Rect::from_min_size(
            Pos2::new(area.left(), area.bottom() - STATUS_H),
            Vec2::new(area.width(), STATUS_H),
        );
        painter.rect_filled(bar, 0.0, theme::rgb(0xece9d8));
        painter.rect_stroke(
            bar,
            0.0,
            Stroke::new(1.0, theme::rgb(0x8f8f7e)),
            StrokeKind::Inside,
        );
        painter.text(
            Pos2::new(bar.left() + 6.0, bar.center().y),
            Align2::LEFT_CENTER,
            self.status_text(),
            FontId::proportional(10.0),
            Color32::BLACK,
        );
    }

    /// The status-bar caption for the current tab, unless a command overrode it.
    fn status_text(&self) -> String {
        if !self.status.is_empty() {
            return self.status.clone();
        }
        match self.tab {
            Tab::Applications | Tab::Networking | Tab::Users => {
                format!("Processes: {}", self.sample.processes)
            }
            Tab::Processes | Tab::Performance => format!(
                "Processes: {}    CPU Usage: {:.0}%    Commit Charge: {} / {} K",
                self.sample.processes,
                self.sample.cpu_percent,
                self.sample
                    .total_kb
                    .saturating_sub(self.sample.available_kb),
                self.sample.total_kb
            ),
        }
    }
}

/// The XP name for a refresh interval.
fn speed_name(milliseconds: u64) -> &'static str {
    match milliseconds {
        500 => "High",
        1000 => "Normal",
        4000 => "Low",
        _ => "Custom",
    }
}

/// Paints the hover/open wash behind a menu label.
fn paint_menu_label_background(painter: &Painter, rect: Rect, open: bool) {
    let colour = if open {
        theme::rgb(0x316ac5)
    } else {
        theme::rgb(0xbcd4f0)
    };
    painter.rect_filled(rect, 0.0, colour);
}

/// Where a drop-down's left edge sits: under the label that opened it.
fn menu_origin_x(ui: &Ui, bar: Rect, index: usize) -> f32 {
    let font = FontId::proportional(11.0);
    bar.left()
        + 2.0
        + MENUS
            .iter()
            .take(index)
            .map(|(label, _)| measure(ui, label, &font) + 14.0)
            .sum::<f32>()
}

/// The frame and fill of an open drop-down.
fn paint_popup_frame(painter: &Painter, menu_rect: Rect) {
    painter.rect_filled(menu_rect, 0.0, theme::rgb(0xf7f7f4));
    painter.rect_stroke(
        menu_rect,
        0.0,
        Stroke::new(1.0, theme::rgb(0x8f8f7e)),
        StrokeKind::Inside,
    );
}

/// The hit rectangle of one drop-down row.
fn popup_row_rect(menu_rect: Rect, row: usize, item_h: f32) -> Rect {
    Rect::from_min_size(
        Pos2::new(
            menu_rect.left() + 2.0,
            menu_rect.top() + 2.0 + row as f32 * item_h,
        ),
        Vec2::new(menu_rect.width() - 4.0, item_h),
    )
}

/// Paints one drop-down row, washed blue while hovered.
fn paint_popup_row(painter: &Painter, rect: Rect, item: &str, hovered: bool, font: &FontId) {
    if hovered {
        painter.rect_filled(rect, 0.0, theme::rgb(0x316ac5));
    }
    painter.text(
        Pos2::new(rect.left() + 6.0, rect.center().y),
        Align2::LEFT_CENTER,
        item,
        font.clone(),
        if hovered {
            Color32::WHITE
        } else {
            Color32::BLACK
        },
    );
}

/// Paints one tab, selected or not.
fn paint_tab(painter: &Painter, rect: Rect, label: &str, active: bool, font: &FontId) {
    let (top, bottom) = if active {
        (Color32::WHITE, Color32::WHITE)
    } else {
        (theme::rgb(0xf7f7f4), theme::rgb(0xd4d0c8))
    };
    theme::vgrad(painter, rect, top, bottom);
    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, theme::rgb(0x8f8f7e)),
        StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        font.clone(),
        if active {
            Color32::BLACK
        } else {
            theme::rgb(0x3a3a3a)
        },
    );
}

// ---- tabs --------------------------------------------------------------------

impl TaskManager {
    /// Applications: the task list and the three task buttons.
    fn applications(&mut self, painter: &Painter, ui: &mut Ui, panel: Rect) {
        let buttons_h = 34.0;
        let list = Rect::from_min_max(
            panel.min,
            Pos2::new(panel.right(), panel.bottom() - buttons_h),
        );
        paint_task_header(painter, list);
        self.draw_task_rows(painter, ui, list);
        self.draw_task_buttons(ui, panel);
    }

    /// Draws the task rows, tracking the selection.
    fn draw_task_rows(&mut self, painter: &Painter, ui: &mut Ui, list: Rect) {
        let row_h = 17.0;
        let mut y = list.top() + row_h;
        for index in 0..self.tasks.len() {
            if y + row_h > list.bottom() {
                break;
            }
            let row =
                Rect::from_min_size(Pos2::new(list.left(), y), Vec2::new(list.width(), row_h));
            if ui
                .interact(row, Id::new(("tm-task", index)), Sense::click())
                .clicked()
            {
                self.selected_task = Some(index);
                self.selected_proc = None;
            }
            paint_task_row(painter, row, index, &self.tasks[index], self.selected_task);
            y += row_h;
        }
    }

    /// End Task / Switch To / New Task..., right-aligned.
    fn draw_task_buttons(&mut self, ui: &mut Ui, panel: Rect) {
        let button_w = 88.0;
        let button_y = panel.bottom() - 27.0;
        let selected = self.selected_task.is_some();
        let mut x = panel.right() - 8.0 - button_w;

        if xp_button(ui, button_rect(x, button_y, button_w), "End Task", selected).clicked() {
            self.status = format!(
                "WineXP's windows belong to the shell, so {} is not terminated from here.",
                self.selected_task_name()
            );
        }
        x -= button_w + 6.0;
        if xp_button(
            ui,
            button_rect(x, button_y, button_w),
            "Switch To",
            selected,
        )
        .clicked()
        {
            self.status = "The shell brings its own windows to the front.".to_owned();
        }
        x -= button_w + 6.0;
        if xp_button(ui, button_rect(x, button_y, button_w), "New Task...", true).clicked() {
            // The original opens the Run dialog, and so does this.
            self.run_requested = true;
            self.status = "Opening the Run dialog...".to_owned();
        }
    }

    /// The caption of the selected task, for the End Task explanation.
    fn selected_task_name(&self) -> &str {
        self.selected_task
            .and_then(|index| self.tasks.get(index))
            .map(|task| task.name)
            .unwrap_or("the selected task")
    }

    /// Processes: the real host process list.
    fn processes(&mut self, painter: &Painter, ui: &mut Ui, panel: Rect) {
        let row_h = 16.0;
        let footer_h = 26.0;
        let table = Rect::from_min_max(
            panel.min,
            Pos2::new(panel.right(), panel.bottom() - footer_h),
        );
        paint_process_header(painter, table, row_h);
        self.draw_process_rows(painter, ui, table);
        self.draw_all_users_toggle(painter, ui, panel);
    }

    /// Draws the visible process rows, tracking the selection.
    fn draw_process_rows(&mut self, painter: &Painter, ui: &mut Ui, table: Rect) {
        let row_h = 16.0;
        let visible = self.visible_procs();
        let mut y = table.top() + row_h;

        for (index, proc_) in visible.iter().enumerate() {
            if y + row_h > table.bottom() {
                break;
            }
            let row =
                Rect::from_min_size(Pos2::new(table.left(), y), Vec2::new(table.width(), row_h));
            if ui
                .interact(row, Id::new(("tm-proc", proc_.pid, index)), Sense::click())
                .clicked()
            {
                self.selected_proc = Some(index);
                self.selected_task = None;
            }
            paint_process_row(
                painter,
                row,
                table.width(),
                proc_,
                self.selected_proc == Some(index),
            );
            y += row_h;
        }

        if visible.is_empty() {
            painter.text(
                table.center(),
                Align2::CENTER_CENTER,
                "No processes to show for this user.",
                FontId::proportional(11.0),
                theme::rgba(0x000000, 140),
            );
        }
    }

    /// The "Show processes from all users" check box.
    fn draw_all_users_toggle(&mut self, painter: &Painter, ui: &mut Ui, panel: Rect) {
        let check = Rect::from_min_size(
            Pos2::new(panel.left() + 6.0, panel.bottom() - 18.0),
            Vec2::new(panel.width() - 12.0, 16.0),
        );
        let response = ui.interact(check, Id::new("tm-all-users"), Sense::click());
        draw_checkbox(
            painter,
            Rect::from_min_size(check.min, Vec2::splat(13.0)),
            self.show_all_users,
        );
        painter.text(
            Pos2::new(check.left() + 19.0, check.center().y),
            Align2::LEFT_CENTER,
            "Show processes from all users",
            FontId::proportional(11.0),
            Color32::BLACK,
        );
        if response.clicked() {
            self.show_all_users = !self.show_all_users;
            self.selected_proc = None;
        }
    }

    /// Performance: the two graphs and the three statistics panels.
    fn performance(&self, painter: &Painter, panel: Rect) {
        let (cpu_box, pf_box) = graph_boxes(panel);
        paint_graph_headings(painter, panel, pf_box, &self.sample);
        self.graph(
            painter,
            cpu_box,
            &self.cpu_history,
            "CPU Usage History",
            theme::rgb(0x00ff00),
        );
        self.graph(
            painter,
            pf_box,
            &self.pf_history,
            "Page File Usage History",
            theme::rgb(0x00ff00),
        );
        self.draw_statistics(painter, panel, cpu_box);
    }

    /// Draws Totals, Physical Memory and Kernel Memory under the graphs.
    fn draw_statistics(&self, painter: &Painter, panel: Rect, cpu_box: Rect) {
        let (totals, physical, kernel) = statistics_panels(panel, cpu_box);
        self.stat_panel(
            painter,
            totals,
            "Totals",
            &[
                ("Threads", self.sample.threads as u64),
                ("Processes", self.sample.processes as u64),
            ],
        );
        self.stat_panel(
            painter,
            physical,
            "Physical Memory (K)",
            &[
                ("Total", self.sample.total_kb),
                ("Available", self.sample.available_kb),
                ("System Cache", self.sample.cache_kb),
            ],
        );
        // Linux has no paged/nonpaged pool: `SReclaimable` is the part of the
        // slab the kernel can hand back (the closest thing to paged pool) and the
        // rest of `Slab` is the closest thing to nonpaged. Both are labelled as
        // what they are rather than dressed up as Windows figures.
        self.stat_panel(
            painter,
            kernel,
            "Kernel Memory (K)",
            &[
                ("Total", self.sample.slab_kb),
                ("Paged (reclaimable)", self.sample.reclaimable_kb),
                (
                    "Nonpaged (unreclaimable)",
                    self.sample
                        .slab_kb
                        .saturating_sub(self.sample.reclaimable_kb),
                ),
            ],
        );
    }

    /// One graph box: black field, dotted green grid, filled history curve.
    fn graph(
        &self,
        painter: &Painter,
        rect: Rect,
        history: &VecDeque<f32>,
        caption: &str,
        color: Color32,
    ) {
        paint_graph_frame(painter, rect, caption);
        paint_graph_grid(painter, rect);
        let points = graph_points(rect, history);
        if points.len() >= 2 {
            painter.add(Shape::line(points, Stroke::new(1.0, color)));
        }
    }
}

/// The two graph boxes side by side at the top of the Performance tab.
fn graph_boxes(panel: Rect) -> (Rect, Rect) {
    let graphs_h = (panel.height() * 0.44).max(120.0);
    let half = (panel.width() - 12.0) / 2.0;
    let cpu_box = Rect::from_min_size(
        Pos2::new(panel.left() + 4.0, panel.top() + 4.0 + 14.0),
        Vec2::new(half, graphs_h - 14.0),
    );
    let pf_box = Rect::from_min_size(
        Pos2::new(cpu_box.right() + 4.0, cpu_box.top()),
        Vec2::new(half, cpu_box.height()),
    );
    (cpu_box, pf_box)
}

/// The Totals, Physical Memory and Kernel Memory panels under the graphs.
fn statistics_panels(panel: Rect, cpu_box: Rect) -> (Rect, Rect, Rect) {
    let stats = Rect::from_min_max(
        Pos2::new(panel.left() + 4.0, cpu_box.bottom() + 8.0),
        Pos2::new(panel.right() - 4.0, panel.bottom() - 4.0),
    );
    let totals_w = stats.width() * 0.34;
    let totals = Rect::from_min_size(stats.min, Vec2::new(totals_w, stats.height()));
    let physical = Rect::from_min_size(
        Pos2::new(totals.right() + 6.0, stats.top()),
        Vec2::new((stats.width() - totals_w - 12.0) / 2.0, stats.height()),
    );
    let kernel = Rect::from_min_size(
        Pos2::new(physical.right() + 6.0, stats.top()),
        Vec2::new(physical.width(), stats.height()),
    );
    (totals, physical, kernel)
}

/// The captions above the two graphs, with their live percentages.
fn paint_graph_headings(painter: &Painter, panel: Rect, pf_box: Rect, sample: &Sample) {
    let font = FontId::proportional(11.0);
    let caption_y = panel.top() + 8.0;
    painter.text(
        Pos2::new(panel.left() + 6.0, caption_y),
        Align2::LEFT_TOP,
        "CPU Usage",
        font.clone(),
        Color32::BLACK,
    );
    painter.text(
        Pos2::new(
            panel.left() + 6.0 + measure_fixed("CPU Usage", 11.0) + 8.0,
            caption_y,
        ),
        Align2::LEFT_TOP,
        format!("{:.0} %", sample.cpu_percent),
        font.clone(),
        theme::rgb(0x000080),
    );
    painter.text(
        Pos2::new(pf_box.left(), caption_y),
        Align2::LEFT_TOP,
        "PF Usage",
        font.clone(),
        Color32::BLACK,
    );
    painter.text(
        Pos2::new(
            pf_box.left() + measure_fixed("PF Usage", 11.0) + 8.0,
            caption_y,
        ),
        Align2::LEFT_TOP,
        format!(
            "{:.1} MB",
            sample.total_kb.saturating_sub(sample.available_kb) as f32 / 1024.0
        ),
        font,
        theme::rgb(0x000080),
    );
}

/// The black field, grey border and caption of one graph.
fn paint_graph_frame(painter: &Painter, rect: Rect, caption: &str) {
    painter.rect_filled(rect, 0.0, Color32::BLACK);
    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, theme::rgb(0x808080)),
        StrokeKind::Inside,
    );
    painter.text(
        Pos2::new(rect.left() + 4.0, rect.top() + 2.0),
        Align2::LEFT_TOP,
        caption,
        FontId::proportional(10.0),
        Color32::WHITE,
    );
}

/// The dotted grid: four dots per cell, as the original draws it.
fn paint_graph_grid(painter: &Painter, rect: Rect) {
    let dot = theme::rgb(0x00c000);
    for column in 1..GRID_COLS {
        let x = rect.left() + rect.width() * column as f32 / GRID_COLS as f32;
        for row in 1..(GRID_ROWS * 4) {
            let y = rect.bottom() - rect.height() * row as f32 / (GRID_ROWS * 4) as f32;
            painter.rect_filled(
                Rect::from_min_size(Pos2::new(x, y), Vec2::splat(1.0)),
                0.0,
                dot,
            );
        }
    }
    for row in 1..GRID_ROWS {
        let y = rect.bottom() - rect.height() * row as f32 / GRID_ROWS as f32;
        for column in 1..(GRID_COLS * 4) {
            let x = rect.left() + rect.width() * column as f32 / (GRID_COLS * 4) as f32;
            painter.rect_filled(
                Rect::from_min_size(Pos2::new(x, y), Vec2::splat(1.0)),
                0.0,
                dot,
            );
        }
    }
}

/// Places the history on the graph: newest at the right edge, one slot per sample.
fn graph_points(rect: Rect, history: &VecDeque<f32>) -> Vec<Pos2> {
    let step = rect.width() / (GRAPH_POINTS - 1) as f32;
    history
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let x = rect.left() + step * (GRAPH_POINTS - history.len() + index) as f32;
            let y = rect.bottom() - rect.height() * (value / 100.0).min(1.0) - 1.0;
            Pos2::new(
                x.min(rect.right() - 1.0),
                y.clamp(rect.top() + 1.0, rect.bottom() - 1.0),
            )
        })
        .collect()
}

impl TaskManager {
    /// A bordered statistics panel with a caption and label/value rows.
    fn stat_panel(&self, painter: &Painter, rect: Rect, caption: &str, rows: &[(&str, u64)]) {
        painter.rect_filled(rect, 0.0, Color32::WHITE);
        painter.rect_stroke(
            rect,
            0.0,
            Stroke::new(1.0, theme::rgb(0x8f8f7e)),
            StrokeKind::Inside,
        );
        painter.text(
            Pos2::new(rect.left() + 6.0, rect.top() + 4.0),
            Align2::LEFT_TOP,
            caption,
            FontId::proportional(11.0),
            Color32::BLACK,
        );
        let mut y = rect.top() + 20.0;
        for (label, value) in rows {
            if y + 15.0 > rect.bottom() {
                break;
            }
            paint_stat_row(painter, rect, y, label, *value);
            y += 15.0;
        }
    }

    /// Networking: the authentic empty state (a Wine prefix has no Windows NIC).
    fn networking(&self, painter: &Painter, panel: Rect) {
        painter.text(
            Pos2::new(panel.left() + 10.0, panel.top() + 10.0),
            Align2::LEFT_TOP,
            networking_message(),
            FontId::proportional(11.0),
            theme::rgba(0x000000, 170),
        );
    }

    /// Users: the logged-on account, which is the shell's, plus the real host.
    fn users(&self, painter: &Painter, panel: Rect) {
        let owner = std::env::var("USER").unwrap_or_else(|_| "unknown".to_owned());
        let host = std::env::var("HOSTNAME").unwrap_or_else(|_| "localhost".to_owned());
        let font = FontId::proportional(11.0);

        painter.text(
            Pos2::new(panel.left() + 10.0, panel.top() + 10.0),
            Align2::LEFT_TOP,
            format!("User: {owner}    Client Name: {host}"),
            font.clone(),
            Color32::BLACK,
        );
        painter.text(
            Pos2::new(panel.left() + 10.0, panel.top() + 28.0),
            Align2::LEFT_TOP,
            format!(
                "Session: the WineXP desktop logs on to this host account.\nProcesses: {}    Threads: {}",
                self.sample.processes, self.sample.threads
            ),
            font,
            theme::rgb(0x303030),
        );
        painter.text(
            Pos2::new(panel.left() + 10.0, panel.top() + 62.0),
            Align2::LEFT_TOP,
            "Windows XP's Users tab lists disconnected sessions; WineXP has one.",
            FontId::proportional(10.0),
            theme::rgba(0x000000, 140),
        );
    }

    /// Help ▸ About: the real About dialog's text.
    fn about_box(&mut self, painter: &Painter, ui: &mut Ui, area: Rect) {
        let box_rect = Rect::from_center_size(area.center(), Vec2::new(320.0, 168.0));
        theme::vgrad(
            painter,
            box_rect,
            theme::rgb(0xf7f7f4),
            theme::rgb(0xe4e2d8),
        );
        painter.rect_stroke(
            box_rect,
            4.0,
            Stroke::new(1.0, theme::rgb(0x003c74)),
            StrokeKind::Inside,
        );
        painter.text(
            Pos2::new(box_rect.left() + 14.0, box_rect.top() + 14.0),
            Align2::LEFT_CENTER,
            "Windows Task Manager",
            fonts::bold(13.0),
            Color32::BLACK,
        );
        paint_about_lines(painter, box_rect, &self.about_text());

        let ok = Rect::from_min_size(
            Pos2::new(box_rect.right() - 90.0, box_rect.bottom() - 32.0),
            Vec2::new(76.0, 23.0),
        );
        if xp_button(ui, ok, "OK", true).clicked() {
            self.about = false;
        }
    }

    /// The About dialog's body, filled from the live sample.
    fn about_text(&self) -> String {
        format!(
            "Version {} (WineXP Rust port)\n\
             Processes: {}    Threads: {}\n\
             Physical Memory: {} K\n\n\
             The figures above are read from this machine's /proc.",
            crate::platform::update::display_version(),
            self.sample.processes,
            self.sample.threads,
            self.sample.total_kb
        )
    }
}

/// The Networking tab's message, naming any mapped network drives.
fn networking_message() -> String {
    let adapters = crate::platform::wine::drives()
        .into_iter()
        .filter(|drive| drive.label() == "Network Drive")
        .count();
    if adapters == 0 {
        return "No network adapters are installed on this computer.".to_owned();
    }
    format!(
        "{adapters} network drive(s) are mapped in this Wine prefix; no Windows \
         adapter reports statistics to Task Manager."
    )
}

/// The white header row with the two Applications columns.
fn paint_task_header(painter: &Painter, list: Rect) {
    let row_h = 17.0;
    let header = Rect::from_min_size(list.min, Vec2::new(list.width(), row_h));
    theme::vgrad(painter, header, theme::rgb(0xf7f7f4), theme::rgb(0xdcdcd4));
    let font = FontId::proportional(11.0);
    painter.text(
        Pos2::new(header.left() + 6.0, header.center().y),
        Align2::LEFT_CENTER,
        "Task",
        font.clone(),
        theme::rgb(0x202020),
    );
    painter.text(
        Pos2::new(header.left() + list.width() * 0.62, header.center().y),
        Align2::LEFT_CENTER,
        "Status",
        font,
        theme::rgb(0x202020),
    );
}

/// Paints one task row with its name and status.
fn paint_task_row(
    painter: &Painter,
    row: Rect,
    index: usize,
    task: &TaskRow,
    selected_task: Option<usize>,
) {
    let selected = selected_task == Some(index);
    if selected {
        painter.rect_filled(row, 0.0, theme::rgb(0x316ac5));
    }
    let colour = if selected {
        Color32::WHITE
    } else {
        Color32::BLACK
    };
    let font = FontId::proportional(11.0);
    painter.text(
        Pos2::new(row.left() + 6.0, row.center().y),
        Align2::LEFT_CENTER,
        task.name,
        font.clone(),
        colour,
    );
    painter.text(
        Pos2::new(row.left() + row.width() * 0.62, row.center().y),
        Align2::LEFT_CENTER,
        task.status,
        font,
        colour,
    );
}

/// The four Processes columns and their fractional x positions.
const PROCESS_COLUMNS: [(&str, f32); 4] = [
    ("Image Name", 0.05),
    ("PID", 0.55),
    ("Mem Usage", 0.68),
    ("Threads", 0.87),
];

/// The header row of the Processes table.
fn paint_process_header(painter: &Painter, table: Rect, row_h: f32) {
    let header = Rect::from_min_size(table.min, Vec2::new(table.width(), row_h));
    theme::vgrad(painter, header, theme::rgb(0xf7f7f4), theme::rgb(0xdcdcd4));
    let font = FontId::proportional(11.0);
    for (label, fraction) in PROCESS_COLUMNS {
        painter.text(
            Pos2::new(header.left() + table.width() * fraction, header.center().y),
            Align2::LEFT_CENTER,
            label,
            font.clone(),
            theme::rgb(0x202020),
        );
    }
}

/// Paints one process row across the four columns.
fn paint_process_row(painter: &Painter, row: Rect, table_width: f32, proc_: &Proc, selected: bool) {
    if selected {
        painter.rect_filled(row, 0.0, theme::rgb(0x316ac5));
    }
    let colour = if selected {
        Color32::WHITE
    } else {
        Color32::BLACK
    };
    let values = [
        truncate_name(&proc_.name),
        proc_.pid.to_string(),
        format!("{} K", proc_.mem_kb),
        proc_.threads.to_string(),
    ];
    for ((_, fraction), text) in PROCESS_COLUMNS.iter().zip(values) {
        painter.text(
            Pos2::new(row.left() + table_width * fraction, row.center().y),
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(11.0),
            colour,
        );
    }
}

/// Clips an image name to the width the column can show.
fn truncate_name(name: &str) -> String {
    if name.chars().count() > 22 {
        format!("{}…", name.chars().take(22).collect::<String>())
    } else {
        name.to_owned()
    }
}

/// One label/value pair inside a statistics panel.
fn paint_stat_row(painter: &Painter, rect: Rect, y: f32, label: &str, value: u64) {
    painter.text(
        Pos2::new(rect.left() + 12.0, y),
        Align2::LEFT_TOP,
        label,
        FontId::proportional(10.0),
        theme::rgb(0x303030),
    );
    painter.text(
        Pos2::new(rect.right() - 6.0, y),
        Align2::RIGHT_TOP,
        value.to_string(),
        FontId::proportional(10.0),
        theme::rgb(0x303030),
    );
}

/// The About dialog's body lines.
fn paint_about_lines(painter: &Painter, box_rect: Rect, lines: &str) {
    for (index, line) in lines.lines().enumerate() {
        painter.text(
            Pos2::new(
                box_rect.left() + 14.0,
                box_rect.top() + 44.0 + index as f32 * 16.0,
            ),
            Align2::LEFT_TOP,
            line,
            FontId::proportional(11.0),
            theme::rgb(0x202020),
        );
    }
}

// ---- painting helpers --------------------------------------------------------

/// A classic XP push button.
fn xp_button(ui: &mut Ui, rect: Rect, label: &str, enabled: bool) -> egui::Response {
    let id = Id::new(("tm-button", label));
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let response = ui.interact(rect, id, sense);
    let hovered = enabled && response.hovered();
    paint_button_face(ui.painter(), rect, hovered, enabled);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        fonts::bold(11.0),
        if enabled {
            Color32::BLACK
        } else {
            Color32::from_gray(150)
        },
    );
    response
}

/// Fills and frames a push button for its hover/enabled state.
fn paint_button_face(painter: &Painter, rect: Rect, hovered: bool, enabled: bool) {
    let (top, bottom) = if hovered {
        (theme::rgb(0xfdf5e8), theme::rgb(0xf6cf9c))
    } else {
        (theme::rgb(0xf7f7f4), theme::rgb(0xdedfd7))
    };
    theme::vgrad(painter, rect, top, bottom);
    painter.rect_stroke(
        rect,
        3.0,
        Stroke::new(
            1.0,
            if enabled {
                theme::rgb(0x003c74)
            } else {
                theme::rgb(0x9a9a90)
            },
        ),
        StrokeKind::Inside,
    );
}

/// A button rectangle in the Applications tab's footer row.
fn button_rect(x: f32, y: f32, width: f32) -> Rect {
    Rect::from_min_size(Pos2::new(x, y), Vec2::new(width, 21.0))
}

/// A 13×13 XP check box.
fn draw_checkbox(painter: &Painter, rect: Rect, checked: bool) {
    painter.rect_filled(rect, 0.0, Color32::WHITE);
    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, theme::rgb(0x7f9db9)),
        StrokeKind::Inside,
    );
    if checked {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "✓",
            fonts::bold(11.0),
            theme::rgb(0x003c74),
        );
    }
}

/// Width of `text` at the given font, for the captions laid out by hand.
fn measure(ui: &Ui, text: &str, font: &FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), font.clone(), Color32::BLACK)
        .size()
        .x
}

/// The same measurement without a `Ui`, for the graph captions.
fn measure_fixed(text: &str, size: f32) -> f32 {
    // 0.55 em per character is a good average for the UI face at any size.
    text.chars().count() as f32 * size * 0.55
}
