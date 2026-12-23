//! penssh-core: everything that is not UI.
//!
//! This crate owns SSH, SFTP, the profile store, secrets, the built-in key agent, transfers and
//! starting terminals. The app crate only reads state from here and sends commands.
//! See `docs/brief.md` for the plan.

pub mod agent;
pub mod archive;
pub mod delete;
pub mod drag_out;
pub mod engine;
pub mod entry;
pub mod errors;
pub mod file_write;
pub mod fixtures;
pub mod folder_watch;
pub mod jobs;
pub mod launch;
pub mod local;
mod named_lock;
pub mod openssh;
pub mod other_programs;
pub mod paste;
pub mod paths;
pub mod pipe_names;
pub mod places;
pub mod profiles;
pub mod secrets;
pub mod settings;
pub mod sftp;
pub mod ssh;
pub mod terminal;
pub mod time;
pub mod transfer;
pub mod update;
pub mod window_layout;

/// The app's name for per-user folders, pipes and the exe (`%APPDATA%\penssh`).
pub const APP_NAME: &str = "penssh";

/// The app's name as people see it, in window titles and dialogs.
pub const DISPLAY_NAME: &str = "PenSSH";

/// The version of this build, the same for the app, the command and the control pipe: "0.6.1".
#[cfg(not(feature = "update-test"))]
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
#[cfg(feature = "update-test")]
pub const VERSION: &str = match option_env!("PENSSH_TEST_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

#[cfg(all(feature = "update-test", not(debug_assertions)))]
compile_error!("the feature update-test is only for debug builds");
