//! Filesystem bridge to the host Wine prefix.
//!
//! `C:\` is mapped onto the user's real Wine `drive_c` (`$WINEPREFIX/drive_c`,
//! defaulting to `~/.wine/drive_c`), so Explorer and the Command Prompt read and
//! write the actual host Wine drive with full access. Paths are handled in XP
//! form (`C:\WINDOWS`, `C:/Documents and Settings/User`); resolution is clamped
//! to the drive root so `..` can never escape it.
//!
//! This module owns three things that are easy to get wrong, and are therefore
//! kept in one place:
//!
//! * **Path translation.** [`normalize_path`], [`join`], [`dirname`] and
//!   [`basename`] mirror the DiskManager (`dm.*`) that Reborn XP's `cmd.js` and
//!   `explorer.js` call, so the shell's path strings match the original UI.
//! * **Name validation.** [`validate_name`] reproduces Windows' forbidden
//!   characters and reserved device names; Explorer must refuse what XP refuses.
//! * **The Recycle Bin.** Deleted items move into `C:\.winxp-trash` under a
//!   timestamped id, with a sidecar `.origin.json` recording where they came
//!   from. See [`Vfs::recycle`] and [`Vfs::restore`].

use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::platform::wine::Drive;

/// Where the Recycle Bin lives inside `C:\`.
///
/// The leading dot keeps the folder out of the way in a real Wine drive while
/// staying visible to Explorer's own listing.
pub const TRASH_DIR: &str = ".winxp-trash";

/// The Recycle Bin in XP path form, the way Explorer refers to it.
pub const TRASH_XP: &str = "C:/.winxp-trash";

/// An item sitting in the Recycle Bin, as the user sees it.
///
/// The on-disk id and the user-visible name are deliberately separate: two
/// files called `note.txt` can be binned at once, so the id is the only stable
/// identity, while `name` is what Explorer prints.
#[derive(Clone, Debug)]
pub struct TrashEntry {
    /// The timestamped id used on disk; pass this to `restore`/`purge`.
    pub id: String,
    /// The name the item had before it was deleted.
    pub name: String,
    /// Where it came from, in XP form. Empty when the sidecar is missing.
    pub original: String,
    /// Whether the deleted item was a folder; decides the drawn icon.
    pub is_dir: bool,
    /// Size in bytes as reported by the filesystem (0 for most folders).
    pub size: u64,
}

/// Storage id for a recycled item.
///
/// The timestamp keeps ids unique so the bin can hold several files with the
/// same name, the trailing original name keeps the item recognisable from
/// disk alone when the sidecar file is lost, and the leading drive letter
/// records which drive's bin holds it.
///
/// # Arguments
///
/// * `xp` - the XP path the item was deleted from.
/// * `stamp` - nanoseconds since the Unix epoch, taken once per recycle.
/// * `drive` - the drive the item was deleted from.
fn trash_id(xp: &str, stamp: u128, drive: char) -> String {
    format!(
        "{}-{:x}-{}",
        drive.to_ascii_lowercase(),
        stamp,
        basename(xp)
    )
}

/// The drive letter a recycled item's id names, if it names one.
///
/// Ids written before the bins were per drive start with the timestamp
/// instead, and are recognised by not starting with a letter.
fn id_drive(id: &str) -> Option<char> {
    let mut characters = id.chars();
    let letter = characters.next()?;
    let separator = characters.next()?;
    if separator == '-' && letter.is_ascii_alphabetic() {
        return Some(letter.to_ascii_uppercase());
    }
    None
}

/// The name to show for an item whose original path is `xp`.
fn display_name(xp: &str) -> String {
    basename(&normalize_path(xp))
}

/// The sidecar file that records a recycled item's original location.
fn origin_file(id: &str) -> String {
    format!(".{id}.origin.json")
}

/// Whether `name` is a sidecar file rather than a recycled item.
///
/// Listings must skip these: they are bookkeeping, not user data.
fn is_origin_file(name: &str) -> bool {
    name.starts_with('.') && name.ends_with(".origin.json")
}

/// Reads the recorded original path for a recycled id.
///
/// Returns `None` for a missing or unreadable sidecar; callers treat that as
/// "origin unknown" rather than losing the item.
fn read_origin(trash: &Path, id: &str) -> Option<String> {
    let bytes = std::fs::read(trash.join(origin_file(id))).ok()?;
    let document: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    document.get("original")?.as_str().map(str::to_owned)
}

/// Writes the sidecar that lets a recycled item be restored.
///
/// `deleted_at` is stored as a string because that is what the original
/// simulator's json did, and existing bins must keep loading.
fn write_origin_record(path: &Path, original: &str, stamp: u128) -> io::Result<()> {
    let document = serde_json::json!({
        "original": original,
        "deleted_at": stamp.to_string(),
    });
    std::fs::write(path, serde_json::to_vec(&document)?)
}

/// Nanoseconds since the Unix epoch, or 0 if the clock is before it.
fn now_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

/// A directory entry as returned by [`Vfs::list`].
#[derive(Clone, Debug)]
pub struct Entry {
    /// The name shown in a file listing.
    pub name: String,
    /// Stable identity used for selection. Normally the same as `name`; in the
    /// Recycle Bin it is the on-disk id, because two deleted files can share a
    /// name and must still be separately selectable.
    pub id: String,
    /// Whether this entry is a folder; drives the icon and double-click action.
    pub is_dir: bool,
    /// Size in bytes, 0 for folders on most filesystems.
    pub size: u64,
    /// Last modification time, when the filesystem reports one.
    pub modified: Option<SystemTime>,
}

/// The host drive backing `C:\`.
#[derive(Clone)]
pub struct Vfs {
    /// Host directory that `C:\` maps onto, resolved once at construction.
    root: PathBuf,
    /// Every drive the prefix exposes, keyed by its upper-case letter.
    ///
    /// `C:` is always present; the others come from the prefix's `dosdevices`
    /// folder, which is where Wine records the `Z:` mapping to the host root
    /// and any optical drive the user has mounted.
    drives: std::collections::BTreeMap<char, PathBuf>,
}

impl Vfs {
    /// Opens the Wine prefix and every drive it exposes.
    ///
    /// `WINXP_DRIVE_C` overrides the `C:\` location, otherwise
    /// `$WINEPREFIX/drive_c` (default `~/.wine/drive_c`) is used. The path is
    /// not created here: a missing drive surfaces as an error from the first
    /// read, which the caller can report instead of silently operating on an
    /// empty tree.
    pub fn new() -> Self {
        let root = drive_c();
        let mut drives = std::collections::BTreeMap::new();
        drives.insert('C', root.clone());
        for (letter, target) in prefix_drives() {
            drives.insert(letter, target);
        }
        // `C:` always wins over a `dosdevices` link, so the drive the shell
        // was pointed at is the drive it reads.
        drives.insert('C', root.clone());
        Self { root, drives }
    }

    /// The drives the prefix exposes, as Windows shows them.
    ///
    /// The list is what My Computer and Explorer's drive list draw, and it is
    /// read from the prefix's `dosdevices` folder, so it matches what Wine
    /// itself would show for the same prefix.
    pub fn drives(&self) -> Vec<Drive> {
        self.drives
            .iter()
            .map(|(letter, target)| Drive {
                letter: *letter,
                target: target.clone(),
            })
            .collect()
    }

    /// The host directory a drive letter points at.
    ///
    /// `None` for a letter the prefix does not define, so callers can tell
    /// "no such drive" from "an empty drive".
    pub fn drive_root(&self, letter: char) -> Option<&Path> {
        self.drives.get(&letter.to_ascii_uppercase()).map(PathBuf::as_path)
    }

    /// Maps an XP path to a host path inside the drive it names.
    ///
    /// `..` components pop one directory but never above the drive root, so a
    /// hostile or buggy path cannot read outside the drive.
    ///
    /// # Arguments
    ///
    /// * `xp` - a path in XP form, with either separator and an optional drive
    ///   designator (`C:\WINDOWS`, `C:/Users`, `\WINDOWS`).
    pub fn resolve(&self, xp: &str) -> PathBuf {
        let base = self.base_for(xp);
        let mut out = base.clone();
        for part in xp_segments(xp) {
            if part == ".." {
                if out != base {
                    out.pop();
                }
                continue;
            }
            out.push(part);
        }
        out
    }

    /// The host directory an XP path's drive letter points at.
    ///
    /// A path without a drive designator is relative to `C:\`, as it is in
    /// Windows. A letter the prefix does not define falls back to `C:\` rather
    /// than to the host root, so a mistyped `X:\` can never expose `/`.
    fn base_for(&self, xp: &str) -> PathBuf {
        match drive_letter_of(xp) {
            Some(letter) => self
                .drives
                .get(&letter)
                .cloned()
                .unwrap_or_else(|| self.root.clone()),
            None => self.root.clone(),
        }
    }

    /// Whether anything exists at `xp`.
    pub fn exists(&self, xp: &str) -> bool {
        self.resolve(xp).exists()
    }

    /// Whether `xp` names a folder.
    pub fn is_dir(&self, xp: &str) -> bool {
        self.resolve(xp).is_dir()
    }

    /// Whether `xp` names a regular file.
    pub fn is_file(&self, xp: &str) -> bool {
        self.resolve(xp).is_file()
    }

    /// Creates a folder without overwriting anything already present.
    ///
    /// # Errors
    ///
    /// Returns [`io::ErrorKind::AlreadyExists`] when the name is taken and
    /// [`io::ErrorKind::InvalidInput`] when `name` is not a legal Windows name.
    pub fn create_folder(&self, directory: &str, name: &str) -> io::Result<()> {
        validate_name(name)?;
        std::fs::create_dir(self.resolve(&join(directory, name)))
    }

    /// Renames within the same directory; refuses to overwrite an existing item.
    ///
    /// # Errors
    ///
    /// Returns [`io::ErrorKind::AlreadyExists`] rather than replacing a sibling,
    /// matching Explorer's "A file with that name already exists" behaviour.
    pub fn rename(&self, path: &str, name: &str) -> io::Result<()> {
        validate_name(name)?;
        let destination = self.resolve(&join(&dirname(path), name));
        if destination.exists() {
            return Err(already_exists("An item with that name already exists."));
        }
        std::fs::rename(self.resolve(path), destination)
    }

    /// Copies or moves an item into a folder without replacing existing content.
    ///
    /// # Arguments
    ///
    /// * `source` - XP path of the file or folder to transfer.
    /// * `directory` - XP path of the destination folder.
    /// * `moving` - true to move, false to copy.
    ///
    /// # Errors
    ///
    /// Refuses to copy a folder into itself (which would recurse forever) and
    /// refuses to overwrite a destination item.
    pub fn transfer(&self, source: &str, directory: &str, moving: bool) -> io::Result<()> {
        let source = normalize_path(source);
        let destination = join(directory, &basename(&source));
        check_transfer_targets(&source, &destination)?;
        let from = self.resolve(&source);
        let to = self.resolve(&destination);
        if to.exists() {
            return Err(already_exists(
                "The destination already contains an item with this name.",
            ));
        }
        if moving {
            move_path(&from, &to)
        } else {
            copy_tree(&from, &to)
        }
    }

    /// Moves an item into WineXP's Recycle Bin, recording its original path.
    ///
    /// Items are stored under a timestamped id so two files of the same name can
    /// coexist in the bin; [`Vfs::list_trash`] maps those ids back to the names
    /// the user recognises.
    ///
    /// The sidecar is written before the move. If the move then fails the
    /// sidecar is removed again, so the bin never lists an item that is not
    /// there.
    ///
    /// # Errors
    ///
    /// Refuses the drive root and the bin itself, both of which would make the
    /// shell unrecoverable.
    pub fn recycle(&self, path: &str) -> io::Result<()> {
        let normalized = normalize_path(path);
        check_recyclable(&normalized)?;
        let drive = drive_letter_of(&normalized).unwrap_or('C');
        let trash = self.trash_root(drive)?;
        std::fs::create_dir_all(&trash)?;
        let stamp = now_nanos();
        let id = trash_id(&normalized, stamp, drive);
        let metadata = trash.join(origin_file(&id));
        write_origin_record(&metadata, &normalized, stamp)?;
        self.move_into_trash(path, &trash.join(id), &metadata)
    }

    /// The Recycle Bin folder of one drive.
    ///
    /// XP keeps a bin on every drive, and so does this. A drive the user
    /// cannot write to — `Z:` usually maps to the host root — falls back to
    /// the `C:` bin, so deleting something there still works instead of
    /// failing with a permission error the user cannot act on.
    fn trash_root(&self, drive: char) -> io::Result<PathBuf> {
        let candidate = self
            .drive_root(drive)
            .unwrap_or(&self.root)
            .join(TRASH_DIR);
        if std::fs::create_dir_all(&candidate).is_ok() {
            return Ok(candidate);
        }
        let fallback = self.root.join(TRASH_DIR);
        std::fs::create_dir_all(&fallback)?;
        Ok(fallback)
    }

    /// Every Recycle Bin folder the shell aggregates.
    ///
    /// XP's Recycle Bin shows the contents of all drives at once, so the
    /// listing walks every drive's bin.
    fn trash_roots(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for letter in self.drives.keys() {
            let candidate = self.drive_root(*letter).unwrap_or(&self.root).join(TRASH_DIR);
            if candidate.is_dir() {
                out.push(candidate);
            }
        }
        if !out.iter().any(|root| root == &self.root.join(TRASH_DIR)) {
            let fallback = self.root.join(TRASH_DIR);
            if fallback.is_dir() {
                out.push(fallback);
            }
        }
        out
    }

    /// The bin folder holding a particular recycled item.
    ///
    /// New ids name their drive; ids written by an earlier WineXP do not, so
    /// those are looked up in every bin.
    fn trash_root_for_id(&self, id: &str) -> Option<PathBuf> {
        if let Some(drive) = id_drive(id) {
            return self.trash_root(drive).ok();
        }
        self.trash_roots().into_iter().find(|root| root.join(id).exists())
    }

    /// Moves `path` into the bin, undoing the sidecar if the move fails.
    fn move_into_trash(&self, path: &str, destination: &Path, metadata: &Path) -> io::Result<()> {
        if let Err(error) = move_path(&self.resolve(path), destination) {
            let _ = std::fs::remove_file(metadata);
            return Err(error);
        }
        Ok(())
    }

    /// The Recycle Bin, as the user sees it: original names, original locations
    /// and when each item went in.
    ///
    /// Entries whose bookkeeping file is missing (hand-edited, or a partially
    /// emptied bin) are still listed, just with an unknown origin: a lost
    /// sidecar must not hide the user's data.
    ///
    /// # Errors
    ///
    /// A missing bin folder is an error here rather than an empty list, so the
    /// caller can distinguish "empty" from "this drive has no bin".
    pub fn list_trash(&self) -> io::Result<Vec<TrashEntry>> {
        let mut out = Vec::new();
        let mut found = false;
        for trash in self.trash_roots() {
            found = true;
            let Ok(entries) = std::fs::read_dir(&trash) else {
                continue;
            };
            for entry in entries.flatten() {
                let id = entry.file_name().to_string_lossy().into_owned();
                if is_origin_file(&id) {
                    continue;
                }
                out.push(self.trash_entry(entry.path(), id, &trash));
            }
        }
        if !found {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "This drive has no Recycle Bin.",
            ));
        }
        out.sort_by(|a, b| b.id.cmp(&a.id));
        Ok(out)
    }

    /// Builds one bin listing row, tolerating a missing size or sidecar.
    fn trash_entry(&self, path: PathBuf, id: String, trash: &Path) -> TrashEntry {
        let metadata = std::fs::metadata(&path).ok();
        let origin = read_origin(trash, &id);
        TrashEntry {
            name: origin
                .as_deref()
                .map(display_name)
                .unwrap_or_else(|| id.clone()),
            id,
            original: origin.unwrap_or_default(),
            is_dir: metadata.as_ref().is_some_and(|md| md.is_dir()),
            size: metadata.as_ref().map(|md| md.len()).unwrap_or(0),
        }
    }

    /// Restores a recycled item to its original location, never replacing a file.
    ///
    /// Missing parent folders are recreated: XP does the same, so restoring an
    /// item whose folder was deleted still works.
    ///
    /// # Errors
    ///
    /// Returns [`io::ErrorKind::AlreadyExists`] when something now occupies the
    /// original name. The item stays in the bin in that case.
    pub fn restore(&self, id: &str) -> io::Result<()> {
        validate_name(id)?;
        let trash = self
            .trash_root_for_id(id)
            .ok_or_else(|| invalid_data("The item is no longer in the Recycle Bin."))?;
        let metadata = trash.join(origin_file(id));
        let original =
            read_origin(&trash, id).ok_or_else(|| invalid_data("Original location is missing."))?;
        let destination = self.resolve(&original);
        if destination.exists() {
            return Err(already_exists(
                "The original location already contains an item with this name.",
            ));
        }
        let parent = destination
            .parent()
            .ok_or_else(|| invalid_input("Invalid destination."))?;
        std::fs::create_dir_all(parent)?;
        move_path(&trash.join(id), &destination)?;
        std::fs::remove_file(metadata)
    }

    /// Permanently deletes one item from the Recycle Bin.
    ///
    /// This is what Windows' own "Delete" does once an item is already in the
    /// bin: irreversible, and it must work even if the sidecar is damaged.
    pub fn purge(&self, id: &str) -> io::Result<()> {
        validate_name(id)?;
        let trash = self
            .trash_root_for_id(id)
            .ok_or_else(|| invalid_data("The item is no longer in the Recycle Bin."))?;
        let target = trash.join(id);
        let removed = if target.is_dir() {
            std::fs::remove_dir_all(&target)
        } else {
            std::fs::remove_file(&target)
        };
        // The bookkeeping file is disposable: clearing it must not make an
        // otherwise successful permanent delete look like a failure.
        let _ = std::fs::remove_file(trash.join(origin_file(id)));
        removed
    }

    /// Permanently deletes everything in the Recycle Bin.
    ///
    /// # Returns
    ///
    /// How many items were removed. Items that fail to delete (a file locked by
    /// a running Wine program, for instance) are skipped rather than aborting
    /// the whole empty, so one stuck file cannot block the rest.
    pub fn empty_trash(&self) -> io::Result<usize> {
        let items = self.list_trash()?;
        let mut removed = 0;
        for item in &items {
            if self.purge(&item.id).is_ok() {
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Lists the contents of a directory.
    ///
    /// `.` and `..` are omitted (the caller adds whatever navigation rows it
    /// shows), and folders sort before files, both case-insensitively, matching
    /// Explorer's default view.
    pub fn list(&self, xp: &str) -> io::Result<Vec<Entry>> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(self.resolve(xp))? {
            let entry = entry?;
            let md = entry.metadata()?;
            let name = entry.file_name().to_string_lossy().into_owned();
            out.push(Entry {
                id: name.clone(),
                name,
                is_dir: md.is_dir(),
                size: md.len(),
                modified: md.modified().ok(),
            });
        }
        sort_entries(&mut out);
        Ok(out)
    }
}

impl Default for Vfs {
    /// Uses the standard Wine drive, as [`Vfs::new`] does.
    fn default() -> Self {
        Self::new()
    }
}

/// Refuses transfers that would recurse or target the drive root.
fn check_transfer_targets(source: &str, destination: &str) -> io::Result<()> {
    if source == "C:/" || destination == source {
        return Err(invalid_input("Cannot copy a folder into itself."));
    }
    if destination.starts_with(&format!("{source}/")) {
        return Err(invalid_input("Cannot copy a folder into itself."));
    }
    Ok(())
}

/// Refuses to bin the drive root or anything inside the bin itself.
fn check_recyclable(normalized: &str) -> io::Result<()> {
    let rest = normalized
        .split_once(':')
        .map(|(_, rest)| rest.trim_start_matches('/'))
        .unwrap_or_default();
    let first = rest.split('/').next().unwrap_or_default();
    if first.is_empty() {
        return Err(invalid_input("This item cannot be recycled."));
    }
    if first.eq_ignore_ascii_case(TRASH_DIR) {
        return Err(invalid_input("This item cannot be recycled."));
    }
    Ok(())
}

/// Moves a file or directory, falling back to copy-and-delete across drives.
///
/// A rename cannot cross a filesystem boundary, and Wine's drives routinely
/// do: `Z:` is the host root, `C:` is inside the prefix. Explorer moves
/// between those all the time, so the fallback is the normal path, not an
/// edge case.
fn move_path(from: &Path, to: &Path) -> io::Result<()> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(_) => {
            copy_tree(from, to)?;
            let removed = if from.is_dir() {
                std::fs::remove_dir_all(from)
            } else {
                std::fs::remove_file(from)
            };
            removed
        }
    }
}

/// Sorts a listing the way Explorer's default view does: folders first, then
/// case-insensitive by name.
fn sort_entries(entries: &mut [Entry]) {
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

/// An `AlreadyExists` error carrying Explorer's wording.
fn already_exists(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::AlreadyExists, message)
}

/// An `InvalidInput` error carrying Explorer's wording.
fn invalid_input(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// An `InvalidData` error carrying Explorer's wording.
fn invalid_data(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// The host directory that backs `C:\`.
///
/// Order: `WINXP_DRIVE_C`, then `$WINEPREFIX/drive_c`, then `~/.wine/drive_c`.
/// Falling back to `/` matches the original simulator's "rooted at the host"
/// behaviour and keeps the shell usable when no prefix exists yet.
fn drive_c() -> PathBuf {
    if let Some(path) = std::env::var_os("WINXP_DRIVE_C") {
        return PathBuf::from(path);
    }
    let prefix = std::env::var_os("WINEPREFIX")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".wine")));
    match prefix {
        Some(prefix) => prefix.join("drive_c"),
        None => PathBuf::from("/"),
    }
}

/// Splits an XP path into its meaningful components.
///
/// The drive designator, empty segments and `.` entries are dropped; `..` is
/// preserved because [`Vfs::resolve`] has to see it in order to clamp it.
///
/// `C:\Documents and Settings\…` is rewritten to `C:\users\…`, and
/// `All Users` to `Public`, because that is the mapping Wine itself installs
/// in a prefix (a `Documents and Settings` link to `users`). Doing it here
/// means XP's own paths resolve even in a prefix where that link is missing.
fn xp_segments(xp: &str) -> Vec<String> {
    let slashed = xp.replace('\\', "/");
    let rest = if slashed.len() >= 2 && slashed.as_bytes()[1] == b':' {
        &slashed[2..]
    } else {
        slashed.as_str()
    };
    let mut parts: Vec<String> = rest
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .map(str::to_owned)
        .collect();
    if parts
        .first()
        .is_some_and(|first| first.eq_ignore_ascii_case("Documents and Settings"))
    {
        parts[0] = "users".to_owned();
        if parts
            .get(1)
            .is_some_and(|second| second.eq_ignore_ascii_case("All Users"))
        {
            parts[1] = "Public".to_owned();
        }
    }
    parts
}

/// The drive letter an XP path names, if it names one.
fn drive_letter_of(xp: &str) -> Option<char> {
    let bytes = xp.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return Some(bytes[0].to_ascii_uppercase() as char);
    }
    None
}

/// The drives a Wine prefix exposes, read from its `dosdevices` folder.
///
/// Wine records each mapping as a link: `c:` points at `../drive_c` and `z:`
/// at the host root. [`crate::platform::wine::drives`] resolves those links,
/// and this only picks the ones that are real drives.
fn prefix_drives() -> Vec<(char, PathBuf)> {
    crate::platform::wine::drives()
        .into_iter()
        .map(|drive| (drive.letter, drive.target))
        .collect()
}

/// Copies a file or a whole directory tree, refusing to follow symlinks.
///
/// Symlinks are rejected rather than copied: a link can point outside the Wine
/// drive, and Explorer's copy is expected to stay inside it.
fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    let metadata = std::fs::symlink_metadata(from)?;
    if metadata.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Copying symbolic links is not supported.",
        ));
    }
    if metadata.is_dir() {
        copy_directory(from, to)?;
    } else {
        copy_file(from, to, &metadata)?;
    }
    Ok(())
}

/// Recursively copies the contents of one directory into a newly created one.
fn copy_directory(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::create_dir(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        copy_tree(&entry.path(), &to.join(entry.file_name()))?;
    }
    Ok(())
}

/// Copies one regular file, preserving its permission bits.
///
/// `create_new` is deliberate: a concurrent copy must not silently replace a
/// file that appeared at the destination.
fn copy_file(from: &Path, to: &Path, metadata: &std::fs::Metadata) -> io::Result<()> {
    let mut source = std::fs::File::open(from)?;
    let mut destination = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)?;
    io::copy(&mut source, &mut destination)?;
    std::fs::set_permissions(to, metadata.permissions())
}

/// Validates a name the way Windows XP does before creating or renaming an item.
///
/// Rejecting these early gives the user the same refusal they would get in real
/// Explorer, instead of a host filesystem error that mentions paths they never
/// typed.
fn validate_name(name: &str) -> io::Result<()> {
    let malformed = name.is_empty()
        || name == "."
        || name == ".."
        || name.ends_with([' ', '.'])
        || name.chars().any(is_forbidden_name_char)
        || is_reserved_device_name(name);
    if malformed {
        return Err(invalid_input(
            "A file name cannot contain \\ / : * ? \" < > | or use a reserved device name.",
        ));
    }
    Ok(())
}

/// Whether `character` may not appear in a Windows file name.
fn is_forbidden_name_char(character: char) -> bool {
    character.is_control() || "\\/<>:\"|?*".contains(character)
}

/// Whether `name` is one of Windows' reserved device names (`CON`, `LPT1`, ...).
///
/// The check applies to the stem before the first dot, because `CON.txt` is
/// just as reserved as `CON`.
fn is_reserved_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    let numbered_device = stem.len() == 4
        && (stem.starts_with("COM") || stem.starts_with("LPT"))
        && matches!(stem.as_bytes()[3], b'1'..=b'9');
    numbered_device
}

// ---- XP path helpers (mirroring `dm.*`) --------------------------------------

/// Whether `path` starts with a drive designator (`C:` / `C:\`).
pub fn is_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic()
}

/// Collapses `.`/`..` and normalises separators, keeping a `C:` drive prefix.
///
/// A path without a drive designator is treated as relative to `C:\`, which is
/// how the original DiskManager behaved and what the Command Prompt assumes.
pub fn normalize_path(path: &str) -> String {
    let slashed = path.replace('\\', "/");
    let (drive, rest) = if is_absolute(&slashed) {
        (slashed[..2].to_uppercase(), slashed[2..].to_string())
    } else {
        ("C:".to_owned(), slashed)
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in rest.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            name => parts.push(name),
        }
    }
    format!("{drive}/{}", parts.join("/"))
}

/// Joins `base` and `rel` in XP path space.
///
/// An absolute `rel` replaces `base` entirely, as it does in Windows.
pub fn join(base: &str, rel: &str) -> String {
    if is_absolute(rel) {
        return normalize_path(rel);
    }
    normalize_path(&format!(
        "{}/{}",
        base.trim_end_matches('/'),
        rel.trim_start_matches('/')
    ))
}

/// The parent of an XP path (`C:/a/b` -> `C:/a`, `C:/a` -> `C:/`).
pub fn dirname(path: &str) -> String {
    let n = normalize_path(path);
    match n.rfind('/') {
        Some(2) => n[..3].to_owned(),
        Some(i) => n[..i].to_owned(),
        None => "C:/".to_owned(),
    }
}

/// The final component of an XP path.
pub fn basename(path: &str) -> String {
    let n = normalize_path(path);
    match n.rfind('/') {
        Some(i) if i < n.len() => n[i + 1..].to_owned(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod file_operation_tests {
    use super::*;

    /// Creates an isolated `C:\` for one test and returns its path.
    fn scratch_root(prefix: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("{prefix}-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        root
    }

    /// A `C:\` rooted at `root`, with no other drives.
    fn scratch_vfs(root: &Path) -> Vfs {
        let mut drives = std::collections::BTreeMap::new();
        drives.insert('C', root.to_path_buf());
        Vfs {
            root: root.to_path_buf(),
            drives,
        }
    }

    /// Exercises one pass of every file operation against a live scratch root.
    #[test]
    fn create_rename_copy_recycle_restore() {
        let root = scratch_root("winxp-vfs");
        let vfs = scratch_vfs(&root);
        vfs.create_folder("C:/", "Documents").unwrap();
        std::fs::write(vfs.resolve("C:/Documents/note.txt"), "hello").unwrap();
        vfs.rename("C:/Documents/note.txt", "renamed.txt").unwrap();
        vfs.create_folder("C:/", "Copies").unwrap();
        vfs.transfer("C:/Documents/renamed.txt", "C:/Copies", false)
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(vfs.resolve("C:/Copies/renamed.txt")).unwrap(),
            "hello"
        );
        assert!(vfs
            .transfer("C:/Documents/renamed.txt", "C:/Copies", false)
            .is_err());
        assert!(vfs.transfer("C:/Documents", "C:/Documents", false).is_err());
        vfs.recycle("C:/Documents/renamed.txt").unwrap();
        assert!(!vfs.exists("C:/Documents/renamed.txt"));
        let bin = vfs.list_trash().unwrap();
        assert_eq!(bin.len(), 1);
        // The bin shows the name the user recognises, not the storage id.
        assert_eq!(bin[0].name, "renamed.txt");
        assert_eq!(bin[0].original, "C:/Documents/renamed.txt");
        vfs.restore(&bin[0].id).unwrap();
        assert_eq!(
            std::fs::read_to_string(vfs.resolve("C:/Documents/renamed.txt")).unwrap(),
            "hello"
        );
        assert!(vfs.list_trash().unwrap().is_empty());
        assert!(vfs.create_folder("C:/", "../escape").is_err());
        assert!(vfs.create_folder("C:/", "CON.txt").is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Creates an isolated `C:\` for tests that only exercise the bin.
    fn scratch() -> Vfs {
        scratch_vfs(&scratch_root("winxp-trash"))
    }

    /// Recycled twice under one name, both items keep the name the user saw.
    #[test]
    fn recycling_the_same_name_twice_keeps_both_items() {
        let vfs = scratch();
        vfs.create_folder("C:/", "Documents").unwrap();
        std::fs::write(vfs.resolve("C:/Documents/note.txt"), "first").unwrap();
        vfs.recycle("C:/Documents/note.txt").unwrap();
        std::fs::write(vfs.resolve("C:/Documents/note.txt"), "second").unwrap();
        vfs.recycle("C:/Documents/note.txt").unwrap();

        let bin = vfs.list_trash().unwrap();
        assert_eq!(bin.len(), 2, "both copies must survive in the bin");
        assert!(bin.iter().all(|item| item.name == "note.txt"));
        assert_ne!(bin[0].id, bin[1].id);

        // Restoring one must not touch the other.
        vfs.restore(&bin[0].id).unwrap();
        assert_eq!(
            std::fs::read_to_string(vfs.resolve("C:/Documents/note.txt")).unwrap(),
            "second"
        );
        assert_eq!(vfs.list_trash().unwrap().len(), 1);
        std::fs::remove_dir_all(&vfs.root).unwrap();
    }

    /// Purge removes the item and its bookkeeping file; emptying clears the rest.
    #[test]
    fn deleting_inside_the_bin_is_permanent_and_emptying_clears_it() {
        let vfs = scratch();
        vfs.create_folder("C:/", "Documents").unwrap();
        std::fs::write(vfs.resolve("C:/Documents/a.txt"), "a").unwrap();
        std::fs::write(vfs.resolve("C:/Documents/b.txt"), "b").unwrap();
        vfs.recycle("C:/Documents/a.txt").unwrap();
        vfs.recycle("C:/Documents/b.txt").unwrap();

        let bin = vfs.list_trash().unwrap();
        assert_eq!(bin.len(), 2);
        let purged = &bin[0].id;
        let survivor = bin[1].id.clone();
        vfs.purge(purged).unwrap();
        assert_eq!(vfs.list_trash().unwrap().len(), 1);

        // A purged item leaves nothing behind, not even its bookkeeping file.
        let mut remaining: Vec<String> = std::fs::read_dir(vfs.root.join(TRASH_DIR))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        remaining.sort();
        let mut expected = vec![survivor.clone(), origin_file(&survivor)];
        expected.sort();
        assert_eq!(remaining, expected, "purge left {remaining:?}");

        assert_eq!(vfs.empty_trash().unwrap(), 1);
        assert!(vfs.list_trash().unwrap().is_empty());
        assert!(
            std::fs::read_dir(vfs.root.join(TRASH_DIR))
                .unwrap()
                .next()
                .is_none(),
            "emptying must leave the bin itself, and nothing in it"
        );
        std::fs::remove_dir_all(&vfs.root).unwrap();
    }

    /// A restore onto a path that was recreated afterwards is refused.
    #[test]
    fn restoring_never_overwrites_a_file_that_reappeared() {
        let vfs = scratch();
        vfs.create_folder("C:/", "Documents").unwrap();
        std::fs::write(vfs.resolve("C:/Documents/note.txt"), "old").unwrap();
        vfs.recycle("C:/Documents/note.txt").unwrap();
        std::fs::write(vfs.resolve("C:/Documents/note.txt"), "new").unwrap();

        let bin = vfs.list_trash().unwrap();
        assert!(
            vfs.restore(&bin[0].id).is_err(),
            "restore must refuse to clobber"
        );
        assert_eq!(
            std::fs::read_to_string(vfs.resolve("C:/Documents/note.txt")).unwrap(),
            "new"
        );
        assert_eq!(
            vfs.list_trash().unwrap().len(),
            1,
            "the item stays in the bin"
        );
        std::fs::remove_dir_all(&vfs.root).unwrap();
    }

    /// Neither the drive root nor the bin's own folder can be sent to the bin.
    #[test]
    fn the_bin_itself_can_never_be_recycled() {
        let vfs = scratch();
        assert!(vfs.recycle("C:/").is_err());
        assert!(vfs.recycle("C:/.winxp-trash").is_err());
        std::fs::remove_dir_all(&vfs.root).unwrap();
    }

    /// The sidecar origin files stay out of what the bin lists.
    #[test]
    fn trash_listing_never_exposes_bookkeeping_files() {
        let vfs = scratch();
        vfs.create_folder("C:/", "Documents").unwrap();
        std::fs::write(vfs.resolve("C:/Documents/note.txt"), "x").unwrap();
        vfs.recycle("C:/Documents/note.txt").unwrap();
        for item in vfs.list_trash().unwrap() {
            assert!(
                !is_origin_file(&item.id),
                "origin file leaked into the listing"
            );
        }
        std::fs::remove_dir_all(&vfs.root).unwrap();
    }

    /// A second drive resolves to its own host directory, and `..` cannot
    /// climb out of it.
    #[test]
    fn a_second_drive_resolves_independently() {
        let root = scratch_root("winxp-vfs-drives");
        let other = scratch_root("winxp-vfs-drive-d");
        let mut drives = std::collections::BTreeMap::new();
        drives.insert('C', root.clone());
        drives.insert('D', other.clone());
        let vfs = Vfs {
            root: root.clone(),
            drives,
        };

        assert_eq!(vfs.resolve("D:/games"), other.join("games"));
        assert_eq!(vfs.resolve("C:/games"), root.join("games"));

        // `..` stops at the drive root instead of escaping into the host.
        assert_eq!(vfs.resolve("D:/../.."), other);
        assert_eq!(vfs.resolve("C:/../.."), root);

        // A drive the prefix does not define falls back to `C:\`, never to
        // the host root.
        assert_eq!(vfs.resolve("X:/secret"), root.join("secret"));

        std::fs::remove_dir_all(root).unwrap();
        std::fs::remove_dir_all(other).unwrap();
    }

    /// `C:\Documents and Settings\…` resolves into `C:\users\…`, the mapping
    /// Wine itself installs in a prefix.
    #[test]
    fn documents_and_settings_maps_onto_users() {
        let root = scratch_root("winxp-vfs-dos");
        let vfs = scratch_vfs(&root);
        assert_eq!(
            vfs.resolve(r"C:\Documents and Settings\leo\Downloads"),
            root.join("users").join("leo").join("Downloads")
        );
        assert_eq!(
            vfs.resolve(r"C:\Documents and Settings\All Users\Start Menu"),
            root.join("users").join("Public").join("Start Menu")
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Items from another drive land in that drive's own bin, and the shell
    /// lists them together with the `C:` bin.
    #[test]
    fn the_bin_collects_items_from_every_drive() {
        let root = scratch_root("winxp-vfs-bin-c");
        let other = scratch_root("winxp-vfs-bin-d");
        let mut drives = std::collections::BTreeMap::new();
        drives.insert('C', root.clone());
        drives.insert('D', other.clone());
        let vfs = Vfs {
            root: root.clone(),
            drives,
        };

        vfs.create_folder("C:/", "Documents").unwrap();
        vfs.create_folder("D:/", "Documents").unwrap();
        std::fs::write(vfs.resolve("C:/Documents/c.txt"), "c").unwrap();
        std::fs::write(vfs.resolve("D:/Documents/d.txt"), "d").unwrap();
        vfs.recycle("C:/Documents/c.txt").unwrap();
        vfs.recycle("D:/Documents/d.txt").unwrap();

        let bin = vfs.list_trash().unwrap();
        assert_eq!(bin.len(), 2, "both drives' bins must be listed");
        assert!(bin.iter().any(|item| item.name == "c.txt"));
        assert!(bin.iter().any(|item| item.name == "d.txt"));

        // Each item goes back where it came from.
        for item in &bin {
            vfs.restore(&item.id).unwrap();
        }
        assert!(vfs.exists("C:/Documents/c.txt"));
        assert!(vfs.exists("D:/Documents/d.txt"));

        std::fs::remove_dir_all(root).unwrap();
        std::fs::remove_dir_all(other).unwrap();
    }
}
