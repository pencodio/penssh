//! An SFTP server in memory for unit tests of a window's task: a real [`SftpSession`] talks to
//! it over a pipe. Every folder lists the same files; it records when each listing was asked
//! for, and a rename waits until the test lets it go.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use russh_sftp::client::SftpSession;
use russh_sftp::protocol::{
    Attrs, File, FileAttributes, Handle, Name, Status, StatusCode, Version,
};
use russh_sftp::server::Handler;
use tokio::sync::Notify;

/// What the test sees of the server.
#[derive(Clone, Default)]
pub struct FakeServer {
    /// The names of the files every folder lists.
    pub names: Arc<Mutex<Vec<String>>>,
    /// The folders listed (`opendir`), with when.
    pub listed: Arc<Mutex<Vec<(Instant, String)>>>,
    /// A rename waits for one notice of this.
    pub rename_goes: Arc<Notify>,
}

impl FakeServer {
    /// Starts the server and opens a session to it.
    ///
    /// @return the session.
    pub async fn session(&self) -> Arc<SftpSession> {
        let (client, server) = tokio::io::duplex(64 * 1024);
        russh_sftp::server::run(
            server,
            Session {
                fake: self.clone(),
                handles: 0,
                read: HashSet::new(),
            },
        )
        .await;
        Arc::new(
            SftpSession::new(client)
                .await
                .expect("the fake server answers"),
        )
    }

    /// The folders listed so far.
    ///
    /// @return their paths, oldest first.
    pub fn listed_paths(&self) -> Vec<String> {
        lock(&self.listed)
            .iter()
            .map(|(_, path)| path.clone())
            .collect()
    }
}

/// Locks a mutex of the fake, also after a panic elsewhere.
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// One session's state on the server.
struct Session {
    fake: FakeServer,
    /// Counts the folder handles.
    handles: u32,
    /// The handles whose names were sent.
    read: HashSet<String>,
}

/// An OK answer.
fn ok(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: "Ok".to_owned(),
        language_tag: "en-US".to_owned(),
    }
}

impl Handler for Session {
    type Error = StatusCode;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported
    }

    async fn init(
        &mut self,
        _version: u32,
        _extensions: HashMap<String, String>,
    ) -> Result<Version, Self::Error> {
        Ok(Version::new())
    }

    async fn opendir(&mut self, id: u32, path: String) -> Result<Handle, Self::Error> {
        lock(&self.fake.listed).push((Instant::now(), path));
        self.handles += 1;
        Ok(Handle {
            id,
            handle: format!("folder-{}", self.handles).into(),
        })
    }

    async fn readdir(
        &mut self,
        id: u32,
        handle: russh_sftp::protocol::SftpHandle,
    ) -> Result<Name, Self::Error> {
        let key = String::from_utf8_lossy(handle.as_bytes()).into_owned();
        if !self.read.insert(key) {
            return Err(StatusCode::Eof);
        }
        let files = lock(&self.fake.names)
            .iter()
            .map(|name| {
                File::new(
                    name.as_str(),
                    FileAttributes {
                        size: Some(1),
                        permissions: Some(0o100_644),
                        mtime: Some(1_700_000_000),
                        ..FileAttributes::default()
                    },
                )
            })
            .collect();
        Ok(Name { id, files })
    }

    async fn close(
        &mut self,
        id: u32,
        _handle: russh_sftp::protocol::SftpHandle,
    ) -> Result<Status, Self::Error> {
        Ok(ok(id))
    }

    async fn lstat(&mut self, _id: u32, _path: String) -> Result<Attrs, Self::Error> {
        Err(StatusCode::NoSuchFile)
    }

    async fn rename(
        &mut self,
        id: u32,
        _old_path: String,
        _new_path: String,
    ) -> Result<Status, Self::Error> {
        self.fake.rename_goes.notified().await;
        Ok(ok(id))
    }
}
