//! Parallel directory scan.
//!
//! Workers read directories and send what they find through a bounded channel. The
//! receiver owns the tree and applies it with `Ingest`.

mod ingest;
mod queue;
mod worker;

pub use ingest::Ingest;

use crate::exclude::Exclude;
use crate::platform::{self, DirBuffer};
use crate::tree::{Kind, Meta, Tree, TreeError};
use crossbeam_channel::{Receiver, Sender, bounded};
use queue::Queue;
use std::io;
use std::num::NonZeroUsize;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::thread;
use worker::{Job, Shared};

/// Batches waiting for the receiver before workers pause. Reused batches keep their
/// memory, up to 100 KiB each, so this also limits how much that adds up to.
const BACKLOG: usize = 32;

/// Identifies a directory whose contents are still to come.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Ticket(u64);

impl Ticket {
    const ROOT: Ticket = Ticket(0);
}

#[derive(Default)]
pub struct ScanOptions {
    /// `None` starts one worker for each CPU, or only a few if they would mostly wait for a
    /// hard disk.
    pub threads: Option<NonZeroUsize>,
    pub one_file_system: bool,
    pub include_kernfs: bool,
    pub exclude: Exclude,
}

struct Entry {
    name_end: usize,
    meta: Meta,
    /// Set for directories that will be listed later.
    ticket: Option<Ticket>,
}

/// The contents of some directories, or parts of them.
#[derive(Default)]
pub struct Batch {
    /// All names back to back, to avoid one allocation per entry.
    names: Vec<u8>,
    entries: Vec<Entry>,
    parts: Vec<Part>,
}

/// Entries of one directory: those after the part before.
struct Part {
    dir: Ticket,
    entries_end: usize,
    /// Set if the directory could not be read completely.
    error: Option<io::Error>,
    /// Nothing else follows for this directory.
    last: bool,
}

/// Everything a later scan of one of the directories needs to give the same results.
#[derive(Clone)]
pub struct Settings {
    options: Arc<ScanOptions>,
    /// The filesystem that `one_file_system` stays on.
    root_dev: u64,
}

/// A running scan. Dropping it stops the workers once they finish the
/// directory they are reading.
pub struct Scan {
    pub root_path: PathBuf,
    pub root: Meta,
    /// Disconnects when the scan is complete.
    pub batches: Receiver<Batch>,
    used: Sender<Batch>,
    settings: Settings,
}

impl Scan {
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Hands an applied batch back, so that its memory can be used again.
    pub fn recycle(&self, batch: Batch) {
        // When enough are waiting already, this one is simply freed.
        let _ = self.used.try_send(batch);
    }
}

/// Starts scanning `path`. Fails if it is not a readable directory.
pub fn start(path: &Path, options: ScanOptions) -> io::Result<Scan> {
    let root_path = path.canonicalize()?;
    let root = platform::stat(&root_path)?;
    let settings = Settings {
        options: Arc::new(options),
        root_dev: root.dev,
    };
    launch(root_path, root, settings, None)
}

/// Scans a directory from an earlier scan again. The path must be the one from that scan.
pub fn rescan(path: &Path, settings: &Settings) -> io::Result<Scan> {
    let root = platform::stat(path)?;
    launch(path.to_owned(), root, settings.clone(), None)
}

/// Scans the directory above one from an earlier scan, except for the one that is known
/// already.
pub fn scan_above(known: &Path, settings: &Settings) -> io::Result<Scan> {
    let (Some(path), Some(name)) = (known.parent(), known.file_name()) else {
        return Err(io::Error::from(io::ErrorKind::NotFound));
    };
    let root = platform::stat(path)?;
    if settings.options.one_file_system && root.dev != settings.root_dev {
        let text = "On another filesystem, and -x stays on one";
        return Err(io::Error::new(io::ErrorKind::CrossesDevices, text));
    }
    let skip = platform::path_to_bytes(Path::new(name)).to_vec();
    launch(path.to_owned(), root, settings.clone(), Some(skip))
}

fn launch(
    root_path: PathBuf,
    root: Meta,
    settings: Settings,
    skip: Option<Vec<u8>>,
) -> io::Result<Scan> {
    if root.kind != Kind::Dir {
        return Err(io::Error::from(io::ErrorKind::NotADirectory));
    }
    // Report an unreadable root right away instead of showing an empty tree.
    platform::read_dir(&root_path, &mut DirBuffer::default(), |_, _| {
        ControlFlow::Break(())
    })?;

    let (tx, batches) = bounded(BACKLOG);
    let (used_tx, used) = bounded(BACKLOG);
    let shared = Arc::new(Shared {
        settings: settings.clone(),
        skip,
        used,
        next_ticket: AtomicU64::new(1),
        queue: Queue::new(Job {
            path: root_path.clone(),
            ticket: Ticket::ROOT,
            dev: root.dev,
        }),
    });
    let cpus = || thread::available_parallelism().map_or(1, NonZeroUsize::get);
    let started = match settings.options.threads {
        Some(threads) => shared.start(threads.get(), &tx),
        None if platform::is_hard_disk(&root_path, root.dev) => shared.start_careful(cpus(), tx),
        None => shared.start(cpus(), &tx),
    };
    started.inspect_err(|_| shared.queue.close())?;
    Ok(Scan {
        root_path,
        root,
        batches,
        used: used_tx,
        settings,
    })
}

/// Scans `path` to completion. `progress` runs after every batch.
pub fn scan_to_tree(
    path: &Path,
    options: ScanOptions,
    mut progress: impl FnMut(&Tree),
) -> Result<Tree, ScanError> {
    let scan = start(path, options)?;
    let mut tree = Tree::new(&platform::path_to_bytes(&scan.root_path), &scan.root)?;
    let mut ingest = Ingest::new(tree.root());
    for batch in &scan.batches {
        ingest.apply(&mut tree, &batch)?;
        scan.recycle(batch);
        progress(&tree);
    }
    Ok(tree)
}

#[derive(Debug)]
pub enum ScanError {
    Io(io::Error),
    Tree(TreeError),
}

impl std::fmt::Display for ScanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScanError::Io(err) => err.fmt(f),
            ScanError::Tree(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for ScanError {}

impl From<io::Error> for ScanError {
    fn from(err: io::Error) -> Self {
        ScanError::Io(err)
    }
}

impl From<TreeError> for ScanError {
    fn from(err: TreeError) -> Self {
        ScanError::Tree(err)
    }
}
