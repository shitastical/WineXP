//! Real per-user WineXP installation. Never formats disks or removes a Wine
//! prefix.
//!
//! Everything installed lives under the user's own directories, so no step
//! needs root:
//!
//! * `<data>/winxp/WineXP.AppImage` — the application (one file)
//! * `~/.local/bin/winxp` — launcher on `PATH`
//! * `<xdg-data>/applications/winxp.desktop` — Start-menu entry named "WineXP"
//! * `<xdg-data>/icons/hicolor/<size>/apps/winxp.png` plus pixmap fallbacks
//! * `<data>/winxp/installation.json` — receipt, read by [`installed`]
//!
//! Menu and icon cache refreshes are best-effort and never fail an install;
//! only an app copy that cannot prove its own version fails one. Uninstall is
//! the mirror image: it removes exactly the files this module wrote and leaves
//! accounts, settings, documents, backups and the Wine prefix untouched.

use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

/// The record written after a successful install, and the proof [`installed`]
/// checks for.
///
/// # Invariants
///
/// `application` is the absolute path of the installed app. A receipt whose
/// application file has since been deleted means "not installed", which is why
/// [`installed`] validates it instead of trusting the file's presence.
#[derive(Serialize, Deserialize)]
pub struct Receipt {
    /// Absolute path of the installed application.
    pub application: PathBuf,
    /// Version string the app reported during its self-check.
    pub version: String,
    /// RFC 3339 timestamp of the install.
    pub installed_at: String,
}

/// The installed application file.
pub fn application_path() -> PathBuf {
    crate::core::settings::data_dir().join("WineXP.AppImage")
}

/// The install receipt written next to the application.
fn receipt_path() -> PathBuf {
    crate::core::settings::data_dir().join("installation.json")
}

/// Whether WineXP is installed and its application file still exists.
///
/// A readable receipt alone is not enough: an interrupted manual cleanup can
/// leave the receipt behind after deleting the app, and reporting "installed"
/// then would mislead both the user and the updater.
pub fn installed() -> bool {
    std::fs::read(receipt_path())
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Receipt>(&bytes).ok())
        .is_some_and(|receipt| receipt.application.is_file())
}

/// The file to copy into the install location.
///
/// Inside an AppImage, `$APPIMAGE` names the mounted bundle. Everywhere else
/// (a `cargo run`, a development build) the running executable is the source,
/// which is what makes `--install` testable from a checkout.
fn source_path() -> io::Result<PathBuf> {
    std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
        .map(Ok)
        .unwrap_or_else(std::env::current_exe)
}

/// Quotes a path for `/bin/sh`.
fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
}

/// The user's home directory, required for a per-user install.
fn home_dir() -> io::Result<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
        .ok_or_else(|| io::Error::other("HOME is not set. Cannot create a per-user launcher."))
}

/// XDG data dir: absolute `$XDG_DATA_HOME`, else `~/.local/share`.
fn xdg_data(home: &Path) -> PathBuf {
    match std::env::var_os("XDG_DATA_HOME").map(PathBuf::from) {
        Some(dir) if dir.is_absolute() => dir,
        _ => home.join(".local/share"),
    }
}

/// The directory that holds `applications/`, `icons/` and `pixmaps/`.
///
/// It is the parent of WineXP's own data directory, which keeps integration
/// files in the same XDG tree as the app rather than inventing a second root.
fn install_base(data: &Path, home: &Path) -> PathBuf {
    data.parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| xdg_data(home))
}

/// Desktop-entry `Exec=` value: absolute path, quoted per the freedesktop
/// spec (double quotes), so `$HOME` with spaces works on every distro/menu.
fn exec_line(launcher: &Path) -> String {
    let quoted = format!(
        "\"{}\"",
        launcher.display().to_string().replace('"', "\\\"")
    );
    format!("{quoted} %U")
}

/// The Start-menu entry contents.
///
/// `TryExec` and `Icon=winxp` are what the menu uses to decide the entry is
/// valid; `StartupWMClass` groups the running window with this launcher.
fn desktop_entry(launcher: &Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nVersion=1.0\nName=WineXP\nGenericName=Windows XP desktop\nComment=Windows XP desktop for Linux with Wine integration\nExec={}\nTryExec={}\nIcon=winxp\nTerminal=false\nCategories=System;\nKeywords=windows;xp;wine;desktop;\nStartupNotify=true\nStartupWMClass=WineXP\n",
        exec_line(launcher),
        launcher.display(),
    )
}

/// Runs a command for its side effect, ignoring a missing program.
///
/// Cache refreshers are optional on minimal systems, so "not installed" must
/// not be reported as an install failure.
fn run_quietly(program: &str, args: &[&str]) {
    let _ = std::process::Command::new(program).args(args).output();
}

/// Refreshes menu and icon caches after the entry and icons change.
///
/// Best-effort by design: every desktop environment updates these databases on
/// its own eventually, so a missing helper is a delay, not an error.
fn refresh_menu_caches(data: &Path, progress: &mut impl FnMut(&str)) {
    let applications = data.join("applications");
    validate_desktop_entry(&applications.join("winxp.desktop"), progress);
    run_quietly(
        "update-desktop-database",
        &[&applications.to_string_lossy()],
    );
    run_quietly(
        "gtk-update-icon-cache",
        &["-f", "-t", &data.join("icons/hicolor").to_string_lossy()],
    );
    run_quietly(
        "xdg-desktop-menu",
        &[
            "install",
            "--novendor",
            &applications.join("winxp.desktop").to_string_lossy(),
        ],
    );
}

/// Reports a desktop entry that the validator rejects, without failing.
fn validate_desktop_entry(entry: &Path, progress: &mut impl FnMut(&str)) {
    let Ok(output) = std::process::Command::new("desktop-file-validate")
        .arg(entry)
        .output()
    else {
        return;
    };
    if output.status.success() {
        return;
    }
    progress(&format!(
        "Desktop entry note: {}",
        String::from_utf8_lossy(&output.stdout).trim()
    ));
}

/// The WineXP application icon at every size a menu, dock or file manager may
/// ask for, plus the unscaled original.
const ICON_SIZES: &[u16] = &[16, 32, 48, 64, 128, 256, 512];

/// The embedded PNG for one icon size.
///
/// Sizes outside the table fall back to 256 px; callers only pass members of
/// [`ICON_SIZES`], so the fallback exists to keep the match total.
fn icon_bytes(size: u16) -> &'static [u8] {
    match size {
        16 => include_bytes!("../../assets/winxp-icons/16x16.png"),
        32 => include_bytes!("../../assets/winxp-icons/32x32.png"),
        48 => include_bytes!("../../assets/winxp-icons/48x48.png"),
        64 => include_bytes!("../../assets/winxp-icons/64x64.png"),
        128 => include_bytes!("../../assets/winxp-icons/128x128.png"),
        512 => include_bytes!("../../assets/winxp-icons/512x512.png"),
        _ => include_bytes!("../../assets/winxp-icons/256x256.png"),
    }
}

/// Copies the WineXP icon to every location menus actually read, each at its
/// own resolution so no desktop has to downscale a 512 px PNG itself.
fn install_icons(data: &Path, progress: &mut impl FnMut(&str)) {
    for &size in ICON_SIZES {
        let relative = format!("icons/hicolor/{size}x{size}/apps/winxp.png");
        write_icon(&data.join(relative), icon_bytes(size), progress);
    }
    // Menus that only read the flat locations still get the 256 px icon.
    let flat = icon_bytes(256);
    for relative in [
        "pixmaps/winxp.png",
        "icons/winxp.png",
        "share/pixmaps/winxp.png",
    ] {
        write_icon(&data.join(relative), flat, progress);
    }
}

/// Writes one icon file, noting failures without aborting the install.
fn write_icon(target: &Path, bytes: &[u8], progress: &mut impl FnMut(&str)) {
    let Some(parent) = target.parent() else {
        return;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    if std::fs::write(target, bytes).is_err() {
        progress(&format!("Icon note: could not write {}", target.display()));
    }
}

/// Installs WineXP for the current user and returns the written receipt.
///
/// # Arguments
///
/// * `progress` - receives human-readable status lines, in order, for the
///   installer's log or console.
///
/// # Errors
///
/// Fails when the home directory is unknown, a required directory or file
/// cannot be written, or the copied application does not pass its own
/// `--version` self-check. A failed self-check leaves any previous install in
/// place untouched.
pub fn install(mut progress: impl FnMut(&str)) -> io::Result<Receipt> {
    let home = home_dir()?;
    let data = crate::core::settings::data_dir();
    let base = install_base(&data, &home);
    let source = source_path()?;

    progress("Preparing per-user application directories…");
    create_install_dirs(&home, &base)?;

    progress("Copying the WineXP application…");
    let application = install_application(&data, &source, &mut progress)?;

    progress("Creating the WineXP launcher and Start-menu entry…");
    let launcher = write_launcher(&home, &application)?;
    install_icons(&base, &mut progress);
    let desktop_path = write_desktop_entry(&base, &launcher)?;
    refresh_menu_caches(&base, &mut progress);
    verify_desktop_entry(&desktop_path)?;

    progress("Recording installation and update configuration…");
    configure_update_timer(&home, &application, &mut progress)?;

    let receipt = write_receipt(&data, application)?;
    progress(
        "Installation complete. WineXP is in your applications menu. Your Linux files and Wine prefix were preserved.",
    );
    Ok(receipt)
}

/// Creates every directory the install writes into.
fn create_install_dirs(home: &Path, base: &Path) -> io::Result<()> {
    std::fs::create_dir_all(crate::core::settings::data_dir())?;
    std::fs::create_dir_all(home.join(".local/bin"))?;
    std::fs::create_dir_all(base.join("applications"))?;
    std::fs::create_dir_all(base.join("icons/hicolor/256x256/apps"))?;
    Ok(())
}

/// Copies the running application into place, keeping the previous copy.
///
/// The new binary is staged, executed once to prove it reports the expected
/// version, and only then renamed over the live path. A staging failure
/// therefore never damages a working installation.
fn install_application(
    data: &Path,
    source: &Path,
    progress: &mut impl FnMut(&str),
) -> io::Result<PathBuf> {
    let application = application_path();
    if is_same_file(source, &application) {
        return Ok(application);
    }

    let staging = data.join("WineXP.installing");
    copy_executable(source, &staging)?;

    progress("Verifying the installed application…");
    verify_staged_application(&staging)?;

    let previous = data.join("WineXP.AppImage.previous");
    if application.exists() {
        std::fs::copy(&application, &previous)?;
    }
    std::fs::rename(&staging, &application)?;
    Ok(application)
}

/// Whether two paths already resolve to the same installed file.
fn is_same_file(source: &Path, application: &Path) -> bool {
    std::fs::canonicalize(source).ok() == std::fs::canonicalize(application).ok()
        && application.exists()
}

/// Copies an executable binary and marks the copy executable.
fn copy_executable(source: &Path, target: &Path) -> io::Result<()> {
    std::fs::copy(source, target)?;
    make_executable(target)
}

/// Gives `path` mode `0755`, the only permission bit an AppImage needs.
fn make_executable(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Runs the staged application's `--version` and compares it with this build.
///
/// This is the install's only real proof that the copied bytes are a working
/// WineXP rather than a truncated download.
fn verify_staged_application(staging: &Path) -> io::Result<()> {
    let output = std::process::Command::new(staging)
        .arg("--version")
        .env("APPIMAGE_EXTRACT_AND_RUN", "1")
        .output()?;
    let reported = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if output.status.success() && reported == crate::platform::update::display_version() {
        return Ok(());
    }
    Err(io::Error::other(
        "The copied application did not pass its version self-check. Existing installation was not replaced.",
    ))
}

/// Writes the `~/.local/bin/winxp` launcher script.
fn write_launcher(home: &Path, application: &Path) -> io::Result<PathBuf> {
    let launcher = home.join(".local/bin/winxp");
    let script = format!(
        "#!/bin/sh\n# WineXP per-user launcher; no privileged installation.\nexport APPIMAGE_EXTRACT_AND_RUN=1\nexec {} \"$@\"\n",
        shell_quote(application)
    );
    std::fs::write(&launcher, script)?;
    make_executable(&launcher)?;
    Ok(launcher)
}

/// Writes the Start-menu entry and sets its permissions.
fn write_desktop_entry(base: &Path, launcher: &Path) -> io::Result<PathBuf> {
    let path = base.join("applications/winxp.desktop");
    std::fs::write(&path, desktop_entry(launcher))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644));
    }
    Ok(path)
}

/// Confirms the entry the menu will actually read is complete.
fn verify_desktop_entry(path: &Path) -> io::Result<()> {
    let entry = std::fs::read_to_string(path).unwrap_or_default();
    if entry.contains("Name=WineXP") && entry.contains("Icon=winxp") {
        return Ok(());
    }
    Err(io::Error::other(
        "The Start-menu entry was written but failed verification.",
    ))
}

/// Installs and enables the per-user daily update check, when systemd exists.
///
/// The timer only *stages* a verified release; replacement still goes through
/// the updater's backup, self-check and rollback path at the next launch.
fn configure_update_timer(
    home: &Path,
    application: &Path,
    progress: &mut impl FnMut(&str),
) -> io::Result<()> {
    if !user_systemd_available() {
        progress("User service manager unavailable; use Windows Update to check for updates.");
        return Ok(());
    }
    let unit_dir = home.join(".config/systemd/user");
    write_update_units(&unit_dir, application)?;
    enable_update_timer(progress);
    Ok(())
}

/// Whether `systemctl --user` can talk to a user session manager.
fn user_systemd_available() -> bool {
    std::process::Command::new("systemctl")
        .args(["--user", "show-environment"])
        .output()
        .is_ok_and(|output| output.status.success())
}

/// Writes the service and timer unit files for the update check.
fn write_update_units(unit_dir: &Path, application: &Path) -> io::Result<()> {
    std::fs::create_dir_all(unit_dir)?;
    let executable = systemd_escape(application);
    std::fs::write(
        unit_dir.join("winxp-update.service"),
        format!(
            "[Unit]\nDescription=WineXP verified update check\n[Service]\nType=oneshot\nEnvironment=APPIMAGE_EXTRACT_AND_RUN=1\nExecStart=\"{executable}\" --stage-update\n"
        ),
    )?;
    std::fs::write(
        unit_dir.join("winxp-update.timer"),
        "[Unit]\nDescription=WineXP automatic updates\n[Timer]\nOnBootSec=5min\nOnUnitActiveSec=1d\nPersistent=true\n[Install]\nWantedBy=timers.target\n",
    )
}

/// Escapes a path for a systemd `ExecStart=` line.
///
/// Backslashes and quotes are literal inside the quoted argument, and `%` is a
/// unit specifier, so all three are escaped.
fn systemd_escape(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%")
}

/// Reloads the user manager and starts the timer, reporting either outcome.
fn enable_update_timer(progress: &mut impl FnMut(&str)) {
    let reloaded = std::process::Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .status()
        .is_ok_and(|status| status.success());
    let enabled = std::process::Command::new("systemctl")
        .args(["--user", "enable", "--now", "winxp-update.timer"])
        .status()
        .is_ok_and(|status| status.success());

    if reloaded && enabled {
        progress("Configured the per-user daily verified update timer.");
        return;
    }
    progress("Automatic update timer could not start; use Windows Update to check for updates.");
}

/// Writes the install receipt atomically and returns it.
fn write_receipt(data: &Path, application: PathBuf) -> io::Result<Receipt> {
    let receipt = Receipt {
        application,
        version: crate::platform::update::display_version(),
        installed_at: chrono::Local::now().to_rfc3339(),
    };
    let temporary = data.join("installation.json.tmp");
    std::fs::write(&temporary, serde_json::to_vec_pretty(&receipt)?)?;
    std::fs::rename(temporary, receipt_path())?;
    Ok(receipt)
}

/// Removes only WineXP-owned integration: the app copy, launcher, menu entry,
/// icons and update timer.
///
/// Never touches accounts, settings, documents, backups or the Wine prefix.
/// Every removal is best-effort because a missing file is already the desired
/// end state.
pub fn uninstall(mut progress: impl FnMut(&str)) -> io::Result<()> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let data = crate::core::settings::data_dir();
    let base = install_base(&data, &home);

    remove_installed_files(&home, &data, &base);
    disable_update_units(&home);
    refresh_menu_caches(&base, &mut progress);

    progress(
        "WineXP removed. Settings, accounts, documents, backups and Wine programs were preserved.",
    );
    Ok(())
}

/// Deletes the application copy, launcher, entry, receipt and icons.
fn remove_installed_files(home: &Path, data: &Path, base: &Path) {
    let files = [
        application_path(),
        data.join("WineXP.AppImage.previous"),
        data.join("installation.json"),
        home.join(".local/bin/winxp"),
        base.join("applications/winxp.desktop"),
        base.join("icons/winxp.png"),
        base.join("pixmaps/winxp.png"),
        base.join("share/pixmaps/winxp.png"),
    ];
    for path in files {
        let _ = std::fs::remove_file(path);
    }
    for size in ICON_SIZES {
        let icon = base.join(format!("icons/hicolor/{size}x{size}/apps/winxp.png"));
        let _ = std::fs::remove_file(icon);
    }
}

/// Stops, disables and deletes the per-user update units.
fn disable_update_units(home: &Path) {
    for unit in ["winxp-update.timer", "winxp-update.service"] {
        run_quietly("systemctl", &["--user", "disable", "--now", unit]);
        let path = home.join(format!(".config/systemd/user/{unit}"));
        let _ = std::fs::remove_file(path);
    }
    run_quietly("systemctl", &["--user", "daemon-reload"]);
}

/// Diagnostics for `--installation-status`, one line per fact.
///
/// The list is deliberately plain text: it is printed by the CLI, pasted into
/// bug reports, and never parsed.
pub fn capabilities() -> Vec<String> {
    let mut result = vec![
        format!(
            "Platform: {} / {}",
            std::env::consts::OS,
            std::env::consts::ARCH
        ),
        format!("Install location: {}", application_path().display()),
        format!("Wine prefix: {}", crate::platform::wine::prefix().display()),
        wine_status(),
    ];
    if let Some(session) = session_status() {
        result.push(session);
    }
    result.push("Browser requires WebKitGTK 4.1 and Python GI/Cairo bindings".to_owned());
    result
}

/// Whether Wine is present, worded as a capability rather than an error.
fn wine_status() -> String {
    if crate::platform::wine::is_available() {
        "Wine detected".to_owned()
    } else {
        "Wine not found — Windows applications require Wine to be installed".to_owned()
    }
}

/// Which display protocol the shell is running on, when one is detectable.
fn session_status() -> Option<String> {
    if std::env::var_os("DISPLAY").is_some() {
        return Some("X11/XWayland display detected".to_owned());
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        return Some("Wayland detected — browser currently requires XWayland".to_owned());
    }
    None
}

#[cfg(test)]
mod icon_tests {
    use super::*;

    /// Every launcher icon is square at its advertised size with transparent
    /// corners, which is what makes it read as an icon rather than a tile.
    #[test]
    fn launcher_icons_have_transparent_backgrounds() {
        for &size in ICON_SIZES {
            let bytes = icon_bytes(size);
            let image = image::load_from_memory(bytes)
                .unwrap_or_else(|e| panic!("failed to decode {size}x{size} icon: {e}"))
                .to_rgba8();
            assert_eq!(image.dimensions(), (size as u32, size as u32));
            for (x, y) in [
                (0, 0),
                (size as u32 - 1, 0),
                (0, size as u32 - 1),
                (size as u32 - 1, size as u32 - 1),
            ] {
                let alpha = image.get_pixel(x, y)[3];
                assert_eq!(
                    alpha, 0,
                    "{size}x{size} icon corner ({x},{y}) must be transparent, got alpha={alpha}"
                );
            }
        }
    }
}
