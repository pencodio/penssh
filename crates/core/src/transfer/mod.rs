//! Transfers of an SFTP window (docs/spec.md, Milestone 7): the queue and its rows
//! (`queue.rs`), one file up or down with pipelined SFTP requests (`pipelined.rs`), clashes and
//! the file-exists question (`conflict.rs`), walking the source trees (`walk.rs`) and many small
//! files in tar batches (`tar_stream.rs`), remote files opened for editing (`edit.rs`), and
//! going on from the part file a stopped file left (`resume.rs`) and the queue journal kept
//! across a restart (`journal.rs`, both Milestone 9).
//!
//! The queue is plain state without I/O: the window's task (`sftp/transfers.rs`) asks it what to
//! start, runs that on the engine thread, and tells it what finished. So the rules (parallel
//! limit, pause and resume, retries, the dialog's answers) are tested without a server.

pub mod conflict;
pub mod edit;
pub mod journal;
pub mod pipelined;
pub mod queue;
pub mod resume;
pub mod tar_stream;
pub mod walk;

/// Which way a transfer goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    /// From this PC to the server.
    Upload,
    /// From the server to this PC.
    Download,
}

impl Direction {
    /// The word the Log uses.
    ///
    /// @return "Upload" or "Download".
    pub fn verb(self) -> &'static str {
        match self {
            Direction::Upload => "Upload",
            Direction::Download => "Download",
        }
    }

    /// Where the destination copy lives, for the "not newer" Log line.
    ///
    /// @return "on the server" or "on this PC".
    pub fn destination_place(self) -> &'static str {
        match self {
            Direction::Upload => "on the server",
            Direction::Download => "on this PC",
        }
    }
}
