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

/// How long until a waiting pane's cover appears, so the window repaints once then instead of
/// every frame. A cover that shows already repaints by its own spinner.
///
/// @param waiting when the pane started waiting, or None.
/// @param now the egui time.
/// @param loaded the pane has shown a listing.
/// @return the seconds left, or None when no cover is coming.
pub(super) fn cover_due_in(waiting: Option<f64>, now: f64, loaded: bool) -> Option<f64> {
    let since = waiting?;
    if cover(waiting, now, loaded).is_some() {
        return None;
    }
    Some((COVER_AFTER - (now - since)).max(0.0))
}

#[cfg(test)]
mod tests {
    use super::{COVER_AFTER, cover, cover_due_in};

    #[test]
    fn the_cover_comes_after_a_while_and_the_repaint_is_due_then() {
        // Not waiting: no cover, nothing due.
        assert_eq!(cover(None, 5.0, true), None);
        assert_eq!(cover_due_in(None, 5.0, true), None);
        // Waiting a short while: no cover yet, a repaint when it is due.
        assert_eq!(cover(Some(5.0), 5.05, true), None);
        let due = cover_due_in(Some(5.0), 5.05, true).unwrap();
        assert!((due - (COVER_AFTER - 0.05)).abs() < 1e-9);
        // Past the wait: the cover shows and its spinner repaints, so nothing is due.
        assert_eq!(
            cover(Some(5.0), 5.0 + COVER_AFTER + 0.01, true),
            Some("Loading…")
        );
        assert_eq!(
            cover_due_in(Some(5.0), 5.0 + COVER_AFTER + 0.01, true),
            None
        );
        // A pane that never had a listing is covered at once.
        assert_eq!(cover_due_in(Some(5.0), 5.0, false), None);
    }
}
