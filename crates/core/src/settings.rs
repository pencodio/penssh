//! `%APPDATA%\penssh\settings.toml`: the app settings that have no Settings page yet
//! (docs/spec.md, Milestone 7, "Parallel transfers"). Only `[transfers] parallel` for now.
//!
//! ```toml
//! [transfers]
//! parallel = 4      # 1 to 8
//! ```
//!
//! PenSSH only reads this file. A missing file or key, or a value outside 1 to 8, means 4; a
//! wrong value gives a warning for the window's Log.

use std::path::Path;

/// The number of parallel transfers when the file says nothing usable.
pub const DEFAULT_PARALLEL: usize = 4;
/// The lowest number of parallel transfers.
pub const MIN_PARALLEL: usize = 1;
/// The highest number of parallel transfers.
pub const MAX_PARALLEL: usize = 8;

/// The transfer settings a window uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransferSettings {
    /// At most this many files or tar streams run at once in a window.
    pub parallel: usize,
}

impl Default for TransferSettings {
    fn default() -> Self {
        TransferSettings {
            parallel: DEFAULT_PARALLEL,
        }
    }
}

/// The settings read from the file and what was wrong with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadSettings {
    pub transfers: TransferSettings,
    /// A warning for the Log, or None when the file was fine or missing.
    pub warning: Option<String>,
}

/// Reads `settings.toml`. A missing file is not an error.
///
/// @param path the file, or None when `APPDATA` is not set.
/// @return the settings and a warning when the file or a value was wrong.
pub fn read(path: Option<&Path>) -> ReadSettings {
    let Some(path) = path else {
        return ReadSettings {
            transfers: TransferSettings::default(),
            warning: None,
        };
    };
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text, &path.display().to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => ReadSettings {
            transfers: TransferSettings::default(),
            warning: None,
        },
        Err(error) => ReadSettings {
            transfers: TransferSettings::default(),
            warning: Some(format!(
                "{} could not be read: {} Using {DEFAULT_PARALLEL} parallel transfers.",
                path.display(),
                crate::errors::io_text(&error)
            )),
        },
    }
}

/// Reads the text of `settings.toml`.
///
/// @param text the file's text.
/// @param name the file name for the warning.
/// @return the settings and a warning when a value was wrong.
pub fn parse(text: &str, name: &str) -> ReadSettings {
    let mut result = ReadSettings {
        transfers: TransferSettings::default(),
        warning: None,
    };
    let table: toml::Table = match text.parse() {
        Ok(table) => table,
        Err(error) => {
            result.warning = Some(format!(
                "{name} could not be read: {} Using {DEFAULT_PARALLEL} parallel transfers.",
                crate::errors::sentence(error.message())
            ));
            return result;
        }
    };
    let Some(value) = table
        .get("transfers")
        .and_then(toml::Value::as_table)
        .and_then(|transfers| transfers.get("parallel"))
    else {
        return result;
    };
    let parallel = value
        .as_integer()
        .and_then(|number| usize::try_from(number).ok())
        .filter(|number| (MIN_PARALLEL..=MAX_PARALLEL).contains(number));
    match parallel {
        Some(parallel) => result.transfers.parallel = parallel,
        None => {
            result.warning = Some(format!(
                "{name}: parallel = {value} is not a number from {MIN_PARALLEL} to {MAX_PARALLEL}. \
                 Using {DEFAULT_PARALLEL} parallel transfers."
            ));
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_PARALLEL, parse, read};

    #[test]
    fn a_missing_file_or_key_means_four() {
        let folder = std::env::temp_dir().join(format!(
            "penssh-settings-test-{}",
            crate::profiles::new_id(&[])
        ));
        let missing = read(Some(&folder.join("settings.toml")));
        assert_eq!(missing.transfers.parallel, DEFAULT_PARALLEL);
        assert_eq!(missing.warning, None);
        assert_eq!(read(None).transfers.parallel, DEFAULT_PARALLEL);

        let empty = parse("", "settings.toml");
        assert_eq!(empty.transfers.parallel, DEFAULT_PARALLEL);
        assert_eq!(empty.warning, None);
        let other = parse("[transfers]\nother = 1\n", "settings.toml");
        assert_eq!(other.transfers.parallel, DEFAULT_PARALLEL);
        assert_eq!(other.warning, None);
    }

    #[test]
    fn a_value_from_one_to_eight_is_used() {
        for parallel in 1..=8 {
            let read = parse(
                &format!("[transfers]\nparallel = {parallel}  # 1 to 8\n"),
                "settings.toml",
            );
            assert_eq!(read.transfers.parallel, parallel);
            assert_eq!(read.warning, None);
        }
    }

    #[test]
    fn a_value_out_of_range_means_four_with_a_warning() {
        for text in [
            "[transfers]\nparallel = 0\n",
            "[transfers]\nparallel = 9\n",
            "[transfers]\nparallel = -2\n",
            "[transfers]\nparallel = \"six\"\n",
        ] {
            let read = parse(text, "settings.toml");
            assert_eq!(read.transfers.parallel, DEFAULT_PARALLEL, "{text}");
            let warning = read.warning.unwrap_or_default();
            assert!(warning.contains("from 1 to 8"), "{warning}");
        }
        let broken = parse("[transfers\nparallel = 2\n", "settings.toml");
        assert_eq!(broken.transfers.parallel, DEFAULT_PARALLEL);
        assert!(broken.warning.is_some());
    }

    #[test]
    fn a_file_on_disk_is_read() {
        let folder = std::env::temp_dir().join(format!(
            "penssh-settings-test-{}",
            crate::profiles::new_id(&[])
        ));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("settings.toml");
        std::fs::write(&path, "[transfers]\nparallel = 2\n").unwrap();
        let read = read(Some(&path));
        let _ = std::fs::remove_dir_all(&folder);
        assert_eq!(read.transfers.parallel, 2);
    }
}
