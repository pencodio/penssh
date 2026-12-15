//! The pool of SFTP sessions that transfers share: leasing a session, giving it back or throwing
//! it away.

use super::{Arc, Client, Handle, Instant, Mutex, MutexGuard, SftpSession, pipelined};

/// The SFTP sessions of the transfer slots.
#[derive(Default)]
pub(super) struct Pool {
    /// The window's SSH session to the destination, while connected.
    pub(super) connection: Option<Arc<Handle<Client>>>,
    /// The window's first SFTP session (listings, Checking, and the fallback).
    pub(super) main: Option<Arc<SftpSession>>,
    /// The login folder of the connection, for the safety rules of deletes on the server.
    pub(super) home: Option<crate::sftp::Folder>,
    /// Slot sessions without work, with the time they became idle.
    pub(super) idle: Vec<(Arc<SftpSession>, Instant)>,
    /// Slot sessions that are open (idle or in use).
    pub(super) open: usize,
    /// The server refused another channel: transfers share the open sessions.
    pub(super) refused: bool,
    /// Counts the connections; a lease of an older one is dropped.
    pub(super) generation: u64,
    /// Upload part files a cancelled job could not remove (the connection was gone); the
    /// window's clean-up removes them with the next connection.
    pub(super) leftovers: Vec<String>,
    /// The server temp folder of this connection; None when it cannot be used (or not ready).
    pub(super) temp: Option<String>,
    /// Whether a rename from the temp folder into a destination folder works, by folder: one
    /// try per folder, which the jobs that need the folder while it runs wait for.
    pub(super) renames: std::collections::HashMap<String, Arc<tokio::sync::OnceCell<bool>>>,
}

/// The pool, shared with the running jobs.
pub(super) type SharedPool = Arc<Mutex<Pool>>;

/// Locks the pool, also after a panic elsewhere.
///
/// @param pool the pool.
/// @return the guard.
pub(super) fn lock(pool: &SharedPool) -> MutexGuard<'_, Pool> {
    match pool.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// A session lent to one job.
pub(super) struct Lease {
    pub(super) session: Arc<SftpSession>,
    /// A slot session (given back to the pool), not the shared first one.
    pub(super) slot: bool,
    pub(super) generation: u64,
}

/// Takes a session for a job: an idle slot session, a new one, or the shared first session
/// when the server refuses more channels.
///
/// @param pool the pool.
/// @param limit the most slot sessions.
/// @return the lease, or why there is no session (not connected).
pub(super) async fn acquire(pool: &SharedPool, limit: usize) -> Result<Lease, String> {
    let (connection, generation) = {
        let mut pool = lock(pool);
        let generation = pool.generation;
        if let Some((session, _)) = pool.idle.pop() {
            return Ok(Lease {
                session,
                slot: true,
                generation,
            });
        }
        let Some(main) = pool.main.clone() else {
            return Err(crate::errors::RESET.to_owned());
        };
        match pool.connection.clone() {
            Some(connection) if !pool.refused && pool.open < limit => {
                pool.open += 1;
                (connection, generation)
            }
            _ => {
                return Ok(Lease {
                    session: main,
                    slot: false,
                    generation,
                });
            }
        }
    };
    match pipelined::open_session(&connection).await {
        Ok(session) => Ok(Lease {
            session: Arc::new(session),
            slot: true,
            generation,
        }),
        Err(_) => {
            let mut pool = lock(pool);
            if pool.generation == generation {
                pool.open = pool.open.saturating_sub(1);
                pool.refused = true;
            }
            match pool.main.clone() {
                Some(main) => Ok(Lease {
                    session: main,
                    slot: false,
                    generation,
                }),
                None => Err(crate::errors::RESET.to_owned()),
            }
        }
    }
}

/// Gives a session back after a job.
///
/// @param pool the pool.
/// @param lease the lease.
pub(super) fn release(pool: &SharedPool, lease: Lease) {
    if !lease.slot {
        return;
    }
    let mut pool = lock(pool);
    if pool.generation == lease.generation {
        pool.idle.push((lease.session, Instant::now()));
    }
}

/// Closes a slot session after a stopped job: replies to its requests may still come.
///
/// @param pool the pool.
/// @param lease the lease.
pub(super) fn discard(pool: &SharedPool, lease: Lease) {
    if !lease.slot {
        return;
    }
    {
        let mut pool = lock(pool);
        if pool.generation == lease.generation {
            pool.open = pool.open.saturating_sub(1);
        }
    }
    tokio::spawn(async move {
        let _ = lease.session.close().await;
    });
}
