//! A remote tree in memory for unit tests of walks, listings and the folder steps of a transfer
//! ([`RemoteFs`]). Its answers take a few turns of the runtime each, more for some paths than for
//! others, so answers to requests sent together come back out of order; it records how many
//! requests were in flight at once.

use std::collections::{BTreeMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use russh_sftp::protocol::FileAttributes;

use super::remote::RemoteFs;

/// The answer to a path that is not there.
pub const MISSING: &str = "No such file or folder.";
/// The answer to a path set to fail.
pub const REFUSED: &str = "Permission denied.";

/// One entry of the tree.
#[derive(Debug, Clone)]
enum Node {
    Folder {
        mtime: Option<u32>,
    },
    File {
        size: u64,
        mtime: Option<u32>,
    },
    /// A link to the full path of its target.
    Link {
        target: String,
    },
}

/// A remote tree in memory.
#[derive(Default)]
pub struct FakeFs {
    nodes: Mutex<BTreeMap<String, Node>>,
    /// Paths whose requests fail with [`REFUSED`].
    failing: HashSet<String>,
    running: AtomicUsize,
    most: AtomicUsize,
    /// Folder handles open: a folder read opens one and closes it when it ends, as
    /// russh-sftp's `read_dir` does (a read dropped before its end leaves it open).
    open: AtomicUsize,
    /// The requests, as "<request> <path>".
    requests: Mutex<Vec<String>>,
}

/// Locks a mutex, also after a panic elsewhere.
///
/// @param mutex the mutex.
/// @return the guard.
fn locked<Value>(mutex: &Mutex<Value>) -> std::sync::MutexGuard<'_, Value> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// The folder a path is in.
///
/// @param path the path.
/// @return the folder ("/" for a path at the top).
fn parent_of(path: &str) -> &str {
    match path.rfind('/') {
        Some(0) | None => "/",
        Some(slash) => path.get(..slash).unwrap_or("/"),
    }
}

/// The attributes the server sends for an entry, as its own (links not followed).
///
/// @param node the entry.
/// @return the attributes.
fn attributes_of(node: &Node) -> FileAttributes {
    match node {
        Node::Folder { mtime } => FileAttributes {
            permissions: Some(0o040_755),
            mtime: *mtime,
            ..FileAttributes::empty()
        },
        Node::File { size, mtime } => FileAttributes {
            permissions: Some(0o100_644),
            size: Some(*size),
            mtime: *mtime,
            ..FileAttributes::empty()
        },
        Node::Link { .. } => FileAttributes {
            permissions: Some(0o120_777),
            ..FileAttributes::empty()
        },
    }
}

impl FakeFs {
    /// Adds a folder (its parents must be added first to be listed).
    ///
    /// @param path the folder.
    /// @param mtime its modified time.
    /// @return the tree.
    pub fn folder(self, path: &str, mtime: u32) -> FakeFs {
        locked(&self.nodes).insert(path.to_owned(), Node::Folder { mtime: Some(mtime) });
        self
    }

    /// Adds a file.
    ///
    /// @param path the file.
    /// @param size its size.
    /// @return the tree.
    pub fn file(self, path: &str, size: u64) -> FakeFs {
        locked(&self.nodes).insert(
            path.to_owned(),
            Node::File {
                size,
                mtime: Some(1_000),
            },
        );
        self
    }

    /// Adds a link.
    ///
    /// @param path the link.
    /// @param target the full path it leads to (it may be missing).
    /// @return the tree.
    pub fn link(self, path: &str, target: &str) -> FakeFs {
        locked(&self.nodes).insert(
            path.to_owned(),
            Node::Link {
                target: target.to_owned(),
            },
        );
        self
    }

    /// Makes every request about a path fail with [`REFUSED`].
    ///
    /// @param path the path.
    /// @return the tree.
    pub fn failing(mut self, path: &str) -> FakeFs {
        self.failing.insert(path.to_owned());
        self
    }

    /// The most requests that were in flight at once.
    ///
    /// @return the number.
    pub fn most_in_flight(&self) -> usize {
        self.most.load(Ordering::Relaxed)
    }

    /// The folder handles open now.
    ///
    /// @return the number.
    pub fn open_handles(&self) -> usize {
        self.open.load(Ordering::Relaxed)
    }

    /// The requests made so far, as "<request> <path>".
    ///
    /// @return the requests in the order they were made.
    pub fn requests(&self) -> Vec<String> {
        locked(&self.requests).clone()
    }

    /// The modified time of an entry.
    ///
    /// @param path the entry.
    /// @return the time, or None when it has none or is not there.
    pub fn mtime(&self, path: &str) -> Option<u32> {
        match locked(&self.nodes).get(path) {
            Some(Node::Folder { mtime } | Node::File { mtime, .. }) => *mtime,
            _ => None,
        }
    }

    /// Tells whether a folder is there.
    ///
    /// @param path the folder.
    /// @return true when it is.
    pub fn has_folder(&self, path: &str) -> bool {
        matches!(locked(&self.nodes).get(path), Some(Node::Folder { .. }))
    }

    /// Starts a request: notes it and counts it in flight, then lets the runtime turn a few
    /// times, a different number for different paths.
    ///
    /// @param request the request's name.
    /// @param path its path.
    /// @return the reason when the path is set to fail.
    async fn start(&self, request: &str, path: &str) -> Result<(), String> {
        locked(&self.requests).push(format!("{request} {path}"));
        let running = self.running.fetch_add(1, Ordering::Relaxed) + 1;
        self.most.fetch_max(running, Ordering::Relaxed);
        let turns = path.bytes().map(usize::from).sum::<usize>() % 7;
        for _ in 0..turns {
            tokio::task::yield_now().await;
        }
        self.running.fetch_sub(1, Ordering::Relaxed);
        if self.failing.contains(path) {
            return Err(REFUSED.to_owned());
        }
        Ok(())
    }
}

impl RemoteFs for FakeFs {
    async fn stat(&self, path: &str) -> Result<FileAttributes, String> {
        self.start("stat", path).await?;
        let nodes = locked(&self.nodes);
        let mut node = nodes.get(path).ok_or_else(|| MISSING.to_owned())?;
        while let Node::Link { target } = node {
            node = nodes.get(target).ok_or_else(|| MISSING.to_owned())?;
        }
        Ok(attributes_of(node))
    }

    async fn read_folder(&self, path: &str) -> Result<Vec<(String, FileAttributes)>, String> {
        self.open.fetch_add(1, Ordering::Relaxed);
        let started = self.start("read", path).await;
        self.open.fetch_sub(1, Ordering::Relaxed);
        started?;
        let nodes = locked(&self.nodes);
        if !matches!(nodes.get(path), Some(Node::Folder { .. })) {
            return Err(MISSING.to_owned());
        }
        let mut items: Vec<(String, FileAttributes)> = vec![
            (".".to_owned(), attributes_of(&Node::Folder { mtime: None })),
            (
                "..".to_owned(),
                attributes_of(&Node::Folder { mtime: None }),
            ),
        ];
        // Not sorted, the way a server may send them.
        for (child, node) in nodes.iter().rev() {
            if child != path && parent_of(child) == path {
                let name = child.rsplit('/').next().unwrap_or_default();
                items.push((name.to_owned(), attributes_of(node)));
            }
        }
        Ok(items)
    }

    async fn read_link(&self, path: &str) -> Result<String, String> {
        self.start("readlink", path).await?;
        match locked(&self.nodes).get(path) {
            Some(Node::Link { target }) => Ok(target.clone()),
            _ => Err(MISSING.to_owned()),
        }
    }

    async fn make_folder(&self, path: &str) -> Result<(), String> {
        self.start("mkdir", path).await?;
        let mut nodes = locked(&self.nodes);
        if nodes.contains_key(path) {
            return Err("The server could not do it.".to_owned());
        }
        if !matches!(nodes.get(parent_of(path)), Some(Node::Folder { .. })) {
            return Err(MISSING.to_owned());
        }
        nodes.insert(path.to_owned(), Node::Folder { mtime: None });
        Ok(())
    }

    async fn set_attributes(&self, path: &str, attributes: FileAttributes) -> Result<(), String> {
        self.start("setstat", path).await?;
        match locked(&self.nodes).get_mut(path) {
            Some(Node::Folder { mtime } | Node::File { mtime, .. }) => {
                *mtime = attributes.mtime;
                Ok(())
            }
            _ => Err(MISSING.to_owned()),
        }
    }
}
