//! penssh-core: everything that is not UI.
//!
//! This crate owns SSH, SFTP, the profile store, secrets, the built-in key agent, transfers and
//! starting terminals. The app crate only reads state from here and sends commands.
//! See `docs/brief.md` for the plan.

/// The app's name, used for window titles and per-user folders.
pub const APP_NAME: &str = "penssh";
