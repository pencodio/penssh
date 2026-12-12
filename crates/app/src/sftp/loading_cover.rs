// Design screens: 2.1 (a pane's "Loading…" cover).
//! When a pane covers its rows with the spinner while a listing is on the way.

/// A listing that takes longer than this (seconds) gets the spinner cover.
pub(super) const COVER_AFTER: f64 = 0.2;

/// Whether a pane gets the spinner cover: its listing has been on the way for a while, or it
/// has never had one.
///
/// @param waiting when it started waiting, or None.
/// @param now the egui time.
/// @param loaded the pane has shown a listing.
/// @return the cover text, or None.
pub(super) fn cover(waiting: Option<f64>, now: f64, loaded: bool) -> Option<&'static str> {
    let since = waiting?;
    if !loaded || now - since > COVER_AFTER {
        Some("Loading…")
    } else {
        None
    }
}
