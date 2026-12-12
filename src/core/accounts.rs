//! User accounts and groups, persisted as JSON under the platform data
//! directory. Modelled on the ReactOS `usrmgr` control panel applet (the classic
//! Windows XP "User Accounts" manager — see `dll/cpl/usrmgr/lang/en-US.rc` for
//! the exact dialog text we mirror).
//!
//! Passwords are stored as FNV-1a hashes. That is deliberate: the shell only
//! needs to check a local password it can never recover, and WineXP is not a
//! security boundary for the host account it runs under.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// A single user account.
#[derive(Clone, Serialize, Deserialize)]
pub struct Account {
    /// Login name (the `Name` column).
    pub name: String,
    /// User picture asset key.
    pub avatar: String,
    /// FNV-1a hash of the password, hex encoded (empty = no password).
    pub password_hash: String,
    /// Member of the `Administrators` group (`Computer administrator`) rather
    /// than `Users` (`Limited`).
    pub admin: bool,
    /// Full display name from the account editor; may be empty.
    #[serde(default)]
    pub full_name: String,
    /// Free-text description shown by User Accounts.
    #[serde(default)]
    pub description: String,
    /// Disabled accounts appear on the welcome screen but cannot log on.
    #[serde(default)]
    pub disabled: bool,
}

impl Account {
    /// Creates an account with the default picture and no password.
    ///
    /// # Arguments
    ///
    /// * `name` - the login name, stored verbatim (case is preserved).
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            avatar: "users/chess.bmp".to_owned(),
            password_hash: String::new(),
            admin: false,
            full_name: String::new(),
            description: String::new(),
            disabled: false,
        }
    }

    /// True when the account requires a password on the welcome screen.
    pub fn has_password(&self) -> bool {
        !self.password_hash.is_empty()
    }

    /// Checks `password` against the stored hash.
    ///
    /// An account without a password accepts any input, which is how XP's
    /// welcome screen behaves when the account is unlocked.
    pub fn check(&self, password: &str) -> bool {
        self.password_hash.is_empty() || self.password_hash == hash(password)
    }

    /// Sets or clears the account password (empty string removes it).
    pub fn set_password(&mut self, password: &str) {
        self.password_hash = if password.is_empty() {
            String::new()
        } else {
            hash(password)
        };
    }
}

/// The account database, with the built-in groups.
#[derive(Clone, Serialize, Deserialize)]
pub struct Accounts {
    /// Every local account, in the order the welcome screen lists them.
    pub users: Vec<Account>,
}

impl Default for Accounts {
    /// A fresh installation's single administrator account, named `User`.
    fn default() -> Self {
        Self {
            users: vec![Account {
                name: "User".to_owned(),
                avatar: "users/chess.bmp".to_owned(),
                password_hash: String::new(),
                admin: true,
                full_name: String::new(),
                description: String::new(),
                disabled: false,
            }],
        }
    }
}

impl Accounts {
    /// Loads the account store, falling back to the single default account.
    ///
    /// A missing or unreadable file is not an error: a fresh installation has no
    /// store yet, and the welcome screen must still appear.
    pub fn load() -> Self {
        std::fs::read_to_string(path())
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Writes the account store, reporting a failure on stderr.
    ///
    /// # Side effects
    ///
    /// Creates the data directory and overwrites `accounts.json`. Callers cannot
    /// currently fail a UI action on a write error, so the message is the only
    /// signal; it is printed rather than discarded.
    pub fn save(&self) {
        let directory = crate::core::settings::data_dir();
        if let Err(error) = std::fs::create_dir_all(&directory) {
            eprintln!("WineXP: could not create the account directory: {error}");
            return;
        }
        let json = match serde_json::to_string_pretty(self) {
            Ok(json) => json,
            Err(error) => {
                eprintln!("WineXP: could not encode accounts: {error}");
                return;
            }
        };
        if let Err(error) = std::fs::write(path(), json) {
            eprintln!("WineXP: could not save accounts: {error}");
        }
    }
}

/// The 23 user pictures Reborn XP's OOBE picks from (`res/users/*.bmp`).
const PICTURES: &[&str] = &[
    "airplane.bmp",
    "astronaut.bmp",
    "ball.bmp",
    "beach.bmp",
    "butterfly.bmp",
    "car.bmp",
    "cat.bmp",
    "chess.bmp",
    "dirt_bike.bmp",
    "dog.bmp",
    "drip.bmp",
    "duck.bmp",
    "fish.bmp",
    "frog.bmp",
    "guitar.bmp",
    "horses.bmp",
    "kick.bmp",
    "lift-off.bmp",
    "palm_tree.bmp",
    "pink_flower.bmp",
    "red_flower.bmp",
    "skater.bmp",
    "snowflake.bmp",
];

/// The OOBE's picture assignment, transcribed from `js/apps/msoobe.js`: the
/// names `administrator` and `guest` are special-cased, everyone else gets a
/// picture that has not been handed out yet this setup.
///
/// # Arguments
///
/// * `name` - the account being created.
/// * `taken` - asset keys already assigned this session; the chosen picture is
///   appended to it.
///
/// # Returns
///
/// An asset key such as `users/fish.bmp`, always a picture that exists.
pub fn oobe_picture(name: &str, taken: &mut Vec<String>) -> String {
    let lower = name.to_lowercase();
    if lower == "administrator" {
        return "users/chess.bmp".to_owned();
    }
    if lower == "guest" {
        return "users/guest.bmp".to_owned();
    }

    for attempt in 0..PICTURES.len() {
        let candidate = picture_for(name, attempt);
        if !taken.contains(&candidate) {
            taken.push(candidate.clone());
            return candidate;
        }
    }
    "users/chess.bmp".to_owned()
}

/// The picture a given name maps to on a given collision-avoidance attempt.
///
/// The hash keeps the choice stable across sessions for the same name, so an
/// account looks the same after a relaunch.
fn picture_for(name: &str, attempt: usize) -> String {
    let digest = hash(&format!("{name}:{attempt}"));
    let slot = u8::from_str_radix(&digest[14..16], 16).unwrap_or(0) as usize % PICTURES.len();
    format!("users/{}", PICTURES[slot])
}

/// FNV-1a hash of a password, hex encoded.
///
/// # Arguments
///
/// * `password` - any UTF-8 text; an empty string hashes to a non-empty digest,
///   so callers must use [`Account::set_password`] to clear a password.
pub fn hash(password: &str) -> String {
    let mut accumulator: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in password.bytes() {
        accumulator ^= byte as u64;
        accumulator = accumulator.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{accumulator:016x}")
}

/// The account store file, beside `settings.json`.
fn path() -> PathBuf {
    crate::core::settings::data_dir().join("accounts.json")
}
