//! Tools for the development of PenSSH, never part of a release build.
//!
//! `--features design-preview`: `--preview <screen> --screenshot <file.png>` opens one design
//! screen with the fixtures and saves a screenshot. `--features update-test`: PenSSH updates
//! itself from a server on this PC (scripts/test-update.ps1).

#[cfg(feature = "design-preview")]
pub mod png;
#[cfg(feature = "design-preview")]
pub mod preview;
#[cfg(feature = "update-test")]
pub mod update_test;
