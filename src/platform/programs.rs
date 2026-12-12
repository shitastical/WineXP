//! The programs actually installed in the Wine prefix.
//!
//! Windows XP's Add or Remove Programs does not guess: it lists the entries an
//! installer wrote into the registry, under
//! `HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall` and the same
//! path under `HKCU`. This module reads exactly those entries from the
//! prefix's hives, so what WineXP shows is what the installer registered —
//! the same list `wine uninstaller` shows, and the same list Windows shows.
//!
//! Two flags decide whether an entry is visible, and Windows applies both:
//!
//! * `SystemComponent` marks a program that is part of Windows itself and is
//!   never listed.
//! * `NoRemove` marks a program whose installer forbids removal. XP lists
//!   these but greys out the Remove button; here the entry is listed and the
//!   shell refuses to run its uninstaller.
//!
//! The registry hives are read as text (see [`crate::platform::registry`]),
//! which keeps the answer fast enough to rebuild the list every time the
//! applet is opened.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::platform::registry::Hive;
use crate::platform::vfs::Vfs;

/// The registry path installers register under, for one scope.
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";

/// The 32-bit view of the same path, where 32-bit installers register.
const UNINSTALL_KEY_WOW64: &str = r"Software\Wow6432Node\Microsoft\Windows\CurrentVersion\Uninstall";

/// Which hive an entry came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// `HKEY_LOCAL_MACHINE` — installed for every user.
    Machine,
    /// `HKEY_CURRENT_USER` — installed for this user only.
    User,
}

/// A program registered in the prefix.
#[derive(Clone, Debug)]
pub struct InstalledProgram {
    /// The name XP shows in the list, as the installer wrote it.
    pub display_name: String,
    /// The version string, when the installer recorded one.
    pub display_version: String,
    /// The publisher, when the installer recorded one.
    pub publisher: String,
    /// Where the program installed itself, in XP path form.
    pub install_location: String,
    /// The command that removes the program, as the installer wrote it.
    pub uninstall_string: String,
    /// The program's icon path, as the installer wrote it.
    pub display_icon: String,
    /// The installed size in kilobytes, when the installer recorded it.
    pub estimated_size: u64,
    /// Whether the installer forbade changing the program.
    pub no_modify: bool,
    /// Whether the installer forbade removing the program.
    pub no_remove: bool,
    /// The hive the entry came from.
    pub scope: Scope,
    /// The registry key the entry was read from.
    pub key_path: String,
}

impl InstalledProgram {
    /// The program's executable, in XP path form.
    ///
    /// Windows resolves this from `DisplayIcon` (which may carry a `,0`
    /// icon-index suffix) and falls back to the install location. Both are
    /// recorded by the installer, so neither has to be guessed.
    pub fn executable(&self) -> Option<String> {
        if let Some(icon) = self.display_icon.strip_prefix('"') {
            let icon = icon.split('"').next().unwrap_or(icon);
            return Some(strip_icon_index(icon));
        }
        if !self.display_icon.is_empty() {
            return Some(strip_icon_index(&self.display_icon));
        }
        if self.install_location.is_empty() {
            return None;
        }
        // The install location is a folder; the program inside it is the one
        // the icon pointed at, so this is only the last resort.
        None
    }

    /// The program as it appears in the Add or Remove Programs list.
    ///
    /// XP shows the version in parentheses when the installer recorded one.
    pub fn caption(&self) -> String {
        if self.display_version.is_empty() {
            self.display_name.clone()
        } else {
            format!("{} ({})", self.display_name, self.display_version)
        }
    }
}

/// Removes the `,0` icon index Windows allows at the end of `DisplayIcon`.
fn strip_icon_index(icon: &str) -> String {
    match icon.rsplit_once(',') {
        Some((path, index)) if index.chars().all(|c| c.is_ascii_digit()) && !index.is_empty() => {
            path.to_owned()
        }
        _ => icon.to_owned(),
    }
}

/// The programs registered in the prefix, in the order XP lists them.
///
/// Entries marked `SystemComponent` are left out, exactly as Windows leaves
/// them out of Add or Remove Programs.
pub fn installed_programs() -> Vec<InstalledProgram> {
    let mut out = Vec::new();
    let prefix = crate::platform::wine::prefix();
    let machine = Hive::load(&prefix.join("system.reg"));
    if let Some(hive) = &machine {
        collect(&hive, UNINSTALL_KEY, Scope::Machine, &mut out);
        collect(&hive, UNINSTALL_KEY_WOW64, Scope::Machine, &mut out);
    }
    let user = Hive::load(&prefix.join("user.reg"));
    if let Some(hive) = &user {
        collect(&hive, UNINSTALL_KEY, Scope::User, &mut out);
        collect(&hive, UNINSTALL_KEY_WOW64, Scope::User, &mut out);
    }
    out.sort_by_key(|program| program.display_name.to_lowercase());
    out.dedup_by(|a, b| a.display_name.eq_ignore_ascii_case(&b.display_name));
    out
}

/// Reads the uninstall entries of one key out of a hive.
fn collect(hive: &Hive, key: &str, scope: Scope, out: &mut Vec<InstalledProgram>) {
    for child in hive.subkeys(key) {
        let Some(program) = program_from_key(child, scope) else {
            continue;
        };
        out.push(program);
    }
}

/// Turns one registry key into a program, if it is one.
///
/// A key without a `DisplayName` is not a program entry; installers use the
/// same key for their own bookkeeping, and XP does not list those.
fn program_from_key(key: &crate::platform::registry::RegKey, scope: Scope) -> Option<InstalledProgram> {
    let display_name = key.text("DisplayName")?;
    if display_name.trim().is_empty() {
        return None;
    }
    if key.value("SystemComponent").is_some_and(|value| value.is_set()) {
        return None;
    }
    Some(InstalledProgram {
        display_name,
        display_version: key.text("DisplayVersion").unwrap_or_default(),
        publisher: key.text("Publisher").unwrap_or_default(),
        install_location: key.text("InstallLocation").unwrap_or_default(),
        uninstall_string: key.text("UninstallString").unwrap_or_default(),
        display_icon: key.text("DisplayIcon").unwrap_or_default(),
        estimated_size: key.dword("EstimatedSize").unwrap_or(0) as u64,
        no_modify: key.value("NoModify").is_some_and(|value| value.is_set()),
        no_remove: key.value("NoRemove").is_some_and(|value| value.is_set()),
        scope,
        key_path: key.path.clone(),
    })
}

/// The cached program list, so opening Add or Remove Programs is instant.
///
/// The registry is re-read when the cache is older than a few seconds, which
/// is how an installer that has just finished shows up without the user
/// having to ask for a refresh.
fn cache() -> &'static std::sync::Mutex<Option<(Instant, Vec<InstalledProgram>)>> {
    static CACHE: std::sync::Mutex<Option<(Instant, Vec<InstalledProgram>)>> =
        std::sync::Mutex::new(None);
    &CACHE
}

/// How long a cached program list stays valid.
const CACHE_LIFETIME: Duration = Duration::from_secs(5);

/// The installed programs, from a short-lived cache.
///
/// # Panics
///
/// Never: a poisoned cache is replaced rather than propagated, because a
/// stale list is better than a panic in a menu.
pub fn cached_programs() -> Vec<InstalledProgram> {
    let now = Instant::now();
    if let Ok(guard) = cache().lock() {
        if let Some((taken, programs)) = guard.as_ref() {
            if now.duration_since(*taken) < CACHE_LIFETIME {
                return programs.clone();
            }
        }
    }
    let programs = installed_programs();
    if let Ok(mut guard) = cache().lock() {
        *guard = Some((now, programs.clone()));
    }
    programs
}

/// Drops the cached program list, so the next read sees the registry again.
///
/// Called after an installer finishes, so the new program appears at once.
pub fn invalidate_cache() {
    if let Ok(mut guard) = cache().lock() {
        *guard = None;
    }
}

/// Finds a registered program by the name the user sees.
///
/// The match ignores case, as the Start menu's program list does.
pub fn find_by_name(name: &str) -> Option<InstalledProgram> {
    cached_programs()
        .into_iter()
        .find(|program| program.display_name.eq_ignore_ascii_case(name))
}

/// The host path of a program's executable, if it can be found.
///
/// `DisplayIcon` is the only place an installer reliably records the
/// executable, so that is where the answer comes from. A program that
/// registered no icon is looked up inside its install folder instead.
pub fn executable_host_path(program: &InstalledProgram, vfs: &Vfs) -> Option<PathBuf> {
    if let Some(exe) = program.executable() {
        let host = vfs.resolve(&exe.replace('\\', "/"));
        if host.is_file() {
            return Some(host);
        }
    }
    let location = program.install_location.replace('\\', "/");
    if location.is_empty() {
        return None;
    }
    let folder = vfs.resolve(&location);
    largest_executable(&folder)
}

/// The largest `.exe` in a folder, which is the program's own binary.
///
/// Installers put the program next to its uninstaller, and the uninstaller is
/// the smaller of the two, so size picks the right one.
fn largest_executable(folder: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(folder).ok()?;
    let mut best: Option<(u64, PathBuf)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("exe") {
            continue;
        }
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
        let bigger = best.as_ref().is_none_or(|(current, _)| size > *current);
        if bigger {
            best = Some((size, path));
        }
    }
    best.map(|(_, path)| path)
}

/// Starts an installed program under Wine.
///
/// The program opens in its own window, the way any Wine program does; the
/// shell's job is to start it, not to host it.
///
/// # Errors
///
/// Returns the spawn error when Wine could not be started, and an
/// [`io::ErrorKind::NotFound`] error when the program registered no executable
/// this shell can find.
pub fn launch(program: &InstalledProgram, vfs: &Vfs) -> io::Result<()> {
    let exe = executable_host_path(program, vfs).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "The executable for {} could not be found. The program may be uninstalled.",
                program.display_name
            ),
        )
    })?;
    let folder = exe.parent().map(Path::to_path_buf);
    let mut command = std::process::Command::new(crate::platform::wine::wine_program());
    command.arg(&exe).env("WINEPREFIX", crate::platform::wine::prefix());
    if let Some(folder) = folder {
        command.current_dir(folder);
    }
    command.spawn().map(|_| ())
}

/// Runs a program's uninstaller.
///
/// The uninstall string is the installer's own command line, so it is used
/// as written — argument switches included. Only the program part is
/// translated into a host path.
///
/// # Errors
///
/// Returns an error when the program forbids removal, when it registered no
/// uninstaller, or when the uninstaller could not be started.
pub fn uninstall(program: &InstalledProgram, vfs: &Vfs) -> io::Result<()> {
    if program.no_remove {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "{} cannot be uninstalled. The installer does not allow it.",
                program.display_name
            ),
        ));
    }
    let (program_path, arguments) = split_command_line(&program.uninstall_string);
    if program_path.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "{} did not register an uninstaller.",
                program.display_name
            ),
        ));
    }
    let mut command = std::process::Command::new(crate::platform::wine::wine_program());
    command.args(arguments);
    if is_windows_path(&program_path) {
        let host = vfs.resolve(&program_path.replace('\\', "/"));
        if !host.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!(
                    "The uninstaller for {} could not be found.",
                    program.display_name
                ),
            ));
        }
        command.arg(host);
    } else {
        // A bare command such as `MsiExec.exe` lives in the prefix's own
        // system folder, and Wine resolves it there.
        command.arg(program_path);
    }
    command.env("WINEPREFIX", crate::platform::wine::prefix());
    command.spawn().map(|_| ())
}

/// Whether a command's program part is a Windows path rather than a name.
fn is_windows_path(program: &str) -> bool {
    let bytes = program.as_bytes();
    bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic()
}

/// Splits a Windows command line into its program and its arguments.
///
/// The uninstall strings installers write are ordinary command lines: the
/// program may be quoted, and the arguments follow it. Quotes are honoured so
/// a path with spaces stays one argument.
fn split_command_line(line: &str) -> (String, Vec<String>) {
    let mut arguments = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut started = false;
    for character in line.chars() {
        match character {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    arguments.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            c => {
                current.push(c);
                started = true;
            }
        }
    }
    if started {
        arguments.push(current);
    }
    match arguments.split_first() {
        Some((program, rest)) => (program.clone(), rest.to_vec()),
        None => (String::new(), Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A hive holding one program and one hidden component.
    const HIVE: &str = r##"
WINE REGISTRY Version 2
;; All keys relative to REGISTRY\\Machine

[Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{AAA}] 1779908346
"DisplayName"="Contoso Widgets"
"DisplayVersion"="1.00.0000"
"Publisher"="Contoso"
"InstallLocation"="C:\\Program Files\\Contoso"
"UninstallString"="\"C:\\Program Files\\Contoso\\unins000.exe\" /I"
"DisplayIcon"="C:\\Program Files\\Contoso\\contoso.exe,0"
"EstimatedSize"=dword:00001000

[Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{BBB}] 1779908346
"DisplayName"="Windows Component"
"SystemComponent"=dword:00000001
"##;

    /// A program entry becomes an installed program.
    #[test]
    fn reads_a_program_entry() {
        let hive = Hive::parse(HIVE);
        let mut programs = Vec::new();
        collect(&hive, UNINSTALL_KEY, Scope::Machine, &mut programs);
        assert_eq!(programs.len(), 1, "the system component must be hidden");
        let program = &programs[0];
        assert_eq!(program.display_name, "Contoso Widgets");
        assert_eq!(program.display_version, "1.00.0000");
        assert_eq!(program.publisher, "Contoso");
        assert_eq!(program.estimated_size, 4096);
        assert!(!program.no_remove);
        assert_eq!(program.caption(), "Contoso Widgets (1.00.0000)");
    }

    /// The icon index suffix is removed from the executable path.
    #[test]
    fn reads_the_executable_from_the_icon() {
        let hive = Hive::parse(HIVE);
        let mut programs = Vec::new();
        collect(&hive, UNINSTALL_KEY, Scope::Machine, &mut programs);
        assert_eq!(
            programs[0].executable().as_deref(),
            Some(r"C:\Program Files\Contoso\contoso.exe")
        );
    }

    /// An uninstall string is split into its program and its arguments.
    #[test]
    fn splits_an_uninstall_command_line() {
        let (program, arguments) =
            split_command_line(r#""C:\Program Files\Contoso\unins000.exe" /I"#);
        assert_eq!(program, r"C:\Program Files\Contoso\unins000.exe");
        assert_eq!(arguments, ["/I"]);

        let (program, arguments) = split_command_line("MsiExec.exe /I{1234-5678}");
        assert_eq!(program, "MsiExec.exe");
        assert_eq!(arguments, ["/I{1234-5678}"]);
    }

    /// A program that forbids removal cannot be uninstalled.
    #[test]
    fn a_program_may_forbid_removal() {
        let program = InstalledProgram {
            display_name: "Locked".to_owned(),
            display_version: String::new(),
            publisher: String::new(),
            install_location: String::new(),
            uninstall_string: r"C:\locked.exe".to_owned(),
            display_icon: String::new(),
            estimated_size: 0,
            no_modify: false,
            no_remove: true,
            scope: Scope::Machine,
            key_path: String::new(),
        };
        let vfs = Vfs::default();
        let error = uninstall(&program, &vfs).expect_err("removal must be refused");
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    }
}

