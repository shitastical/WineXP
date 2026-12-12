//! Windows XP desktop, recreated natively in Rust with egui.
//!
//! The whole crate is `forbid(unsafe_code)`: memory safety is guaranteed by the
//! compiler, not by convention.
//!
//! Besides the desktop, `main` carries the headless half of the self-update
//! engine (`--check-update`, `--stage-update`, `--apply-update`, `--rollback`,
//! `--update-status`, `--update-log`, `--version`), and applies any staged
//! update before the shell starts. See `src/platform/update.rs` for the safety
//! rails.

#![forbid(unsafe_code)]

mod apps;
mod core;
mod platform;
mod screens;
mod ui;

use core::app;
use core::settings;
use platform::setup;
use platform::update::{self, Applied, UpdateError};

/// Starts the shell, or runs a headless update command and exits.
///
/// A staged update is applied before the window opens so the running binary is
/// always the launched version; the window itself is created here and nowhere
/// else, which keeps `eframe` setup in one place.
fn main() -> eframe::Result {
    if let Some(code) = update_cli() {
        std::process::exit(code);
    }
    apply_staged_update();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1024.0, 768.0])
            .with_min_inner_size([640.0, 480.0])
            .with_title("WineXP"),
        ..Default::default()
    };

    eframe::run_native(
        "WineXP",
        options,
        Box::new(|cc| Ok(Box::new(app::WinXp::new(cc)))),
    )
}

/// The command-line words this process was started with, minus the binary.
///
/// A tiny wrapper instead of a parser crate: the flag vocabulary is fixed, and
/// every command is documented in `run.sh --help`. It exists so each command
/// function can ask its own questions without threading the raw `Vec` around.
struct Cli {
    /// Arguments after the program name, in order.
    args: Vec<String>,
}

impl Cli {
    /// Captures the process arguments.
    fn from_env() -> Self {
        Self {
            args: std::env::args().skip(1).collect(),
        }
    }

    /// Whether `flag` appears anywhere on the command line.
    fn has(&self, flag: &str) -> bool {
        self.args.iter().any(|arg| arg == flag)
    }

    /// The word following `flag`, when present.
    ///
    /// Returns `None` both when the flag is absent and when it is last, which
    /// is why callers pair it with [`Cli::has`] for flags that take a value.
    fn value(&self, flag: &str) -> Option<String> {
        self.args
            .iter()
            .position(|arg| arg == flag)
            .and_then(|index| self.args.get(index + 1))
            .cloned()
    }

    /// The update source to use for this run.
    ///
    /// Precedence is deliberate: an explicit `--check-update <source>` or
    /// `--stage-update <source>` wins over the environment, which wins over the
    /// saved setting, which falls back to the project default. That order lets
    /// a user try a source once without editing their settings.
    fn update_source(&self) -> String {
        self.value("--check-update")
            .or_else(|| self.value("--stage-update"))
            .or_else(|| std::env::var("WINXP_UPDATE_SOURCE").ok())
            .or_else(|| settings::Settings::load().update_source)
            .unwrap_or_else(update::default_source)
    }
}

/// Runs the first matching update command and returns its exit code.
///
/// Returns `None` when no command flag was present, which is the signal for
/// `main` to open the desktop. Commands are tried in the order documented by
/// `run.sh --help`; each command returns `Some(code)` only when it owns a flag,
/// so this reads as a dispatch table rather than a chain of `if`s.
fn update_cli() -> Option<i32> {
    let cli = Cli::from_env();

    command_install(&cli)
        .or_else(|| command_uninstall(&cli))
        .or_else(|| command_installation_status(&cli))
        .or_else(|| command_version(&cli))
        .or_else(|| command_update_status(&cli))
        .or_else(|| command_update_log(&cli))
        .or_else(|| command_github_latest(&cli))
        .or_else(|| command_check_update(&cli))
        .or_else(|| command_stage_update(&cli))
        .or_else(|| command_apply_update(&cli))
        .or_else(|| command_rollback(&cli))
}

/// `--install`: installs the per-user application layout.
fn command_install(cli: &Cli) -> Option<i32> {
    if !cli.has("--install") {
        return None;
    }
    let code = match setup::install(|message| println!("{message}")) {
        Ok(receipt) => {
            println!("Installed WineXP at {}", receipt.application.display());
            println!("Start-menu entry: WineXP (Icon=winxp)");
            0
        }
        Err(error) => {
            eprintln!("WineXP setup: {error}");
            1
        }
    };
    Some(code)
}

/// `--uninstall`: removes the installation but preserves user data.
fn command_uninstall(cli: &Cli) -> Option<i32> {
    if !cli.has("--uninstall") {
        return None;
    }
    let code = match setup::uninstall(|message| println!("{message}")) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("WineXP uninstall: {error}");
            1
        }
    };
    Some(code)
}

/// `--installation-status`: prints whether WineXP is installed and what the
/// host currently supports.
fn command_installation_status(cli: &Cli) -> Option<i32> {
    if !cli.has("--installation-status") {
        return None;
    }
    println!("installed: {}", setup::installed());
    for capability in setup::capabilities() {
        println!("{capability}");
    }
    Some(0)
}

/// `--version` / `-V`: prints the build's version.
///
/// This is also the string the update self-check compares against, so it must
/// come from the update module rather than from `CARGO_PKG_VERSION` directly.
fn command_version(cli: &Cli) -> Option<i32> {
    if !cli.has("--version") && !cli.has("-V") {
        return None;
    }
    println!("{}", update::display_version());
    Some(0)
}

/// `--update-status`: prints the JSON document machine callers read.
fn command_update_status(cli: &Cli) -> Option<i32> {
    if !cli.has("--update-status") {
        return None;
    }
    println!("{}", update_status_json());
    Some(0)
}

/// `--update-log`: prints the update journal, one line per entry.
fn command_update_log(cli: &Cli) -> Option<i32> {
    if !cli.has("--update-log") {
        return None;
    }
    for entry in update::log_entries() {
        println!(
            "{}  {:<8} {:<8} {}",
            entry.at,
            entry.action,
            entry.version.unwrap_or_default(),
            entry.detail
        );
    }
    Some(0)
}

/// `--github-latest [repo]`: reports what the project's releases offer.
///
/// Diagnostics only: it never stages anything. Exit code 3 means the release
/// list could not be fetched, which is distinct from "no release published".
fn command_github_latest(cli: &Cli) -> Option<i32> {
    if !cli.has("--github-latest") {
        return None;
    }
    let repo = cli
        .value("--github-latest")
        .unwrap_or_else(update::configured_repo);
    let code = match update::latest_release(&repo) {
        Ok(Some(release)) => {
            println!(
                "{}  {}  {} bytes  {}",
                release.tag,
                release.asset,
                release.size,
                match &release.digest {
                    Some(digest) => format!("sha256 {digest}"),
                    None => "no digest published".to_owned(),
                }
            );
            if release.version == update::Version::current() {
                println!("this is the installed version");
            }
            0
        }
        Ok(None) => {
            println!("{} has no installable release", repo);
            0
        }
        Err(error) => {
            eprintln!("WineXP: {error}");
            3
        }
    };
    Some(code)
}

/// `--check-update [source]`: reports whether a newer release exists.
///
/// Exit code 0 means "answered", whether or not an update is waiting; 2 means
/// no source is configured; 3 means the source could not be read.
fn command_check_update(cli: &Cli) -> Option<i32> {
    if !cli.has("--check-update") {
        return None;
    }
    let source = match require_update_source(cli) {
        Ok(source) => source,
        Err(code) => return Some(code),
    };

    let code = match update::check_status(&source) {
        Ok(Some(manifest)) => {
            println!(
                "update available: {} ({} bytes)",
                manifest.version, manifest.size
            );
            if !manifest.notes.is_empty() {
                println!("{}", manifest.notes);
            }
            0
        }
        Ok(None) => {
            println!("WineXP {} is up to date", update::display_version());
            report_release_candidates(&source);
            0
        }
        Err(error) => {
            eprintln!("WineXP: {error}");
            3
        }
    };
    Some(code)
}

/// Explains a "no update" answer for GitHub sources.
///
/// An empty release list means nothing has been published, not that the
/// installed build is the newest; saying so prevents the confusing "up to date"
/// report on a repo with no releases at all.
fn report_release_candidates(source: &str) {
    let Some(repo) = source.trim().strip_prefix("github:") else {
        return;
    };
    match update::latest_release(repo) {
        Ok(Some(release)) => println!(
            "newest release is {} ({}), which is not higher",
            release.tag, release.version
        ),
        Ok(None) => println!("{repo} has no installable release yet"),
        Err(error) => eprintln!("WineXP: could not list releases: {error}"),
    }
}

/// `--stage-update [source]`: downloads and verifies an update for next launch.
///
/// Exit codes: 4 when staging failed, 3 when the source could not be read, 2
/// when no source is configured, 0 when there was nothing newer to stage.
fn command_stage_update(cli: &Cli) -> Option<i32> {
    if !cli.has("--stage-update") {
        return None;
    }
    let source = match require_update_source(cli) {
        Ok(source) => source,
        Err(code) => return Some(code),
    };

    let manifest = match update::check_status(&source) {
        Ok(Some(manifest)) => manifest,
        Ok(None) => {
            println!("WineXP {} is up to date", update::display_version());
            return Some(0);
        }
        Err(error) => {
            eprintln!("WineXP: {error}");
            return Some(3);
        }
    };

    let code = match update::stage(&manifest) {
        Ok(pending) => {
            println!(
                "staged {} -> {}; it will be applied on the next launch",
                update::display_version(),
                pending.version
            );
            0
        }
        Err(error) => {
            eprintln!("WineXP: {error}");
            4
        }
    };
    Some(code)
}

/// `--apply-update`: applies an already staged update now.
///
/// Exit codes distinguish the three interesting outcomes: 5 nothing staged,
/// 6 applied but rolled back, 7 the engine failed outright. A rollback is a
/// failure for callers but leaves a working installation.
fn command_apply_update(cli: &Cli) -> Option<i32> {
    if !cli.has("--apply-update") {
        return None;
    }
    let code = match update::apply_pending() {
        Ok(Applied::None) => {
            println!("nothing staged");
            5
        }
        Ok(Applied::Updated { from, to }) => {
            println!("applied {from} -> {to}");
            0
        }
        Ok(Applied::RolledBack { to, reason, .. }) => {
            eprintln!("WineXP: reverted {to}: {reason}");
            6
        }
        Err(error) => {
            eprintln!("WineXP: {error}");
            7
        }
    };
    Some(code)
}

/// `--rollback`: returns to the previous installed version.
fn command_rollback(cli: &Cli) -> Option<i32> {
    if !cli.has("--rollback") {
        return None;
    }
    let code = match update::rollback() {
        Ok(version) => {
            println!("rolled back to {version}");
            0
        }
        Err(error) => {
            eprintln!("WineXP: {error}");
            7
        }
    };
    Some(code)
}

/// Resolves the update source, or returns the exit code to use for "no source".
///
/// Shared by `--check-update` and `--stage-update` so both report the same
/// error text and the same code 2, which scripts rely on.
fn require_update_source(cli: &Cli) -> Result<String, i32> {
    let source = cli.update_source();
    if source.is_empty() {
        eprintln!("WineXP: {}", UpdateError::NoSource);
        return Err(2);
    }
    Ok(source)
}

/// Applies a staged update before the shell starts, reporting it on stderr.
///
/// Runs on every launch, including the one that finds nothing staged. It is
/// deliberately quiet on the `None` path: a normal start must not print update
/// noise into the launcher log.
fn apply_staged_update() {
    match update::apply_pending() {
        Ok(Applied::None) => {}
        Ok(Applied::Updated { from, to }) => {
            eprintln!("WineXP: applied the staged update {from} -> {to}; restart to use it");
        }
        Ok(Applied::RolledBack { to, reason, .. }) => {
            eprintln!("WineXP: the staged update to {to} was rolled back: {reason}");
        }
        Err(error) => eprintln!("WineXP: the staged update was not applied: {error}"),
    }
}

/// The `--update-status` document.
///
/// Serialised with `serde_json` rather than by hand so callers can rely on the
/// field names; a serialisation failure degrades to `{}` instead of panicking,
/// because this path is used by health checks.
fn update_status_json() -> String {
    let pending = update::pending();
    let settings = settings::Settings::load();
    let document = serde_json::json!({
        "version": update::display_version(),
        "channel": update::CHANNEL,
        "installed": update::CURRENT_VERSION,
        "pending": pending.as_ref().map(|p| p.version.clone()),
        "pending_notes": pending.as_ref().map(|p| p.notes.clone()),
        "source": settings.update_source.unwrap_or_else(update::default_source),
        "repo": update::configured_repo(),
        "asset": update::GITHUB_ASSET,
        "warning": settings.warning,
    });
    serde_json::to_string_pretty(&document).unwrap_or_else(|_| "{}".to_owned())
}
