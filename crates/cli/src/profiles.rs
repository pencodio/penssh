//! Reading PenSSH's profiles for a command. `penssh` reads `profiles.toml` itself (PenSSH need
//! not run for `list`) and never writes it.

use std::path::PathBuf;

use penssh_core::profiles::Profile;
use penssh_core::profiles::store::{StoreError, read_profiles};

use crate::context::Context;
use crate::exit::{Exit, Failure};

/// Reads the profiles in their saved order.
///
/// @param context the command's context.
/// @return the profiles, or the exit 7 failure: "<path> could not be read: <reason>."
pub fn load(context: &Context) -> Result<Vec<Profile>, Failure> {
    let Some(path) = context.places.profiles_file.as_deref() else {
        return Err(Failure::new(
            Exit::ProfilesUnreadable,
            "profiles.toml could not be read: APPDATA is not set.",
        ));
    };
    read_profiles(path, &context.places.key_sources).map_err(|error| {
        let text = match &error {
            StoreError::Read { .. } => error.to_string(),
            other => format!("{} could not be read: {other}", path.display()),
        };
        Failure::new(Exit::ProfilesUnreadable, with_full_stop(&text))
    })
}

/// Ends a sentence with one full stop.
///
/// @param text the sentence, with or without its full stop.
/// @return the sentence ending in `.`.
pub fn with_full_stop(text: &str) -> String {
    format!("{}.", text.trim_end().trim_end_matches('.'))
}

/// A key profile's key file, with `~` expanded.
///
/// @param profile the profile.
/// @param context the command's context, for the user folder.
/// @return the file, or None for a password profile or a key profile without a key.
pub fn key_file(profile: &Profile, context: &Context) -> Option<PathBuf> {
    if profile.login != penssh_core::profiles::Login::Key || profile.key_file.trim().is_empty() {
        return None;
    }
    Some(penssh_core::paths::expand_tilde(
        &profile.key_file,
        context.places.home.as_deref(),
    ))
}

/// The name a key is shown by: its file's name, as PenSSH's status bar shows it.
///
/// @param file the key file.
/// @return the file name: `servers_ed25519`.
pub fn key_name(file: &std::path::Path) -> String {
    file.file_name().map_or_else(
        || file.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}
