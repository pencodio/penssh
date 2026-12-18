// Design screens: 2.1b (the Follow button of the Queue tab, shown while the list is not following).

//! Auto-follow of the Queue tab: which row the list scrolls to, and when the user's own
//! scrolling stops the following. Plain functions over the rows, so they are tested without a
//! window.

use penssh_core::transfer::queue::{QueueRow, RowState};

/// How far, in points, the list may be from the followed row and still count as following.
const FOLLOW_TOLERANCE: f32 = 1.0;

/// Finds the row the list follows: the first row that waits for the user's answer, else the
/// first row that has work left. Opened files (Editing) never finish, so they are not work.
///
/// @param rows the transfers in their order.
/// @return the row's index, or None when every row is finished.
pub fn follow_target(rows: &[QueueRow]) -> Option<usize> {
    if let Some(index) = rows.iter().position(|row| row.state == RowState::Asking) {
        return Some(index);
    }
    rows.iter().position(|row| {
        !matches!(
            row.state,
            RowState::Done | RowState::Failed | RowState::Cancelled | RowState::Editing
        )
    })
}

/// The scroll offset that puts a row at the top of the list.
///
/// @param index the row's index.
/// @param row_height the height of one row with its line.
/// @param rows how many rows there are.
/// @param viewport the height of the list's view.
/// @return the offset, held at the end of the list when the row is too near it.
pub fn offset_of(index: usize, row_height: f32, rows: usize, viewport: f32) -> f32 {
    let last = (rows as f32 * row_height - viewport).max(0.0);
    (index as f32 * row_height).min(last)
}

/// Whether the Queue tab of one SFTP window follows the work.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QueueFollow {
    following: bool,
    /// The list's offset in the last frame, to tell the user's scroll from a target that moved.
    last_offset: f32,
}

impl Default for QueueFollow {
    fn default() -> QueueFollow {
        QueueFollow {
            following: true,
            last_offset: 0.0,
        }
    }
}

impl QueueFollow {
    /// Whether the list is following now.
    ///
    /// @return true while the list is moved to the followed row.
    pub fn following(self) -> bool {
        self.following
    }

    /// Starts following again (the Follow button).
    pub fn resume(&mut self) {
        self.following = true;
    }

    /// Stops following (design preview and tests).
    #[cfg(any(test, feature = "design-preview"))]
    pub fn stop(&mut self) {
        self.following = false;
    }

    /// Updates the state after the list was drawn: a list that is not at the followed row
    /// stops following (the user scrolled). One that is back at it follows again only when
    /// the list itself moved this frame (the user scrolled onto the target), so a target that
    /// moves onto the user's offset does not resume following by itself.
    ///
    /// @param target the offset of the followed row, or None when no row is followed.
    /// @param offset the offset the list has now.
    pub fn after_frame(&mut self, target: Option<f32>, offset: f32) {
        if let Some(target) = target {
            let at_target = (offset - target).abs() <= FOLLOW_TOLERANCE;
            let list_moved = (offset - self.last_offset).abs() > FOLLOW_TOLERANCE;
            if self.following {
                self.following = at_target;
            } else if at_target && list_moved {
                self.following = true;
            }
        }
        self.last_offset = offset;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use penssh_core::fixtures;

    /// Rows in the given states, in order.
    fn rows_in(states: &[RowState]) -> Vec<QueueRow> {
        let (template, _) = fixtures::queue_2_1b(false);
        let base = template.first().cloned().expect("the fixture has rows");
        states
            .iter()
            .map(|state| QueueRow {
                state: *state,
                ..base.clone()
            })
            .collect()
    }

    #[test]
    fn the_first_row_with_work_left_is_followed_not_the_first_row() {
        let rows = rows_in(&[
            RowState::Done,
            RowState::Failed,
            RowState::Running,
            RowState::Waiting,
        ]);
        assert_eq!(follow_target(&rows), Some(2));
    }

    #[test]
    fn a_row_that_asks_is_followed_before_earlier_running_rows() {
        let rows = rows_in(&[RowState::Running, RowState::Waiting, RowState::Asking]);
        assert_eq!(follow_target(&rows), Some(2));
    }

    #[test]
    fn nothing_is_followed_when_every_row_is_finished() {
        let rows = rows_in(&[RowState::Done, RowState::Cancelled, RowState::Failed]);
        assert_eq!(follow_target(&rows), None);
        assert_eq!(follow_target(&[]), None);
    }

    #[test]
    fn an_opened_file_does_not_hold_the_view_above_real_work() {
        let rows = rows_in(&[RowState::Editing, RowState::Done, RowState::Running]);
        assert_eq!(follow_target(&rows), Some(2));
    }

    #[test]
    fn the_offset_stops_at_the_end_of_the_list() {
        assert_eq!(offset_of(2, 31.0, 40, 120.0), 62.0);
        assert_eq!(offset_of(39, 31.0, 40, 120.0), 40.0 * 31.0 - 120.0);
        assert_eq!(offset_of(1, 31.0, 3, 120.0), 0.0);
    }

    #[test]
    fn scrolling_away_stops_following_and_scrolling_back_resumes_it() {
        let mut follow = QueueFollow::default();
        assert!(follow.following());
        follow.after_frame(Some(62.0), 62.0);
        assert!(follow.following());
        follow.after_frame(Some(62.0), 20.0);
        assert!(!follow.following());
        follow.after_frame(Some(62.0), 62.5);
        assert!(follow.following());
    }

    #[test]
    fn a_target_that_moves_onto_the_users_offset_does_not_resume_following() {
        let mut follow = QueueFollow::default();
        follow.after_frame(Some(62.0), 62.0);
        follow.after_frame(Some(62.0), 155.0);
        assert!(!follow.following());
        follow.after_frame(Some(93.0), 155.0);
        follow.after_frame(Some(155.0), 155.0);
        follow.after_frame(Some(155.0), 155.0);
        assert!(!follow.following());
        follow.after_frame(Some(155.0), 100.0);
        follow.after_frame(Some(155.0), 155.0);
        assert!(
            follow.following(),
            "the user's own scroll onto the target resumes"
        );
    }

    #[test]
    fn a_finished_queue_keeps_the_state_as_it_is() {
        let mut follow = QueueFollow::default();
        follow.stop();
        follow.after_frame(None, 0.0);
        assert!(!follow.following());
        follow.resume();
        follow.after_frame(None, 0.0);
        assert!(follow.following());
    }
}
