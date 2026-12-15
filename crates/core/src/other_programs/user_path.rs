//! The `penssh` command on the user's PATH (docs/spec.md, Milestone 11, "Add to PATH", and
//! Milestone 17): the copy folder `%LOCALAPPDATA%\penssh\cli` is added to or taken out of the
//! `Path` value of `HKCU\Environment`, keeping the value's other entries, their order and the
//! value's registry type, and Windows is told with `WM_SETTINGCHANGE` "Environment".
//!
//! The edits are plain functions on the value's text, so tests check them on strings; the
//! registry sits behind [`UserEnvironment`], so tests never touch the real user PATH.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The registry key of the user's environment, under `HKEY_CURRENT_USER`.
pub const ENVIRONMENT_KEY: &str = "Environment";

/// The name of the PATH value.
const PATH_VALUE: &str = "Path";

/// The start of the error shown above the confirmation's buttons; the reason and a full stop
/// follow.
pub const CHANGE_FAILED_START: &str = "PATH could not be changed: ";

/// The user's `Path` value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathValue {
    /// The text: entries separated by `;`.
    pub text: String,
    /// True for `REG_EXPAND_SZ` (`%VAR%` in entries is expanded by Windows), false for `REG_SZ`.
    pub expand: bool,
}

/// Where the user's PATH lives: the registry, or memory in tests.
pub trait UserEnvironment: Send + Sync {
    /// Reads the `Path` value.
    ///
    /// @return the value, None when there is none, or the reason it cannot be read (also when
    ///   it is not text).
    fn read_path(&self) -> Result<Option<PathValue>, String>;

    /// Writes the `Path` value with its text and type.
    ///
    /// @param value the new value.
    /// @return the reason it could not be written.
    fn write_path(&self, value: &PathValue) -> Result<(), String>;

    /// Tells running programs that the environment changed (`WM_SETTINGCHANGE`).
    fn announce_change(&self);

    /// An environment variable of this process, for `%VAR%` in `REG_EXPAND_SZ` entries.
    ///
    /// @param name the variable's name.
    /// @return its value, or None.
    fn variable(&self, name: &str) -> Option<String>;
}

/// Splits a PATH text into its entries as Windows does: `;` separates them, except inside
/// double quotes. Empty entries are kept, so joining the parts with `;` gives the text back.
///
/// @param text the PATH text.
/// @return the entries as written, quotes included.
fn entries(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    for (at, letter) in text.char_indices() {
        if letter == '"' {
            quoted = !quoted;
        } else if letter == ';' && !quoted {
            found.push(text.get(start..at).unwrap_or(""));
            start = at + 1;
        }
    }
    found.push(text.get(start..).unwrap_or(""));
    found
}

/// Expands `%NAME%` in an entry; unknown names and a lone `%` stay as they are, as Windows does.
///
/// @param text the entry.
/// @param variable looks a variable up.
/// @return the expanded entry.
fn expand_variables(text: &str, variable: &dyn Fn(&str) -> Option<String>) -> String {
    let mut result = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('%') {
        result.push_str(rest.get(..open).unwrap_or(""));
        let after = rest.get(open + 1..).unwrap_or("");
        match after.find('%') {
            Some(close) => {
                let name = after.get(..close).unwrap_or("");
                match variable(name).filter(|_| !name.is_empty()) {
                    Some(value) => {
                        result.push_str(&value);
                        rest = after.get(close + 1..).unwrap_or("");
                    }
                    None => {
                        result.push('%');
                        rest = after;
                    }
                }
            }
            None => {
                result.push('%');
                rest = after;
            }
        }
    }
    result.push_str(rest);
    result
}

/// A folder in a form two spellings of it share: no quotes or spaces around it, `\` only, no
/// `\` at the end, lower case.
///
/// @param text the folder as written.
/// @return the text to compare.
fn comparable(text: &str) -> String {
    let text = text.trim();
    let text = text
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(text);
    text.replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

/// Tells whether a PATH entry names the folder.
///
/// @param entry the entry as written.
/// @param folder the folder.
/// @param expand true for a `REG_EXPAND_SZ` value.
/// @param variable looks a variable up.
/// @return true when it does.
fn names_folder(
    entry: &str,
    folder: &Path,
    expand: bool,
    variable: &dyn Fn(&str) -> Option<String>,
) -> bool {
    let wanted = comparable(&folder.display().to_string());
    if wanted.is_empty() {
        return false;
    }
    let entry = if expand {
        expand_variables(entry, variable)
    } else {
        entry.to_owned()
    };
    comparable(&entry) == wanted
}

/// Tells whether the PATH value has the folder.
///
/// @param value the value, or None when there is none.
/// @param folder the folder.
/// @param variable looks a variable up, for `REG_EXPAND_SZ` entries.
/// @return true when an entry names it (any case, with or without `\` at the end or quotes).
pub fn has_folder(
    value: Option<&PathValue>,
    folder: &Path,
    variable: &dyn Fn(&str) -> Option<String>,
) -> bool {
    value.is_some_and(|value| {
        entries(&value.text)
            .into_iter()
            .any(|entry| names_folder(entry, folder, value.expand, variable))
    })
}

/// The PATH value with the folder appended as `;<folder>`, keeping the text and its type
/// (`REG_EXPAND_SZ` when there is no value yet). A folder with a `;` is written in quotes.
///
/// @param value the value, or None.
/// @param folder the folder.
/// @param variable looks a variable up.
/// @return the new value, or None when the folder is there already.
pub fn with_folder(
    value: Option<&PathValue>,
    folder: &Path,
    variable: &dyn Fn(&str) -> Option<String>,
) -> Option<PathValue> {
    if has_folder(value, folder, variable) {
        return None;
    }
    let shown = folder.display().to_string();
    let entry = if shown.contains(';') {
        format!("\"{shown}\"")
    } else {
        shown
    };
    let (old, expand) = match value {
        Some(value) => (value.text.as_str(), value.expand),
        None => ("", true),
    };
    let text = if old.is_empty() {
        entry
    } else if old.ends_with(';') {
        format!("{old}{entry}")
    } else {
        format!("{old};{entry}")
    };
    Some(PathValue { text, expand })
}

/// The PATH value without the entries that name the folder; every other entry, its spelling and
/// the order stay, and so does the type.
///
/// @param value the value, or None.
/// @param folder the folder.
/// @param variable looks a variable up.
/// @return the new value, or None when no entry names the folder.
pub fn without_folder(
    value: Option<&PathValue>,
    folder: &Path,
    variable: &dyn Fn(&str) -> Option<String>,
) -> Option<PathValue> {
    let value = value?;
    let all = entries(&value.text);
    let kept: Vec<&str> = all
        .iter()
        .copied()
        .filter(|entry| !names_folder(entry, folder, value.expand, variable))
        .collect();
    if kept.len() == all.len() {
        return None;
    }
    Some(PathValue {
        text: kept.join(";"),
        expand: value.expand,
    })
}

/// Whether the folder is on the user's PATH now.
///
/// @param environment the user's environment.
/// @param folder the `cli` folder.
/// @return true or false (false also when the value cannot be read).
pub fn folder_on_path(environment: &dyn UserEnvironment, folder: &Path) -> bool {
    let variable = |name: &str| environment.variable(name);
    environment
        .read_path()
        .is_ok_and(|value| has_folder(value.as_ref(), folder, &variable))
}

/// Adds the folder to the user's PATH (Settings, "Add to PATH…") and tells Windows. Nothing is
/// written when it is there already.
///
/// @param environment the user's environment.
/// @param folder the `cli` folder.
/// @return the error text for the dialog: "PATH could not be changed: <reason>."
pub fn add_folder(environment: &dyn UserEnvironment, folder: &Path) -> Result<(), String> {
    let variable = |name: &str| environment.variable(name);
    change_path(environment, &|value| with_folder(value, folder, &variable))
}

/// The longest PATH Windows hands to programs, in UTF-16 units (the limit of an environment
/// variable).
pub const LONGEST_PATH: usize = 32_767;

/// How many times [`change_path`] reads the value again when another program changed it in
/// between.
const CHANGE_ATTEMPTS: u32 = 3;

/// Reads the `Path` value, makes the new one, reads the value once more just before writing and
/// starts again when another program changed it meanwhile; then writes and announces the change.
///
/// @param environment the user's environment.
/// @param change makes the new value, or None when nothing is to be written.
/// @return the error text: "PATH could not be changed: <reason>."
fn change_path(
    environment: &dyn UserEnvironment,
    change: &dyn Fn(Option<&PathValue>) -> Option<PathValue>,
) -> Result<(), String> {
    let mut attempt = 0;
    loop {
        attempt += 1;
        let value = environment.read_path().map_err(failed)?;
        let Some(new) = change(value.as_ref()) else {
            return Ok(());
        };
        if new.text.encode_utf16().count() > LONGEST_PATH {
            return Err(failed(format!(
                "it would be longer than {LONGEST_PATH} characters"
            )));
        }
        let now = environment.read_path().map_err(failed)?;
        if now != value && attempt < CHANGE_ATTEMPTS {
            continue;
        }
        if now != value {
            return Err(failed(
                "another program keeps changing it; try again in a moment".to_owned(),
            ));
        }
        environment.write_path(&new).map_err(failed)?;
        environment.announce_change();
        return Ok(());
    }
}

/// Takes the folder out of the user's PATH (Settings, "Remove from PATH") and tells Windows.
/// Nothing is written when it is not there.
///
/// @param environment the user's environment.
/// @param folder the `cli` folder.
/// @return the error text: "PATH could not be changed: <reason>."
pub fn remove_folder(environment: &dyn UserEnvironment, folder: &Path) -> Result<(), String> {
    let variable = |name: &str| environment.variable(name);
    change_path(environment, &|value| {
        without_folder(value, folder, &variable)
    })
}

/// Takes several folders out of the user's PATH in one write (Settings, the old folder of a
/// PenSSH that moved) and tells Windows. Nothing is written when none of them is there.
///
/// @param environment the user's environment.
/// @param folders the folders.
/// @return the error text: "PATH could not be changed: <reason>."
pub fn remove_folders(
    environment: &dyn UserEnvironment,
    folders: &[PathBuf],
) -> Result<(), String> {
    let variable = |name: &str| environment.variable(name);
    change_path(environment, &|value| {
        let mut current = value.cloned();
        let mut changed = false;
        for folder in folders {
            if let Some(new) = without_folder(current.as_ref(), folder, &variable) {
                current = Some(new);
                changed = true;
            }
        }
        if changed { current } else { None }
    })
}

/// Takes folders out of the user's PATH and appends another when it is not there, in one write
/// (the first start after PenSSH 0.1.0 swaps its old `cli` folder for the copy folder), and tells
/// Windows. Every other entry stays as written. Nothing is written when nothing changes.
///
/// @param environment the user's environment.
/// @param add the folder to append.
/// @param remove the folders to take out.
/// @return the error text: "PATH could not be changed: <reason>."
pub fn replace_folders(
    environment: &dyn UserEnvironment,
    add: &Path,
    remove: &[PathBuf],
) -> Result<(), String> {
    let variable = |name: &str| environment.variable(name);
    change_path(environment, &|value| {
        let mut current = value.cloned();
        let mut changed = false;
        for folder in remove {
            if let Some(new) = without_folder(current.as_ref(), folder, &variable) {
                current = Some(new);
                changed = true;
            }
        }
        if let Some(new) = with_folder(current.as_ref(), add, &variable) {
            current = Some(new);
            changed = true;
        }
        if changed { current } else { None }
    })
}

/// Tells whether two folders are the same as PATH entries: any case, `/` or `\`, with or
/// without a `\` at the end.
///
/// @param first a folder.
/// @param second another folder.
/// @return true when they are the same.
pub fn same_folder(first: &Path, second: &Path) -> bool {
    comparable(&first.display().to_string()) == comparable(&second.display().to_string())
}

/// The error text for a reason.
///
/// @param reason the reason.
/// @return "PATH could not be changed: <reason>."
fn failed(reason: String) -> String {
    format!("{CHANGE_FAILED_START}{reason}.")
}

/// The user's environment in the registry: `HKEY_CURRENT_USER\<key>`, value `Path`.
#[derive(Debug, Clone)]
pub struct RegistryEnvironment {
    /// The key under `HKEY_CURRENT_USER`: [`ENVIRONMENT_KEY`], or a test key.
    key: String,
    /// Whether a change is announced with `WM_SETTINGCHANGE` (not for a test key).
    announce: bool,
}

impl RegistryEnvironment {
    /// The real user environment, `HKCU\Environment`.
    ///
    /// @return the environment.
    pub fn user() -> RegistryEnvironment {
        RegistryEnvironment {
            key: ENVIRONMENT_KEY.to_owned(),
            announce: true,
        }
    }

    /// Another key under `HKEY_CURRENT_USER` (tests); changes are not announced.
    ///
    /// @param key the key's path.
    /// @return the environment.
    pub fn test_key(key: &str) -> RegistryEnvironment {
        RegistryEnvironment {
            key: key.to_owned(),
            announce: false,
        }
    }
}

/// A registry error as a reason.
///
/// @param status the Win32 status.
/// @return the reason.
fn registry_reason(status: u32) -> String {
    crate::errors::io_reason(&std::io::Error::from_raw_os_error(
        i32::try_from(status).unwrap_or(i32::MAX),
    ))
}

impl UserEnvironment for RegistryEnvironment {
    fn read_path(&self) -> Result<Option<PathValue>, String> {
        use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA};
        use windows_sys::Win32::System::Registry::{
            HKEY_CURRENT_USER, REG_EXPAND_SZ, REG_SZ, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ,
            RRF_RT_REG_SZ, RegGetValueW,
        };

        let key = crate::secrets::wide(&self.key);
        let name = crate::secrets::wide(PATH_VALUE);
        let mut buffer: Vec<u16> = vec![0; 2048];
        loop {
            let mut kind: u32 = 0;
            let mut size = u32::try_from(buffer.len() * 2).unwrap_or(u32::MAX);
            // SAFETY: the names are NUL-terminated; `buffer` holds `size` bytes.
            let status = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    key.as_ptr(),
                    name.as_ptr(),
                    RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND,
                    &raw mut kind,
                    buffer.as_mut_ptr().cast(),
                    &raw mut size,
                )
            };
            if status == ERROR_MORE_DATA {
                let wanted = usize::try_from(size).unwrap_or(usize::MAX) / 2 + 1;
                buffer.resize(wanted.max(buffer.len() * 2), 0);
                continue;
            }
            if status == ERROR_FILE_NOT_FOUND {
                return Ok(None);
            }
            // ERROR_UNSUPPORTED_TYPE
            if status == 1630 {
                return Err(format!("the Path value in HKCU\\{} is not text", self.key));
            }
            if status != 0 {
                return Err(registry_reason(status));
            }
            let units = usize::try_from(size).unwrap_or(0) / 2;
            let read = buffer.get(..units).unwrap_or(&[]);
            let end = read
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(read.len());
            let text = String::from_utf16(read.get(..end).unwrap_or(&[]))
                .map_err(|_| format!("the Path value in HKCU\\{} is not valid text", self.key))?;
            let expand = match kind {
                REG_EXPAND_SZ => true,
                REG_SZ => false,
                _ => {
                    return Err(format!("the Path value in HKCU\\{} is not text", self.key));
                }
            };
            return Ok(Some(PathValue { text, expand }));
        }
    }

    fn write_path(&self, value: &PathValue) -> Result<(), String> {
        use windows_sys::Win32::System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_EXPAND_SZ, REG_OPTION_NON_VOLATILE, REG_SZ,
            RegCloseKey, RegCreateKeyExW, RegSetValueExW,
        };

        let key = crate::secrets::wide(&self.key);
        let name = crate::secrets::wide(PATH_VALUE);
        let text = crate::secrets::wide(&value.text);
        let bytes = u32::try_from(text.len() * 2).map_err(|_| "the PATH is too long".to_owned())?;
        let mut opened: HKEY = std::ptr::null_mut();
        // SAFETY: the key name is NUL-terminated; `opened` receives a key closed below.
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                std::ptr::null(),
                &raw mut opened,
                std::ptr::null_mut(),
            )
        };
        if status != 0 {
            return Err(registry_reason(status));
        }
        let kind = if value.expand { REG_EXPAND_SZ } else { REG_SZ };
        // SAFETY: the key is open; the value is `bytes` bytes of UTF-16 with its NUL.
        let status =
            unsafe { RegSetValueExW(opened, name.as_ptr(), 0, kind, text.as_ptr().cast(), bytes) };
        // SAFETY: the key was opened above and is closed once.
        unsafe { RegCloseKey(opened) };
        if status != 0 {
            return Err(registry_reason(status));
        }
        Ok(())
    }

    fn announce_change(&self) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
        };

        if !self.announce {
            return;
        }
        // On a thread of its own: each slow window may take up to 5 s, and the row should not
        // wait for them.
        let announced = std::thread::Builder::new()
            .name("penssh-path-announce".to_owned())
            .spawn(|| {
                let area = crate::secrets::wide("Environment");
                let mut result: usize = 0;
                // SAFETY: `area` is NUL-terminated and lives for the call; a hung window is
                // skipped after 5 s.
                unsafe {
                    SendMessageTimeoutW(
                        HWND_BROADCAST,
                        WM_SETTINGCHANGE,
                        0,
                        area.as_ptr() as isize,
                        SMTO_ABORTIFHUNG,
                        5000,
                        &raw mut result,
                    );
                }
            });
        // Without a thread the PATH is still changed; programs started later see it anyway.
        drop(announced);
    }

    fn variable(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }
}

/// A user environment in memory (tests and the design preview).
#[derive(Debug, Default)]
pub struct MemoryEnvironment {
    /// The `Path` value.
    pub path: Mutex<Option<PathValue>>,
    /// The variables for `%VAR%`.
    pub variables: Vec<(String, String)>,
    /// A reason every write fails with, or None.
    pub write_error: Option<String>,
    /// How many changes were announced.
    pub announced: Mutex<u32>,
    /// Values another program writes, one right after each read (tests of a change meanwhile).
    pub writes_by_others: Mutex<Vec<PathValue>>,
}

impl MemoryEnvironment {
    /// An environment with a `Path` value.
    ///
    /// @param value the value, or None.
    /// @return the environment.
    pub fn with_path(value: Option<PathValue>) -> MemoryEnvironment {
        MemoryEnvironment {
            path: Mutex::new(value),
            ..MemoryEnvironment::default()
        }
    }

    /// The `Path` value now.
    ///
    /// @return the value.
    pub fn path_now(&self) -> Option<PathValue> {
        match self.path.lock() {
            Ok(path) => path.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// How many changes were announced.
    ///
    /// @return the count.
    pub fn announced_now(&self) -> u32 {
        match self.announced.lock() {
            Ok(count) => *count,
            Err(poisoned) => *poisoned.into_inner(),
        }
    }
}

impl UserEnvironment for MemoryEnvironment {
    fn read_path(&self) -> Result<Option<PathValue>, String> {
        let now = self.path_now();
        let other = match self.writes_by_others.lock() {
            Ok(mut writes) => (!writes.is_empty()).then(|| writes.remove(0)),
            Err(poisoned) => {
                let mut writes = poisoned.into_inner();
                (!writes.is_empty()).then(|| writes.remove(0))
            }
        };
        if let Some(other) = other {
            match self.path.lock() {
                Ok(mut path) => *path = Some(other),
                Err(poisoned) => *poisoned.into_inner() = Some(other),
            }
        }
        Ok(now)
    }

    fn write_path(&self, value: &PathValue) -> Result<(), String> {
        if let Some(reason) = &self.write_error {
            return Err(reason.clone());
        }
        match self.path.lock() {
            Ok(mut path) => *path = Some(value.clone()),
            Err(poisoned) => *poisoned.into_inner() = Some(value.clone()),
        }
        Ok(())
    }

    fn announce_change(&self) {
        match self.announced.lock() {
            Ok(mut count) => *count += 1,
            Err(poisoned) => *poisoned.into_inner() += 1,
        }
    }

    fn variable(&self, name: &str) -> Option<String> {
        self.variables
            .iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MemoryEnvironment, PathValue, RegistryEnvironment, UserEnvironment, add_folder,
        folder_on_path, has_folder, remove_folder, replace_folders, with_folder, without_folder,
    };
    use std::path::{Path, PathBuf};

    const FOLDER: &str = r"C:\Users\dev\Apps\PenSSH\cli";

    fn no_variables(_name: &str) -> Option<String> {
        None
    }

    fn user_profile(name: &str) -> Option<String> {
        name.eq_ignore_ascii_case("USERPROFILE")
            .then(|| r"C:\Users\dev".to_owned())
    }

    fn value(text: &str, expand: bool) -> PathValue {
        PathValue {
            text: text.to_owned(),
            expand,
        }
    }

    fn added(text: Option<&str>, expand: bool) -> Option<PathValue> {
        let old = text.map(|text| value(text, expand));
        with_folder(old.as_ref(), Path::new(FOLDER), &user_profile)
    }

    fn removed(text: &str, expand: bool) -> Option<PathValue> {
        without_folder(Some(&value(text, expand)), Path::new(FOLDER), &user_profile)
    }

    #[test]
    fn adding_appends_one_entry_and_keeps_the_type() {
        assert_eq!(
            added(Some(r"C:\Tools;%USERPROFILE%\bin"), true),
            Some(value(
                &format!(r"C:\Tools;%USERPROFILE%\bin;{FOLDER}"),
                true
            ))
        );
        assert_eq!(
            added(Some(r"C:\Tools"), false),
            Some(value(&format!(r"C:\Tools;{FOLDER}"), false))
        );
        // No doubled `;`, no leading `;`.
        assert_eq!(
            added(Some(r"C:\Tools;"), true),
            Some(value(&format!(r"C:\Tools;{FOLDER}"), true))
        );
        assert_eq!(added(Some(""), false), Some(value(FOLDER, false)));
        // No value yet: REG_EXPAND_SZ.
        assert_eq!(added(None, false), Some(value(FOLDER, true)));
        // A folder with `;` goes in quotes, and is then found.
        let odd = Path::new(r"C:\a;b\cli");
        let new = with_folder(Some(&value(r"C:\Tools", true)), odd, &no_variables).unwrap();
        assert_eq!(new.text, r#"C:\Tools;"C:\a;b\cli""#);
        assert!(has_folder(Some(&new), odd, &no_variables));
    }

    #[test]
    fn a_folder_on_path_in_any_spelling_is_not_added_again() {
        for text in [
            FOLDER,
            r"C:\Tools;c:\users\DEV\apps\penssh\CLI\",
            r#"C:\Tools;"C:\Users\dev\Apps\PenSSH\cli";D:\x"#,
            r"C:/Users/dev/Apps/PenSSH/cli",
            r"C:\Tools; C:\Users\dev\Apps\PenSSH\cli ",
        ] {
            assert_eq!(added(Some(text), false), None, "{text}");
        }
        // `%VAR%` counts only in a REG_EXPAND_SZ value.
        assert_eq!(added(Some(r"%USERPROFILE%\Apps\PenSSH\cli"), true), None);
        assert!(added(Some(r"%USERPROFILE%\Apps\PenSSH\cli"), false).is_some());
        // Another folder that starts the same is another folder.
        assert!(added(Some(r"C:\Users\dev\Apps\PenSSH\cli2"), false).is_some());
    }

    #[test]
    fn removing_takes_out_exactly_that_entry() {
        assert_eq!(
            removed(&format!(r"C:\Tools;{FOLDER};D:\x"), true),
            Some(value(r"C:\Tools;D:\x", true))
        );
        assert_eq!(
            removed(&format!(r"C:\Tools;;{FOLDER}\;D:\x;"), false),
            Some(value(r"C:\Tools;;D:\x;", false))
        );
        assert_eq!(removed(FOLDER, true), Some(value("", true)));
        assert_eq!(
            removed(r"%USERPROFILE%\Apps\PenSSH\cli;C:\Tools", true),
            Some(value(r"C:\Tools", true))
        );
        // Not there: nothing to write. Other PenSSH folders stay.
        assert_eq!(removed(r"C:\Tools;D:\Old\PenSSH\cli", true), None);
        assert_eq!(without_folder(None, Path::new(FOLDER), &no_variables), None);
    }

    #[test]
    fn add_and_remove_write_once_and_announce_each_change() {
        let environment = MemoryEnvironment::with_path(Some(value(r"C:\Tools", false)));
        let folder = Path::new(FOLDER);
        assert!(!folder_on_path(&environment, folder));
        add_folder(&environment, folder).unwrap();
        assert_eq!(
            environment.path_now(),
            Some(value(&format!(r"C:\Tools;{FOLDER}"), false))
        );
        assert!(folder_on_path(&environment, folder));
        assert_eq!(environment.announced_now(), 1);
        // A second Add writes and announces nothing.
        add_folder(&environment, folder).unwrap();
        assert_eq!(environment.announced_now(), 1);
        remove_folder(&environment, folder).unwrap();
        assert_eq!(environment.path_now(), Some(value(r"C:\Tools", false)));
        assert_eq!(environment.announced_now(), 2);
        remove_folder(&environment, folder).unwrap();
        assert_eq!(environment.announced_now(), 2);
    }

    #[test]
    fn replace_swaps_old_folders_for_the_new_one_in_one_write() {
        let old = PathBuf::from(r"D:\Old\PenSSH\cli");
        let environment = MemoryEnvironment::with_path(Some(value(
            r"C:\Tools;d:\old\penssh\CLI\;%USERPROFILE%\bin",
            true,
        )));
        replace_folders(&environment, Path::new(FOLDER), std::slice::from_ref(&old)).unwrap();
        assert_eq!(
            environment.path_now(),
            Some(value(
                &format!(r"C:\Tools;%USERPROFILE%\bin;{FOLDER}"),
                true
            ))
        );
        assert_eq!(environment.announced_now(), 1);

        // The new one is there already: only the old one goes.
        let environment = MemoryEnvironment::with_path(Some(value(
            &format!(r"{FOLDER};D:\Old\PenSSH\cli"),
            false,
        )));
        replace_folders(&environment, Path::new(FOLDER), std::slice::from_ref(&old)).unwrap();
        assert_eq!(environment.path_now(), Some(value(FOLDER, false)));
        assert_eq!(environment.announced_now(), 1);

        // Nothing to change: nothing written.
        replace_folders(&environment, Path::new(FOLDER), std::slice::from_ref(&old)).unwrap();
        assert_eq!(environment.announced_now(), 1);
    }

    #[test]
    fn a_failed_write_gives_the_dialog_text() {
        let environment = MemoryEnvironment {
            write_error: Some("access is denied".to_owned()),
            ..MemoryEnvironment::default()
        };
        assert_eq!(
            add_folder(&environment, Path::new(FOLDER)),
            Err("PATH could not be changed: access is denied.".to_owned())
        );
        assert_eq!(environment.announced_now(), 0);
    }

    #[test]
    fn a_path_too_long_for_windows_is_not_written() {
        let long = "C:\\x;".repeat(super::LONGEST_PATH / 5);
        let environment = MemoryEnvironment::with_path(Some(value(&long, true)));
        assert_eq!(
            add_folder(&environment, Path::new(FOLDER)),
            Err("PATH could not be changed: it would be longer than 32767 characters.".to_owned())
        );
        assert_eq!(environment.path_now(), Some(value(&long, true)));
        assert_eq!(environment.announced_now(), 0);
    }

    #[test]
    fn a_change_by_another_program_meanwhile_is_kept() {
        let environment = MemoryEnvironment::with_path(Some(value(r"C:\Tools", true)));
        // Another program adds D:\Other right after PenSSH's first read.
        environment
            .writes_by_others
            .lock()
            .unwrap()
            .push(value(r"C:\Tools;D:\Other", true));
        add_folder(&environment, Path::new(FOLDER)).unwrap();
        assert_eq!(
            environment.path_now(),
            Some(value(&format!(r"C:\Tools;D:\Other;{FOLDER}"), true))
        );
    }

    /// Deletes this test's own registry key, also when an assert fails.
    struct TestKey(String);

    impl Drop for TestKey {
        fn drop(&mut self) {
            use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteTreeW};

            let name = crate::secrets::wide(&self.0);
            // SAFETY: the name is NUL-terminated; the key is this test's own.
            unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, name.as_ptr()) };
        }
    }

    /// The only test that writes the registry: a key of its own under HKCU, deleted after.
    #[test]
    fn the_registry_keeps_the_text_and_type_in_a_test_key() {
        let parent = format!(r"Software\penssh-test-{}", crate::profiles::new_id(&[]));
        let _cleanup = TestKey(parent.clone());
        let key = format!(r"{parent}\Environment");
        let environment = RegistryEnvironment::test_key(&key);
        assert_eq!(environment.read_path(), Ok(None));
        let folder = Path::new(FOLDER);
        add_folder(&environment, folder).unwrap();
        assert_eq!(environment.read_path(), Ok(Some(value(FOLDER, true))));
        environment
            .write_path(&value(r"C:\Tools;%TEMP%", false))
            .unwrap();
        add_folder(&environment, folder).unwrap();
        assert_eq!(
            environment.read_path(),
            Ok(Some(value(&format!(r"C:\Tools;%TEMP%;{FOLDER}"), false)))
        );
        remove_folder(&environment, folder).unwrap();
        assert_eq!(
            environment.read_path(),
            Ok(Some(value(r"C:\Tools;%TEMP%", false)))
        );
        // A long value is read whole.
        let long = format!("{};{FOLDER}", "C:\\x".repeat(2000));
        environment.write_path(&value(&long, true)).unwrap();
        assert!(folder_on_path(&environment, folder));
    }
}
