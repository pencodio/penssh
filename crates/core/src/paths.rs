//! Where PenSSH finds the user's folders: the Windows user folder (`~`), `~/.ssh` and
//! `%APPDATA%\penssh`.

use std::path::{Path, PathBuf};

/// The Windows user folder (`%USERPROFILE%`), which `~` stands for.
///
/// @return the folder, or None when `USERPROFILE` is not set.
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// The folder of the ssh files: `~/.ssh`.
///
/// @return the folder, or None when the user folder is unknown.
pub fn ssh_dir() -> Option<PathBuf> {
    home_dir().map(|home| home.join(".ssh"))
}

/// The ssh client config: `~/.ssh/config`.
///
/// @return the file path, or None when the user folder is unknown.
pub fn ssh_config_file() -> Option<PathBuf> {
    ssh_dir().map(|dir| dir.join("config"))
}

/// PenSSH's own settings folder: `%APPDATA%\penssh`.
///
/// @return the folder, or None when `APPDATA` is not set.
pub fn app_data_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .filter(|value| !value.is_empty())
        .map(|value| PathBuf::from(value).join(crate::APP_NAME))
}

/// PenSSH's per-PC folder: `%LOCALAPPDATA%\penssh`.
///
/// @return the folder, or None when `LOCALAPPDATA` is not set.
pub fn local_data_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .map(|value| PathBuf::from(value).join(crate::APP_NAME))
}

/// The window positions: `%LOCALAPPDATA%\penssh\windows.toml`.
///
/// @return the file path, or None when `LOCALAPPDATA` is not set.
pub fn window_layout_file() -> Option<PathBuf> {
    local_data_dir().map(|dir| dir.join("windows.toml"))
}

/// The root of opened remote files' copies: `%LOCALAPPDATA%\penssh\temp`. Each running PenSSH
/// has its own folder in it; the folders of PenSSH processes that no longer run go at start.
///
/// @return the folder, or None when `LOCALAPPDATA` is not set.
pub fn edit_temp_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .map(|value| PathBuf::from(value).join(crate::APP_NAME).join("temp"))
}

/// The public key files for `ssh.exe`: `%LOCALAPPDATA%\penssh\public`.
///
/// @return the folder, or None when `LOCALAPPDATA` is not set.
pub fn public_keys_dir() -> Option<PathBuf> {
    local_data_dir().map(|dir| dir.join("public"))
}

/// The queue journals of unfinished transfers: `%LOCALAPPDATA%\penssh\queue`.
///
/// @return the folder, or None when `LOCALAPPDATA` is not set.
pub fn queue_dir() -> Option<PathBuf> {
    local_data_dir().map(|dir| dir.join("queue"))
}

/// When PenSSH last looked for an update: `%LOCALAPPDATA%\penssh\update\check.json`.
///
/// @return the file path, or None when `LOCALAPPDATA` is not set.
pub fn update_check_file() -> Option<PathBuf> {
    local_data_dir().map(|dir| dir.join("update").join("check.json"))
}

/// The note about an update that is being installed:
/// `%LOCALAPPDATA%\penssh\update\pending.json`.
///
/// @return the file path, or None when `LOCALAPPDATA` is not set.
pub fn update_pending_file() -> Option<PathBuf> {
    local_data_dir().map(|dir| dir.join("update").join("pending.json"))
}

/// The profile store: `%APPDATA%\penssh\profiles.toml`.
///
/// @return the file path, or None when `APPDATA` is not set.
pub fn profiles_file() -> Option<PathBuf> {
    app_data_dir().map(|dir| dir.join("profiles.toml"))
}

/// The last folders and bookmarks: `%APPDATA%\penssh\places.toml`.
///
/// @return the file path, or None when `APPDATA` is not set.
pub fn places_file() -> Option<PathBuf> {
    app_data_dir().map(|dir| dir.join("places.toml"))
}

/// The app settings: `%APPDATA%\penssh\settings.toml`.
///
/// @return the file path, or None when `APPDATA` is not set.
pub fn settings_file() -> Option<PathBuf> {
    app_data_dir().map(|dir| dir.join("settings.toml"))
}

/// The old key list of the former Keys page, only read now: `%APPDATA%\penssh\keys.toml`.
///
/// @return the file path, or None when `APPDATA` is not set.
pub fn keys_file() -> Option<PathBuf> {
    app_data_dir().map(|dir| dir.join("keys.toml"))
}

/// Writes a path under the user folder with `~`, the way the key box and `keys.toml` show it.
///
/// @param path a full path: `C:\Users\dev\.ssh\id_ed25519`.
/// @param home the user folder, or None when it is unknown.
/// @return `~/.ssh/id_ed25519` for a path under the user folder, else the path as it is.
pub fn contract_tilde(path: &Path, home: Option<&Path>) -> String {
    if let Some(home) = home
        && let Ok(rest) = path.strip_prefix(home)
    {
        let parts: Vec<String> = rest
            .components()
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .collect();
        if parts.is_empty() {
            return "~".to_owned();
        }
        return format!("~/{}", parts.join("/"));
    }
    path.display().to_string()
}

/// Turns a path that starts with `~` into one under the user folder.
///
/// @param path a path as the user typed it: `~/.ssh/id_ed25519`, `D:\keys\a.ppk`.
/// @param home the user folder, or None when it is unknown.
/// @return the full path; paths without `~`, and all paths when `home` is None, come back as they
///   are.
pub fn expand_tilde(path: &str, home: Option<&Path>) -> PathBuf {
    let Some(home) = home else {
        return PathBuf::from(path);
    };
    if path == "~" {
        return home.to_path_buf();
    }
    match path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        Some(rest) => home.join(rest.replace('/', "\\")),
        None => PathBuf::from(path),
    }
}

#[cfg(test)]
mod tests {
    use super::{contract_tilde, expand_tilde};
    use std::path::{Path, PathBuf};

    #[test]
    fn tilde_is_the_user_folder() {
        let home = Path::new(r"C:\Users\dev");
        assert_eq!(
            expand_tilde("~/.ssh/id_ed25519", Some(home)),
            PathBuf::from(r"C:\Users\dev\.ssh\id_ed25519")
        );
        assert_eq!(
            expand_tilde(r"~\keys\a.ppk", Some(home)),
            home.join(r"keys\a.ppk")
        );
        assert_eq!(expand_tilde("~", Some(home)), home.to_path_buf());
        assert_eq!(
            expand_tilde(r"D:\keys\a.ppk", Some(home)),
            PathBuf::from(r"D:\keys\a.ppk")
        );
        assert_eq!(expand_tilde("~/x", None), PathBuf::from("~/x"));
    }

    #[test]
    fn paths_under_the_user_folder_get_a_tilde() {
        let home = Path::new(r"C:\Users\dev");
        assert_eq!(
            contract_tilde(Path::new(r"C:\Users\dev\.ssh\id_ed25519"), Some(home)),
            "~/.ssh/id_ed25519"
        );
        assert_eq!(
            contract_tilde(Path::new(r"D:\keys\a.ppk"), Some(home)),
            r"D:\keys\a.ppk"
        );
        assert_eq!(
            contract_tilde(Path::new(r"C:\Users\dev\a"), None),
            r"C:\Users\dev\a"
        );
    }
}
