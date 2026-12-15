//! The delete engine on the server (docs/spec.md, Milestone 16): every delete of server files
//! goes through [`delete`], after the safety rules (`check_targets`, `check_real_paths`). A
//! server that runs commands and has `rm` deletes with the rm script on an exec channel of the
//! window's connection (`script.rs`, run like M13's paste with `archive::remote::run`); any
//! other server, and any item whose path has a line break, deletes over SFTP (`sftp.rs`).

use super::script::{self, CountOutput, ItemOutcome, ScriptLine, ScriptOutput};
use super::{DeleteDone, check_paths, check_real_paths, connection_lost, not_a_name};
use crate::archive::remote::{CommandOutput, Ended, Ran, Server, run};
use crate::archive::{ArchiveTools, ToolSet};
use crate::jobs::progress::{DeleteWay, JobError, JobProgress};
use crate::sftp::Folder;
use crate::sftp::remote::RemoteFs;

/// Deletes checked items on the server: with `rm` when the probe found it, else over SFTP; an
/// item whose path has a line break always over SFTP (no script ever sees it). Each deleted
/// entry counts in the progress's files done (when counted), the total (when `find` counted it)
/// in its files total, each item that ended in its items done; its delete way says how it
/// deletes now.
///
/// @param server the window's connection.
/// @param paths the full paths, checked by the safety rules.
/// @param tools what the probe found.
/// @param progress the job's counters and stop flag.
/// @return what was deleted and each item that failed or was refused; `Stopped` after Cancel;
///   `Failed` when the delete could not go on (the connection broke, the server did not run the
///   script).
pub async fn delete(
    server: &Server,
    paths: &[String],
    tools: ArchiveTools,
    progress: &JobProgress,
) -> Result<DeleteDone, JobError> {
    let (by_sftp, by_script): (Vec<String>, Vec<String>) = paths
        .iter()
        .cloned()
        .partition(|path| path.contains(['\n', '\r']));
    let rm = match tools {
        ArchiveTools::Found(set) if set.rm && !by_script.is_empty() => Some(set),
        _ => None,
    };
    let Some(set) = rm else {
        progress.set_delete_way(DeleteWay::Sftp);
        return super::sftp::delete(server.sftp.as_ref(), paths, progress).await;
    };
    let mut done = with_rm(server, &by_script, set, progress).await?;
    if !by_sftp.is_empty() {
        progress.set_delete_way(DeleteWay::Sftp);
        let more = super::sftp::delete(server.sftp.as_ref(), &by_sftp, progress).await?;
        done.deleted = done
            .deleted
            .zip(more.deleted)
            .map(|(first, second)| first + second);
        done.failures.extend(more.failures);
    }
    Ok(done)
}

/// Deletes server paths without a row (the sources of a pasted cut, the half copies a paste
/// clears): the safety rules for each path (`check_paths`, `check_real_paths`), then
/// [`delete`] with the tools the connection's probe found. Nothing is deleted when a path is
/// refused.
///
/// @param server the window's connection, with its home folder and tools.
/// @param paths the full paths.
/// @param progress the stop flag (the counts are not used).
/// @return the first refusal's or failure's sentence.
pub async fn delete_paths(
    server: &Server,
    paths: &[String],
    progress: &JobProgress,
) -> Result<(), String> {
    let home = server.home.as_ref();
    checked_delete(server.sftp.as_ref(), paths, home, |checked| async move {
        delete(server, &checked, server.tools, progress).await
    })
    .await
}

/// The safety rules and the result of [`delete_paths`], with the delete itself given, so the
/// rules can be tested on a tree in memory.
///
/// @param sftp the window's first session.
/// @param paths the full paths.
/// @param home the login folder, or None when it is not known (every path is refused).
/// @param run deletes the checked paths; it is not called when a path is refused.
/// @return the first refusal's or failure's sentence.
pub(crate) async fn checked_delete<S, R, F>(
    sftp: &S,
    paths: &[String],
    home: Option<&Folder>,
    run: R,
) -> Result<(), String>
where
    S: RemoteFs,
    R: FnOnce(Vec<String>) -> F,
    F: Future<Output = Result<DeleteDone, JobError>>,
{
    let first = |refused: Vec<(String, String)>| refused.into_iter().next().map(|(_, why)| why);
    let checked = check_paths(paths, home).map_err(|refused| first(refused).unwrap_or_default())?;
    if let Some(reason) = first(check_real_paths(sftp, &checked, home).await) {
        return Err(reason);
    }
    match run(checked).await {
        Ok(done) => first(done.failures).map_or(Ok(()), Err),
        Err(JobError::Stopped) => Err("The delete was stopped.".to_owned()),
        Err(JobError::Failed(reason)) => Err(reason),
    }
}

/// Deletes paths with the rm script; with `find`, counts the total first.
///
/// @param server the connection.
/// @param paths the paths, without line breaks.
/// @param set the tools the probe found (with `rm`).
/// @param progress the job's counters and stop flag.
/// @return what was deleted and each path that failed or was refused.
async fn with_rm(
    server: &Server,
    paths: &[String],
    set: ToolSet,
    progress: &JobProgress,
) -> Result<DeleteDone, JobError> {
    if set.find
        && let Some(total) = count(server, paths, set, progress).await?
    {
        progress.set_files_total(total);
    }
    progress.set_delete_way(DeleteWay::Rm {
        counted: set.rm_verbose,
    });
    let token = crate::profiles::new_id(&[]);
    let mut output = ScriptOutput::new(&token, paths.to_vec());
    let first = output.take_input();
    let mut deleted: u64 = 0;
    let ran = run(
        &server.handle,
        &script::command(&token, set),
        &first,
        &mut output,
        progress,
        |_, lines| {
            for line in lines {
                match line {
                    ScriptLine::Removed => {
                        deleted += 1;
                        progress.add_file();
                    }
                    ScriptLine::Ended(_) | ScriptLine::Refused => progress.add_item(),
                    ScriptLine::Pid(_) | ScriptLine::Started | ScriptLine::Other => {}
                }
            }
        },
    )
    .await;
    let counted = set.rm_verbose.then_some(deleted);
    let outcomes = match ran {
        Ok(Ran::Stopped) => return Err(JobError::Stopped),
        Ok(Ran::Ended(_)) if progress.stopped() => return Err(JobError::Stopped),
        Ok(Ran::Ended(Ended::Closed)) => {
            return Err(JobError::Failed(connection_lost(counted, true)));
        }
        Ok(Ran::Ended(ended)) => output.end(ended).map_err(JobError::Failed)?,
        Err(reason) => return Err(JobError::Failed(reason)),
    };
    let failures = paths
        .iter()
        .zip(outcomes)
        .filter_map(|(path, outcome)| match outcome {
            ItemOutcome::Done => None,
            ItemOutcome::Failed(reason) => Some((path.clone(), reason)),
            ItemOutcome::Refused => {
                let name = path.rsplit('/').next().unwrap_or(path);
                Some((path.clone(), not_a_name(name)))
            }
        })
        .collect();
    Ok(DeleteDone {
        deleted: counted,
        failures,
    })
}

/// Counts what the paths hold, the paths themselves included (Checking).
///
/// @param server the connection.
/// @param paths the paths, without line breaks.
/// @param set the tools the probe found.
/// @param progress the stop flag.
/// @return the total, or None when the command gave none; `Stopped` after Cancel; `Failed`
///   when the connection broke.
async fn count(
    server: &Server,
    paths: &[String],
    set: ToolSet,
    progress: &JobProgress,
) -> Result<Option<u64>, JobError> {
    let mut output = CountOutput::default();
    let ran = run(
        &server.handle,
        &script::count_command(set.rm_one_fs),
        &script::paths_input(paths),
        &mut output,
        progress,
        |_, _| {},
    )
    .await;
    match ran {
        Ok(Ran::Stopped) => Err(JobError::Stopped),
        Ok(Ran::Ended(_)) if progress.stopped() => Err(JobError::Stopped),
        Ok(Ran::Ended(Ended::Closed)) => Err(JobError::Failed(connection_lost(None, false))),
        Ok(Ran::Ended(Ended::Exited(_))) => Ok(output.total()),
        // Without a total the delete still runs; the row shows less.
        Ok(Ran::Ended(Ended::Refused)) | Err(_) => Ok(None),
    }
}
