//! Running a command on the server for a job (M12's command shape, also used by a paste on the
//! server, Milestone 13): an exec channel with its standard input, its output read as it
//! comes, and `kill -TERM <pid>` when the job is told to stop.

use russh::client::{Handle, Msg};
use russh::{ChannelMsg, ChannelReadHalf, ChannelWriteHalf};
use tokio::time::Instant;

use super::{Ended, KILL_WAIT, Line, Output, STOP_CHECK, command_stopped};
use crate::archive::JobProgress;
use crate::errors;
use crate::ssh::connect::Client;
use crate::transfer::tar_stream::CLOSE_WAIT;

/// What a command prints, read as it comes: the archive tools' [`Output`], or the script of a
/// paste on the server (`paste::remote`).
pub(crate) trait CommandOutput {
    /// What one whole line of standard output says.
    type Line;

    /// Takes a piece of standard output.
    ///
    /// @param data the piece.
    /// @return the whole lines it finished, read.
    fn take_output(&mut self, data: &[u8]) -> Vec<Self::Line>;

    /// Takes a piece of error output.
    ///
    /// @param data the piece.
    fn take_errors(&mut self, data: &[u8]);

    /// The process id the command printed first (`penssh-pid $$`).
    ///
    /// @return the id, or None before the line came.
    fn process_id(&self) -> Option<u32>;

    /// Standard input to send now, after the output heard so far (a paste on the server hands
    /// over its next item once the last one ended).
    ///
    /// @return the bytes; empty when there is nothing new.
    fn take_input(&mut self) -> Vec<u8> {
        Vec::new()
    }

    /// Tells whether all the standard input was handed over, so the end of input can be sent.
    ///
    /// @return true once nothing more will come.
    fn input_complete(&self) -> bool {
        true
    }
}

impl CommandOutput for Output {
    type Line = Line;

    fn take_output(&mut self, data: &[u8]) -> Vec<Line> {
        self.hear_output(data)
    }

    fn take_errors(&mut self, data: &[u8]) {
        self.hear_errors(data);
    }

    fn process_id(&self) -> Option<u32> {
        self.pid()
    }
}

/// How a command run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ran {
    /// The channel ended by itself.
    Ended(Ended),
    /// The job was told to stop: the tool was killed (or had already ended).
    Stopped,
}

/// Runs a command on a new exec channel: sends its standard input, reads its output as it
/// comes, and stops it when the job's stop flag is set (`kill -TERM` on another channel, then
/// at most [`KILL_WAIT`] for it to end).
///
/// @param handle the SSH session.
/// @param command the command line.
/// @param input the first standard input; then what [`CommandOutput::take_input`] gives, and
///   the end of input once [`CommandOutput::input_complete`] says so.
/// @param output what the tool printed so far.
/// @param progress the try's stop flag.
/// @param heard called after each piece of output with the lines it finished.
/// @return how it ended, or "The command stopped: <reason>" when it could not run.
pub(crate) async fn run<O: CommandOutput>(
    handle: &Handle<Client>,
    command: &str,
    input: &[u8],
    output: &mut O,
    progress: &JobProgress,
    mut heard: impl FnMut(&O, &[O::Line]),
) -> Result<Ran, String> {
    let (mut reading, writing) = open_exec(handle, command).await?;
    let sending = async {
        if !input.is_empty() {
            writing.data(input).await?;
        }
        Ok::<(), russh::Error>(())
    };
    tokio::pin!(sending);
    let mut sent = false;
    let mut input_closed = false;
    let mut ticks = tokio::time::interval(STOP_CHECK);
    let mut status: Option<u32> = None;
    // Once stopping: the time to give up waiting (for the pid line, then for the end).
    let mut give_up: Option<Instant> = None;
    let mut killed = false;
    let ended = loop {
        tokio::select! {
            result = &mut sending, if !sent => {
                sent = true;
                // A tool that stopped reading its input ends with its own status.
                let _ = result;
            }
            message = reading.wait() => match message {
                None | Some(ChannelMsg::Close) => break status.map_or(Ended::Closed, Ended::Exited),
                Some(ChannelMsg::Data { data }) => {
                    let lines = output.take_output(&data);
                    heard(output, &lines);
                }
                Some(ChannelMsg::ExtendedData { data, ext: 1 }) => {
                    output.take_errors(&data);
                    heard(output, &[]);
                }
                Some(ChannelMsg::ExitStatus { exit_status }) => status = Some(exit_status),
                Some(ChannelMsg::Failure) => break Ended::Refused,
                Some(_) => {}
            },
            _ = ticks.tick() => {
                if !progress.stopped() {
                    continue;
                }
                if give_up.is_some_and(|limit| Instant::now() >= limit) {
                    break status.map_or(Ended::Closed, Ended::Exited);
                }
                if give_up.is_none() {
                    give_up = Some(Instant::now() + KILL_WAIT);
                }
                // Only while the command has not sent its exit status.
                if !killed
                    && status.is_none()
                    && let Some(pid) = output.process_id()
                {
                    killed = true;
                    kill(handle, pid).await;
                    give_up = Some(Instant::now() + KILL_WAIT);
                }
            }
        }
        // More input goes only after the first input went, in order.
        if sent && !input_closed {
            input_closed = send_more(&writing, output).await;
        }
    };
    let _ = tokio::time::timeout(CLOSE_WAIT, writing.close()).await;
    // A tool that sent its exit status before it was killed ended by itself: what it wrote is
    // whole (a compress still drops its archive after a Cancel).
    if progress.stopped() && (killed || status.is_none()) {
        return Ok(Ran::Stopped);
    }
    Ok(Ran::Ended(ended))
}

/// Opens an exec channel and starts a command on it.
///
/// @param handle the SSH session.
/// @param command the command line.
/// @return the channel's halves, or "The command stopped: <reason>".
async fn open_exec(
    handle: &Handle<Client>,
    command: &str,
) -> Result<(ChannelReadHalf, ChannelWriteHalf<Msg>), String> {
    let channel = handle
        .channel_open_session()
        .await
        .map_err(|error| command_stopped(&errors::ssh_text(&error)))?;
    let (reading, writing) = channel.split();
    writing
        .exec(true, command)
        .await
        .map_err(|error| command_stopped(&errors::ssh_text(&error)))?;
    Ok((reading, writing))
}

/// Sends the standard input a command's output asks for now, and the end of input once all of
/// it went.
///
/// @param writing the channel's writing half.
/// @param output what the command printed so far.
/// @return true once the end of input was sent.
async fn send_more<O: CommandOutput>(writing: &ChannelWriteHalf<Msg>, output: &mut O) -> bool {
    let more = output.take_input();
    if !more.is_empty() {
        // A command that stopped reading ends with its own status.
        let _ = writing.data(more.as_slice()).await;
    }
    if !output.input_complete() {
        return false;
    }
    let _ = writing.eof().await;
    true
}

/// Stops a tool: `kill -TERM <pid>` on another exec channel.
///
/// @param handle the SSH session.
/// @param pid the tool's process id.
async fn kill(handle: &Handle<Client>, pid: u32) {
    let killing = async {
        let channel = handle.channel_open_session().await.ok()?;
        let (mut reading, writing) = channel.split();
        writing.exec(true, format!("kill -TERM {pid}")).await.ok()?;
        while let Some(message) = reading.wait().await {
            if matches!(message, ChannelMsg::Close) {
                break;
            }
        }
        let _ = writing.close().await;
        Some(())
    };
    let _ = tokio::time::timeout(KILL_WAIT, killing).await;
}
