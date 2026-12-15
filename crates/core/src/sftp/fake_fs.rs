//! A remote tree in memory for unit tests of walks, listings, the folder steps of a transfer and
//! deletes on the server ([`RemoteFs`]). Its answers take a few turns of the runtime each, more
//! for some paths than for others, so answers to requests sent together come back out of order;
//! it records how many requests were in flight at once, in all and of each kind.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use russh_sftp::protocol::FileAttributes;

use super::remote::RemoteFs;

/// The answer to a path that is not there.
pub const MISSING: &str = "No such file or folder.";
/// The answer to a path set to fail.
pub const REFUSED: &str = "Permission denied.";
/// The answer to a request the tree cannot do (a folder that is not empty, a name taken).
pub const CANNOT: &str = "The server could not do it.";
/// The most links a real path follows.
const LINK_DEPTH: usize = 40;

/// Called when a request starts, with the number of requests started so far (this one
/// included).
type RequestHook = Box<dyn Fn(usize) + Send + Sync>;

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
    /// Per kind of request ("read", "remove", …): (in flight now, most in flight at once).
    by_kind: Mutex<HashMap<String, (usize, usize)>>,
    on_request: Option<RequestHook>,
    /// The answers carry no permissions, so no kind (a server that sends none).
    without_kinds: bool,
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

    /// Calls a function each time a request starts (a test stops a job after some requests).
    ///
    /// @param hook called with the number of requests started so far, this one included.
    /// @return the tree.
    pub fn on_request(mut self, hook: impl Fn(usize) + Send + Sync + 'static) -> FakeFs {
        self.on_request = Some(Box::new(hook));
        self
    }

    /// Makes the answers carry no permissions, so the kinds are unknown (`is_dir` and
    /// `is_symlink` are false for everything), as on a server that sends none.
    ///
    /// @return the tree.
    pub fn without_kinds(mut self) -> FakeFs {
        self.without_kinds = true;
        self
    }

    /// The attributes the tree sends for an entry.
    ///
    /// @param node the entry.
    /// @return its attributes, without permissions when the kinds are hidden.
    fn sent(&self, node: &Node) -> FileAttributes {
        let mut attributes = attributes_of(node);
        if self.without_kinds {
            attributes.permissions = None;
        }
        attributes
    }

    /// The most requests of one kind that were in flight at once.
    ///
    /// @param kind the request's name ("read", "lstat", "remove", "rmdir", "realpath", …).
    /// @return the number.
    pub fn most_in_flight_of(&self, kind: &str) -> usize {
        locked(&self.by_kind).get(kind).map_or(0, |(_, most)| *most)
    }

    /// Tells whether an entry is there (a link counts as itself).
    ///
    /// @param path the entry.
    /// @return true when it is.
    pub fn has(&self, path: &str) -> bool {
        locked(&self.nodes).contains_key(path)
    }

    /// The paths of every entry, sorted.
    ///
    /// @return the paths.
    pub fn paths(&self) -> Vec<String> {
        locked(&self.nodes).keys().cloned().collect()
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
        let started = {
            let mut requests = locked(&self.requests);
            requests.push(format!("{request} {path}"));
            requests.len()
        };
        if let Some(hook) = &self.on_request {
            hook(started);
        }
        let running = self.running.fetch_add(1, Ordering::Relaxed) + 1;
        self.most.fetch_max(running, Ordering::Relaxed);
        self.count_kind(request, true);
        let turns = path.bytes().map(usize::from).sum::<usize>() % 7;
        for _ in 0..turns {
            tokio::task::yield_now().await;
        }
        self.count_kind(request, false);
        self.running.fetch_sub(1, Ordering::Relaxed);
        if self.failing.contains(path) {
            return Err(REFUSED.to_owned());
        }
        Ok(())
    }
}

impl FakeFs {
    /// Counts a request of a kind in or out of flight.
    ///
    /// @param kind the request's name.
    /// @param starting true when it starts, false when it ends.
    fn count_kind(&self, kind: &str, starting: bool) {
        let mut by_kind = locked(&self.by_kind);
        let (now, most) = by_kind.entry(kind.to_owned()).or_insert((0, 0));
        if starting {
            *now += 1;
            *most = (*most).max(*now);
        } else {
            *now = now.saturating_sub(1);
        }
    }
}

/// The real path of a path in a tree: each link in it followed, `.` and `..` read.
///
/// @param nodes the tree.
/// @param path an absolute path.
/// @param depth the links followed so far.
/// @return the real path, or [`MISSING`].
fn resolve(nodes: &BTreeMap<String, Node>, path: &str, depth: usize) -> Result<String, String> {
    let mut current = "/".to_owned();
    for part in path.split('/') {
        match part {
            "" | "." => continue,
            ".." => {
                current = parent_of(&current).to_owned();
                continue;
            }
            _ => {}
        }
        let next = super::remote::join(&current, part);
        current = match nodes.get(&next) {
            Some(Node::Link { target }) if depth < LINK_DEPTH => resolve(nodes, target, depth + 1)?,
            Some(Node::Link { .. }) | None => return Err(MISSING.to_owned()),
            Some(_) => next,
        };
    }
    Ok(current)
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
                items.push((name.to_owned(), self.sent(node)));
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

    async fn lstat(&self, path: &str) -> Result<FileAttributes, String> {
        self.start("lstat", path).await?;
        // Links in the folders above are followed; only the last part is not.
        let nodes = locked(&self.nodes);
        let name = path.rsplit('/').next().unwrap_or_default();
        let folder = resolve(&nodes, parent_of(path), 0)?;
        nodes
            .get(&super::remote::join(&folder, name))
            .map(|node| self.sent(node))
            .ok_or_else(|| MISSING.to_owned())
    }

    async fn remove_file(&self, path: &str) -> Result<(), String> {
        self.start("remove", path).await?;
        let mut nodes = locked(&self.nodes);
        match nodes.get(path) {
            None => Err(MISSING.to_owned()),
            Some(Node::Folder { .. }) => Err(CANNOT.to_owned()),
            Some(_) => {
                nodes.remove(path);
                Ok(())
            }
        }
    }

    async fn remove_folder(&self, path: &str) -> Result<(), String> {
        self.start("rmdir", path).await?;
        let mut nodes = locked(&self.nodes);
        if !matches!(nodes.get(path), Some(Node::Folder { .. })) {
            return Err(if nodes.contains_key(path) {
                CANNOT.to_owned()
            } else {
                MISSING.to_owned()
            });
        }
        if nodes
            .keys()
            .any(|child| child != path && parent_of(child) == path)
        {
            return Err(CANNOT.to_owned());
        }
        nodes.remove(path);
        Ok(())
    }

    async fn real_path(&self, path: &str) -> Result<String, String> {
        self.start("realpath", path).await?;
        resolve(&locked(&self.nodes), path, 0)
    }
}
