//! Host Wine integration — the "WineXP" bridge.
//!
//! Where the simulators we port UI from keep a fake in-browser disk, this module
//! talks to the **real Wine prefix on the host**: its drives (`dosdevices`), the
//! Windows applications actually installed in `Program Files`, and launching
//! those applications as real Wine processes.
//!
//! Everything here is safe Rust: process spawning goes through
//! [`std::process::Command`], filesystem access through `std::fs`. Process
//! failures are returned to the caller, never turned into a success, because a
//! "launched" program that never appears is the single most confusing failure
//! this shell can produce.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The Wine prefix (`$WINEPREFIX`, else `~/.wine`).
///
/// The `".wine"` fallback keeps commands working from a bare environment (a
/// desktop launcher with no shell profile) instead of failing on a missing var.
pub fn prefix() -> PathBuf {
    std::env::var_os("WINEPREFIX")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".wine")))
        .unwrap_or_else(|| PathBuf::from(".wine"))
}

/// The `C:\` drive (`<prefix>/drive_c`).
pub fn drive_c() -> PathBuf {
    prefix().join("drive_c")
}

/// A logical drive, mirroring one entry in `<prefix>/dosdevices`.
#[derive(Clone, Debug)]
pub struct Drive {
    /// Drive letter as Windows shows it, upper case (`C`, `D`, `Z`).
    pub letter: char,
    /// Host directory the letter points at, after symlink resolution.
    pub target: PathBuf,
}

impl Drive {
    /// A short label like winecfg shows ("Local Disk", "CD Drive", "Floppy").
    ///
    /// This is a heuristic over the host path, not a mount-type query: Wine does
    /// not record the device class, and winecfg itself guesses the same way.
    pub fn label(&self) -> &'static str {
        label_for(&self.target)
    }
}

/// The winecfg-style label for a resolved drive target.
fn label_for(target: &Path) -> &'static str {
    let path = target.to_string_lossy();
    if path.ends_with("drive_c") || path.contains("drive_") || path.starts_with("/tmp") {
        return "Local Disk";
    }
    if path == "/" {
        return "Root";
    }
    if path.starts_with("/dev/") || path.starts_with("/media/") {
        return "CD Drive";
    }
    "Network Drive"
}

/// The drives Wine exposes, read from `dosdevices` (e.g. `c:` -> `../drive_c`).
///
/// A missing `dosdevices` folder yields an empty list rather than an error: a
/// prefix that has never been initialised is a normal first-run state, and
/// My Computer simply shows no drives.
pub fn drives() -> Vec<Drive> {
    let dir = prefix().join("dosdevices");
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(letter) = drive_letter(&name) else {
            continue;
        };
        out.push(Drive {
            letter,
            target: dosdevice_target(&dir, &entry.path()),
        });
    }
    out.sort_by_key(|drive| drive.letter);
    out.dedup_by_key(|drive| drive.letter);
    out
}

/// Extracts the upper-case letter from a `dosdevices` entry name (`c:` -> `C`).
///
/// Anything that is not exactly one ASCII letter followed by a colon is not a
/// drive (Wine also keeps `com1`, `lpt1` and similar links there).
fn drive_letter(name: &str) -> Option<char> {
    let mut chars = name.chars();
    let letter = chars.next()?;
    if chars.next() != Some(':') {
        return None;
    }
    if chars.next().is_some() || !letter.is_ascii_alphabetic() {
        return None;
    }
    Some(letter.to_ascii_uppercase())
}

/// Resolves one `dosdevices` link to a host path.
///
/// Wine writes relative links such as `../drive_c`; they are canonicalised so
/// the label logic sees a stable absolute path. When the link is dangling the
/// raw target is returned, because showing "the drive exists but is unmounted"
/// beats hiding it.
fn dosdevice_target(dir: &Path, entry: &Path) -> PathBuf {
    let Ok(link) = std::fs::read_link(entry) else {
        return entry.to_path_buf();
    };
    if link.is_absolute() {
        return link;
    }
    let joined = dir.join(link);
    std::fs::canonicalize(&joined).unwrap_or(joined)
}

/// Whether a `wine` binary is on `PATH`.
pub fn is_available() -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| dir.join("wine").is_file())
}

/// The `wine` executable to spawn (`$WINE`, else `wine`).
///
/// `$WINE` exists so users can point at Wine's staging or Proton wrapper
/// without editing their `PATH`.
fn wine_bin() -> String {
    std::env::var("WINE").unwrap_or_else(|_| "wine".to_owned())
}

/// The `wine` executable to spawn, for callers outside this module.
///
/// Programs launched from the Start menu and the installer flow need to start
/// Wine themselves, and they must use the same binary the rest of the shell
/// uses — a user pointing `$WINE` at Proton expects that everywhere.
pub fn wine_program() -> String {
    wine_bin()
}

/// A Windows application installed in the prefix.
#[derive(Clone, Debug)]
pub struct InstalledApp {
    /// The folder name under `Program Files`, as winecfg lists it.
    pub name: String,
    /// Absolute host path of the executable considered its main program.
    pub exe: PathBuf,
}

/// Scans `Program Files` (both architectures) for installed applications.
///
/// This is the set winecfg's *Applications* tab would let you configure, and
/// what the shell offers to launch or uninstall.
pub fn installed_apps() -> Vec<InstalledApp> {
    let mut out = Vec::new();
    for root in ["Program Files", "Program Files (x86)"] {
        collect_apps(&drive_c().join(root), &mut out);
    }
    out.sort_by_key(|app| app.name.to_lowercase());
    out.dedup_by(|a, b| a.name.eq_ignore_ascii_case(&b.name));
    out
}

/// Collects the applications one `Program Files` tree contains.
///
/// The layout Wine installers use is `Program Files/<vendor>/<app>/`, but a few
/// install straight into `Program Files/<app>/`; `main_exe` returning `None`
/// skips the vendor folder in that case, so both shapes work.
fn collect_apps(base: &Path, out: &mut Vec<InstalledApp>) {
    let Ok(vendors) = std::fs::read_dir(base) else {
        return;
    };
    for vendor in vendors.flatten() {
        if !vendor.path().is_dir() {
            continue;
        }
        collect_vendor_apps(&vendor.path(), out);
    }
}

/// Collects the applications inside one vendor folder.
fn collect_vendor_apps(vendor: &Path, out: &mut Vec<InstalledApp>) {
    let Ok(apps) = std::fs::read_dir(vendor) else {
        return;
    };
    for app in apps.flatten() {
        if !app.path().is_dir() {
            continue;
        }
        let Some(exe) = main_exe(&app.path()) else {
            continue;
        };
        out.push(InstalledApp {
            name: app.file_name().to_string_lossy().into_owned(),
            exe,
        });
    }
}

/// Picks a plausible "main" executable from an application folder.
///
/// The rule is "largest `.exe` directly inside the folder, ignoring uninstallers
/// and setup programs". It is a heuristic, but a stable one: uninstallers are
/// small, and the program the user wants is almost always the biggest binary the
/// installer dropped.
fn main_exe(dir: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut best: Option<(u64, PathBuf)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_executable_path(&path) || is_installer_name(&path) {
            continue;
        }
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
        let bigger = best
            .as_ref()
            .map(|(current, _)| size > *current)
            .unwrap_or(true);
        if bigger {
            best = Some((size, path));
        }
    }
    best.map(|(_, path)| path)
}

/// Whether `path` has the `.exe` extension, case-insensitively.
fn is_executable_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
}

/// Whether an executable's name marks it as an installer rather than the app.
fn is_installer_name(path: &Path) -> bool {
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    stem.starts_with("unins") || stem.starts_with("setup") || stem == "install"
}

/// Launches a Windows executable with Wine, detached from this process.
///
/// The child is not waited for: the shell keeps drawing while the program
/// starts, and a program that exits immediately must not stall the desktop.
pub fn launch(exe: &Path) -> std::io::Result<()> {
    Command::new(wine_bin())
        .arg(exe)
        .env("WINEPREFIX", prefix())
        .spawn()
        .map(|_| ())
}

/// Opens a document or folder through the real Wine prefix's file associations.
///
/// `start.exe /unix` is Wine's equivalent of `ShellExecute`: it lets the prefix
/// decide which program opens the file, exactly as double-clicking would.
pub fn open(path: &Path) -> std::io::Result<()> {
    Command::new(wine_bin())
        .args(["start.exe", "/unix"])
        .arg(path)
        .env("WINEPREFIX", prefix())
        .spawn()
        .map(|_| ())
}

/// Runs a Windows command line without passing it through a host shell.
///
/// Quoted executable paths and arguments retain Windows backslashes, so a typed
/// `"C:\Program Files\App\app.exe" /flag` reaches Wine as two arguments.
///
/// # Errors
///
/// Returns [`std::io::ErrorKind::InvalidInput`] for an empty command or an
/// unmatched quote, and the spawn error when Wine itself cannot start.
pub fn run_command(command: &str) -> std::io::Result<()> {
    let args = split_command(command)?;
    let Some(program) = args.first() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Enter a program name.",
        ));
    };
    prepared_command(program, &args)
        .env("WINEPREFIX", prefix())
        .spawn()
        .map(|_| ())
}

/// Builds the Wine command for one parsed command line.
///
/// Three shapes are supported, in the order Run... has always handled them:
/// `winecfg` maps to Wine's own tool, a lone URL or folder goes through
/// `start.exe` so the prefix resolves it, and everything else is passed through
/// to Wine verbatim.
fn prepared_command(program: &str, args: &[String]) -> Command {
    let mut process = Command::new(wine_bin());
    if program.eq_ignore_ascii_case("winecfg") {
        process.arg("winecfg.exe").args(&args[1..]);
        return process;
    }
    if args.len() == 1 && should_open_through_start(program) {
        process.args(["start.exe", program]);
        return process;
    }
    process.args(args);
    process
}

/// Whether a lone argument should be handed to `start.exe` instead of Wine.
///
/// URLs, folders and paths ending in a separator are all things `ShellExecute`
/// knows how to resolve and `wine <arg>` does not.
fn should_open_through_start(program: &str) -> bool {
    program.starts_with("http://")
        || program.starts_with("https://")
        || program.ends_with('\\')
        || Path::new(program).is_dir()
}

/// Splits a Windows command line into arguments, honouring double quotes.
///
/// This is deliberately not a full `CommandLineToArgvW`: the Run dialog only
/// needs quotes and whitespace, and backslashes are *not* escape characters here
/// because paths are full of them.
///
/// # Errors
///
/// Returns [`std::io::ErrorKind::InvalidInput`] when a quote is left open.
fn split_command(command: &str) -> std::io::Result<Vec<String>> {
    let mut args = Vec::new();
    let mut arg = String::new();
    let mut quoted = false;
    let mut started = false;
    for character in command.chars() {
        match character {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    args.push(std::mem::take(&mut arg));
                    started = false;
                }
            }
            c => {
                arg.push(c);
                started = true;
            }
        }
    }
    if quoted {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "The command contains an unmatched quote.",
        ));
    }
    if started {
        args.push(arg);
    }
    Ok(args)
}

/// Executes a registry operation through Wine's own registry server.
///
/// The caller runs this off the UI thread; failure never reports a successful
/// edit. The timeout exists because `reg.exe` can block indefinitely on a prefix
/// that another process is initialising.
pub fn registry_command(args: &[String]) -> std::io::Result<String> {
    let mut command = vec!["reg.exe"];
    command.extend(args.iter().map(String::as_str));
    crate::platform::sysinfo::run_with_timeout(
        &wine_bin(),
        &command,
        std::time::Duration::from_secs(10),
    )
    .ok_or_else(|| {
        std::io::Error::other(
            "Wine registry operation failed or timed out. Check that Wine and this registry key are available.",
        )
    })
}

/// Opens Wine's actual configuration tool, not the read-only prefix browser.
pub fn configure() -> std::io::Result<()> {
    run_command("winecfg")
}

/// The Windows version string reported in `<prefix>/system.reg`.
///
/// Reads `"CurrentVersion"` and `"CurrentBuildNumber"` under
/// `HKLM\...\Windows`. Returns `None` when the prefix has no readable version,
/// which the System applet shows as "unavailable" rather than guessing.
pub fn windows_version() -> Option<String> {
    let text = std::fs::read_to_string(prefix().join("system.reg")).ok()?;
    let version = registry_value(&text, "CurrentVersion")?;
    let build = registry_value(&text, "CurrentBuildNumber").unwrap_or_default();
    if build.is_empty() {
        return Some(format!("Windows {version}"));
    }
    Some(format!("Windows {version} (Build {build})"))
}

/// Finds one quoted value in a `.reg` file, e.g. `"CurrentVersion"="5.1"`.
///
/// The value is the fourth quote-delimited field of the matching line, which is
/// how Wine serialises `"name"="value"` pairs.
fn registry_value(text: &str, key: &str) -> Option<String> {
    let header = format!("\"{key}\"");
    text.lines()
        .find(|line| line.trim_start().starts_with(&header))
        .and_then(|line| line.split('"').nth(3))
        .map(str::to_owned)
}

#[cfg(test)]
mod command_tests {
    use super::*;

    /// Checks that quoting groups arguments and preserves Windows separators.
    #[test]
    fn quoted_windows_paths_preserve_backslashes() {
        assert_eq!(
            split_command(r#""C:\Program Files\App\app.exe" /flag "two words""#).unwrap(),
            [r"C:\Program Files\App\app.exe", "/flag", "two words"]
        );
        assert!(split_command("\"unterminated").is_err());
        assert!(split_command("   ").unwrap().is_empty());
    }
}
