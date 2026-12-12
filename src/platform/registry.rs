//! Reading Wine's registry hives.
//!
//! Wine stores each hive as a plain-text file in the prefix (`system.reg` for
//! `HKEY_LOCAL_MACHINE`, `user.reg` for `HKEY_CURRENT_USER`). The format is
//! the same one `wine reg export` writes, and it is *text*, not binary — which
//! matters here: reading a hive directly takes microseconds, while asking
//! `reg.exe` for the same information costs a Wine process start (seconds) and
//! a wineserver round trip. Add or Remove Programs has to answer "what is
//! installed?" every time the user opens it, so it reads the hives.
//!
//! The format is line oriented:
//!
//! ```text
//! [Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{GUID}] 1779908346
//! #time=1dcee0ae44143a6
//! "DisplayName"="Contoso Widgets"
//! "DisplayVersion"="1.00.0000"
//! "NoRemove"=dword:00000001
//! ```
//!
//! * A key header is `[path] timestamp`, where the path escapes every
//!   backslash as `\\`.
//! * A value is `"name"=...`; the default value is written as `@=...`.
//! * Value payloads are `"text"`, `str(2):"text"` (a multi-string),
//!   `dword:00000001` or `hex:00,ff`.
//!
//! Registry paths are case-insensitive, exactly as they are in Windows, so
//! every lookup here compares case-insensitively.

use std::path::Path;

/// One value in a registry key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegValue {
    /// A plain string (`REG_SZ`).
    Text(String),
    /// A string with environment references (`REG_EXPAND_SZ`).
    Expandable(String),
    /// A 32-bit number (`REG_DWORD`).
    Dword(u32),
    /// Raw bytes (`REG_BINARY`).
    Binary(Vec<u8>),
    /// A list of strings (`REG_MULTI_SZ`).
    MultiString(Vec<String>),
    /// A payload this parser does not model, kept verbatim.
    Other(String),
}

impl RegValue {
    /// The value as text, when it is a string of some kind.
    ///
    /// Numbers are rendered the way Wine's own tools print them, so a
    /// `DisplayVersion` of `"1.0"` and a `NoRemove` of `1` can both be read
    /// through the same call.
    pub fn as_text(&self) -> Option<String> {
        match self {
            RegValue::Text(text) | RegValue::Expandable(text) => Some(text.clone()),
            RegValue::Dword(value) => Some(value.to_string()),
            _ => None,
        }
    }

    /// The value as a number, when it is one.
    pub fn as_dword(&self) -> Option<u32> {
        match self {
            RegValue::Dword(value) => Some(*value),
            RegValue::Text(text) => text.trim().parse().ok(),
            _ => None,
        }
    }

    /// Whether the value is a non-zero `DWORD`.
    ///
    /// Windows installers use this spelling for their boolean flags, and the
    /// flags matter: `SystemComponent` and `NoRemove` both hide a program
    /// from Add or Remove Programs.
    pub fn is_set(&self) -> bool {
        self.as_dword().is_some_and(|value| value != 0)
    }
}

/// One registry key and the values it holds.
#[derive(Clone, Debug)]
pub struct RegKey {
    /// The key path, relative to the hive root, with single backslashes.
    pub path: String,
    /// The key's values, in file order. The default value has an empty name.
    pub values: Vec<(String, RegValue)>,
}

impl RegKey {
    /// One value by name, matched case-insensitively.
    ///
    /// The empty name is the key's default value.
    pub fn value(&self, name: &str) -> Option<&RegValue> {
        self.values
            .iter()
            .find(|(value_name, _)| value_name.eq_ignore_ascii_case(name))
            .map(|(_, value)| value)
    }

    /// One value as text.
    pub fn text(&self, name: &str) -> Option<String> {
        self.value(name).and_then(RegValue::as_text)
    }

    /// One value as a number.
    pub fn dword(&self, name: &str) -> Option<u32> {
        self.value(name).and_then(RegValue::as_dword)
    }
}

/// A parsed registry hive.
#[derive(Clone, Debug)]
pub struct Hive {
    /// The hive's root, as Wine names it (`REGISTRY\Machine`, `REGISTRY\User\…`).
    pub root: String,
    /// Every key in the hive, in file order.
    pub keys: Vec<RegKey>,
}

impl Hive {
    /// Parses a hive from its text form.
    ///
    /// Unparsable lines are skipped rather than failing the whole hive: a
    /// single odd value must not hide every installed program.
    pub fn parse(text: &str) -> Self {
        let mut root = String::new();
        let mut keys: Vec<RegKey> = Vec::new();
        let mut current: Option<RegKey> = None;

        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
                continue;
            }
            if let Some(path) = key_header(line) {
                if let Some(key) = current.take() {
                    keys.push(key);
                }
                current = Some(RegKey {
                    path,
                    values: Vec::new(),
                });
                continue;
            }
            if line.starts_with("WINE REGISTRY") {
                root = hive_root(text);
                continue;
            }
            let Some(key) = current.as_mut() else {
                continue;
            };
            if let Some((name, value)) = parse_value(line) {
                key.values.push((name, value));
            }
        }
        if let Some(key) = current.take() {
            keys.push(key);
        }
        Hive { root, keys }
    }

    /// Reads and parses a hive file.
    ///
    /// Returns `None` when the file is missing or unreadable, which is the
    /// normal state for a prefix that has never been initialised.
    pub fn load(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        Some(Self::parse(&text))
    }

    /// One key by its full path, matched case-insensitively.
    pub fn key(&self, path: &str) -> Option<&RegKey> {
        self.keys
            .iter()
            .find(|key| key.path.eq_ignore_ascii_case(path))
    }

    /// The direct children of `path`.
    ///
    /// A child is a key whose parent is `path`; the comparison ignores case
    /// and tolerates a trailing separator on either side.
    pub fn subkeys(&self, path: &str) -> Vec<&RegKey> {
        let parent = path.trim_end_matches('\\');
        self.keys
            .iter()
            .filter(|key| parent_of(&key.path).eq_ignore_ascii_case(parent))
            .collect()
    }
}

/// The parent of a key path, or the empty string for a top-level key.
fn parent_of(path: &str) -> &str {
    match path.rfind('\\') {
        Some(index) => &path[..index],
        None => "",
    }
}

/// The hive's root name, taken from the file's header comment.
fn hive_root(text: &str) -> String {
    let Some(line) = text
        .lines()
        .find(|line| line.starts_with(";; All keys relative to"))
    else {
        return String::new();
    };
    match line.find("REGISTRY") {
        Some(start) => unescape(line[start..].trim()),
        None => String::new(),
    }
}

/// Parses a key header line, returning the unescaped path.
///
/// A header is `[path] timestamp`; the timestamp and any `#arch=` suffix are
/// not part of the path.
fn key_header(line: &str) -> Option<String> {
    let rest = line.strip_prefix('[')?;
    let end = rest.find(']')?;
    Some(unescape(&rest[..end]))
}

/// Undoes the `\\` escaping Wine applies to registry paths and strings.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            out.push(character);
            continue;
        }
        match characters.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            Some('"') => out.push('"'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Parses one value line into a name and a value.
///
/// The name is the empty string for the key's default value.
fn parse_value(line: &str) -> Option<(String, RegValue)> {
    let (name, payload) = if let Some(rest) = line.strip_prefix('@') {
        (String::new(), rest)
    } else {
        let rest = line.strip_prefix('"')?;
        let end = rest.find('"')?;
        (rest[..end].to_owned(), &rest[end + 1..])
    };
    let payload = payload.strip_prefix('=')?;
    Some((name, parse_payload(payload)))
}

/// Parses a value payload, which follows the `=` sign.
fn parse_payload(payload: &str) -> RegValue {
    let payload = payload.trim();
    if let Some(text) = payload.strip_prefix("str(2):") {
        return RegValue::MultiString(parse_multi_string(text));
    }
    if let Some(text) = payload.strip_prefix("str:") {
        return RegValue::Text(unescape(text));
    }
    if let Some(text) = payload.strip_prefix("expand:") {
        return RegValue::Expandable(unescape(text));
    }
    if let Some(text) = payload.strip_prefix("dword:") {
        return match u32::from_str_radix(text.trim(), 16) {
            Ok(value) => RegValue::Dword(value),
            Err(_) => RegValue::Other(payload.to_owned()),
        };
    }
    if let Some(text) = payload.strip_prefix("hex") {
        return match parse_hex(text) {
            Some(bytes) => RegValue::Binary(bytes),
            None => RegValue::Other(payload.to_owned()),
        };
    }
    if let Some(text) = payload.strip_prefix('"') {
        let text = text.strip_suffix('"').unwrap_or(text);
        return RegValue::Text(unescape(text));
    }
    RegValue::Other(payload.to_owned())
}

/// Splits a multi-string payload into its parts.
///
/// Multi-strings are written as `"a"`, `"b"`, … and may be empty.
fn parse_multi_string(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut rest = text.trim();
    while let Some(stripped) = rest.strip_prefix('"') {
        let Some(end) = find_string_end(stripped) else {
            break;
        };
        parts.push(unescape(&stripped[..end]));
        rest = stripped[end + 1..].trim_start();
        rest = rest.strip_prefix(',').unwrap_or(rest).trim_start();
    }
    parts
}

/// Finds the closing quote of a string, skipping escaped quotes.
fn find_string_end(text: &str) -> Option<usize> {
    let mut characters = text.char_indices();
    while let Some((index, character)) = characters.next() {
        match character {
            '\\' => {
                characters.next();
            }
            '"' => return Some(index),
            _ => {}
        }
    }
    None
}

/// Parses a `hex:` payload into bytes.
///
/// The payload is a comma-separated list of byte values, optionally with a
/// length in parentheses for the unprintable form `hex(2):00,01`.
fn parse_hex(text: &str) -> Option<Vec<u8>> {
    let body = text.trim();
    // Wine writes the unprintable form as `hex(2):00,01`, where the number in
    // parentheses is the byte count rather than part of the payload.
    let body = match body.strip_prefix('(') {
        Some(rest) => rest.split_once(')')?.1,
        None => body,
    };
    let body = body.strip_prefix(':').unwrap_or(body);
    let mut bytes = Vec::new();
    for part in body.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        bytes.push(u8::from_str_radix(part, 16).ok()?);
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A short hive exercising every payload type Wine writes.
    const SAMPLE: &str = r##"
WINE REGISTRY Version 2
;; All keys relative to REGISTRY\\Machine

#arch=win64

[Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{GUID}] 1779908346
#time=1dcee0ae44143a6
"DisplayName"="Contoso Widgets"
"DisplayVersion"="1.00.0000"
"Publisher"="Contoso"
"NoRemove"=dword:00000001
"InstallLocation"="C:\\Program Files\\Contoso"
"DisplayIcon"="C:\\Program Files\\Contoso\\contoso.exe,0"
"SystemComponent"=dword:00000000

[Software\\Classes\\.txt] 1779908346
@="txtfile"
"Type"="reg:txtfile"
"##;

    /// The parser reads keys, their values and the hive root.
    #[test]
    fn parses_keys_and_values() {
        let hive = Hive::parse(SAMPLE);
        assert_eq!(hive.root, r"REGISTRY\Machine");

        let key = hive
            .key(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{GUID}")
            .expect("the uninstall key must be found");
        assert_eq!(key.text("DisplayName").as_deref(), Some("Contoso Widgets"));
        assert_eq!(key.text("DisplayVersion").as_deref(), Some("1.00.0000"));
        assert_eq!(key.text("Publisher").as_deref(), Some("Contoso"));
        assert_eq!(key.dword("NoRemove"), Some(1));
        assert_eq!(key.dword("SystemComponent"), Some(0));
        assert_eq!(
            key.text("InstallLocation").as_deref(),
            Some(r"C:\Program Files\Contoso")
        );
        assert_eq!(
            key.text("DisplayIcon").as_deref(),
            Some(r"C:\Program Files\Contoso\contoso.exe,0")
        );
    }

    /// Lookup is case-insensitive, as registry paths are in Windows.
    #[test]
    fn lookup_ignores_case() {
        let hive = Hive::parse(SAMPLE);
        assert!(hive
            .key(r"software\microsoft\windows\currentversion\uninstall\{guid}")
            .is_some());
    }

    /// Sub-keys are found by their parent path.
    #[test]
    fn finds_sub_keys() {
        let hive = Hive::parse(SAMPLE);
        let children = hive.subkeys(r"Software\Microsoft\Windows\CurrentVersion\Uninstall");
        assert_eq!(children.len(), 1);
        assert!(children[0].path.ends_with("{GUID}"));
        assert!(hive.subkeys("Software\\Nothing").is_empty());
    }

    /// The default value is readable under the empty name.
    #[test]
    fn reads_the_default_value() {
        let hive = Hive::parse(SAMPLE);
        let key = hive.key(r"Software\Classes\.txt").expect("the class key");
        assert_eq!(key.text("").as_deref(), Some("txtfile"));
    }

    /// Binary payloads decode to bytes.
    #[test]
    fn decodes_binary_values() {
        let hive = Hive::parse(
            "[Software\\Test]\n\"Blob\"=hex:1f,00,ff\n\"Sized\"=hex(2):00,01\n",
        );
        let key = hive.key(r"Software\Test").expect("the test key");
        assert_eq!(
            key.value("Blob"),
            Some(&RegValue::Binary(vec![0x1f, 0x00, 0xff]))
        );
        assert_eq!(
            key.value("Sized"),
            Some(&RegValue::Binary(vec![0x00, 0x01]))
        );
    }

    /// Multi-string payloads split into their parts.
    #[test]
    fn decodes_multi_strings() {
        let hive = Hive::parse("[Software\\Test]\n\"List\"=str(2):\"a\",\"b\"\n");
        let key = hive.key(r"Software\Test").expect("the test key");
        assert_eq!(
            key.value("List"),
            Some(&RegValue::MultiString(vec!["a".to_owned(), "b".to_owned()]))
        );
    }

    /// A line Wine writes that this parser does not model is skipped, and the
    /// rest of the hive still loads.
    #[test]
    fn unknown_payloads_do_not_break_the_hive() {
        let hive = Hive::parse("[Software\\Test]\n\"Odd\"=weird:1234\n\"Good\"=\"yes\"\n");
        let key = hive.key(r"Software\Test").expect("the test key");
        assert_eq!(key.text("Good").as_deref(), Some("yes"));
        assert_eq!(key.value("Odd"), Some(&RegValue::Other("weird:1234".to_owned())));
    }
}
