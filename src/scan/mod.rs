//! Parallel directory scan.
//!
//! Workers read directories and send `Listing`s through a bounded channel. The
//! receiver owns the tree and applies them with `Ingest`.

mod ingest;
mod queue;

pub use ingest::Ingest;

use crate::exclude::Exclude;
use crate::platform::{self, DirBuffer};
use crate::tree::{Flags, Kind, Meta, Tree, TreeError};
use crossbeam_channel::{Receiver, Sender, bounded};
use queue::Queue;
use std::io;
use std::num::NonZeroUsize;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;

/// Entries per message. Keeps huge directories from arriving as one lump.
const CHUNK: usize = 1024;
/// Messages waiting for the receiver before workers pause. Reused messages keep
/// their memory, up to 100 KiB each, so this also limits how much that adds up to.
const BACKLOG: usize = 64;

/// Identifies a directory whose contents are still to come.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Ticket(u64);

impl Ticket {
    const ROOT: Ticket = Ticket(0);
}

pub struct ScanOptions {
    pub threads: NonZeroUsize,
    pub one_file_system: bool,
    pub include_kernfs: bool,
    pub exclude: Exclude,
}

impl Default for ScanOptions {
    fn default() -> Self {
        ScanOptions {
            threads: thread::available_parallelism().unwrap_or(NonZeroUsize::MIN),
            one_file_system: false,
            include_kernfs: false,
            exclude: Exclude::default(),
        }
    }
}

struct Entry {
    name_end: usize,
    meta: Meta,
    /// Set for directories that will be listed later.
    ticket: Option<Ticket>,
}

/// Part of the contents of one directory.
pub struct Listing {
    dir: Ticket,
    /// All names back to back, to avoid one allocation per entry.
    names: Vec<u8>,
    entries: Vec<Entry>,
    /// Set if the directory could not be read completely.
    error: Option<io::Error>,
    last: bool,
}

impl Listing {
    /// An empty listing for `dir` that takes over the memory of `used`.
    fn reuse(used: Option<Listing>, dir: Ticket) -> Self {
        let (mut names, mut entries) = used.map_or_else(Default::default, |l| (l.names, l.entries));
        names.clear();
        entries.clear();
        Listing {
            dir,
            names,
            entries,
            error: None,
            last: false,
        }
    }

    fn push(&mut self, name: &[u8], meta: Meta, ticket: Option<Ticket>) {
        self.names.extend_from_slice(name);
        self.entries.push(Entry {
            name_end: self.names.len(),
            meta,
            ticket,
        });
    }
}

struct Job {
    path: PathBuf,
    ticket: Ticket,
    dev: u64,
}

struct Shared {
    settings: Settings,
    /// An entry of the first directory that is left out.
    skip: Option<Vec<u8>>,
    next_ticket: AtomicU64,
    queue: Queue<Job>,
    /// Listings the receiver is done with.
    used: Receiver<Listing>,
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
    pub listings: Receiver<Listing>,
    used: Sender<Listing>,
    settings: Settings,
}

impl Scan {
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Hands an applied listing back, so that its memory can be used again.
    pub fn recycle(&self, listing: Listing) {
        // When enough are waiting already, this one is simply freed.
        let _ = self.used.try_send(listing);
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

    let (tx, listings) = bounded(BACKLOG);
    let (used_tx, used) = bounded(BACKLOG);
    let threads = settings.options.threads.get();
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
    for n in 0..threads {
        let shared = Arc::clone(&shared);
        let tx = tx.clone();
        thread::Builder::new()
            .name(format!("rncdu-scan-{n}"))
            .spawn(move || shared.work(&tx))?;
    }
    Ok(Scan {
        root_path,
        root,
        listings,
        used: used_tx,
        settings,
    })
}

/// Scans `path` to completion. `progress` runs after every message.
pub fn scan_to_tree(
    path: &Path,
    options: ScanOptions,
    mut progress: impl FnMut(&Tree),
) -> Result<Tree, ScanError> {
    let scan = start(path, options)?;
    let mut tree = Tree::new(&platform::path_to_bytes(&scan.root_path), &scan.root)?;
    let mut ingest = Ingest::new(tree.root());
    for listing in &scan.listings {
        ingest.apply(&mut tree, &listing)?;
        scan.recycle(listing);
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

impl Shared {
    fn work(&self, tx: &Sender<Listing>) {
        let mut buffer = DirBuffer::default();
        let mut jobs = Vec::new();
        while let Some(job) = self.queue.next() {
            if self.list(&job, &mut buffer, &mut jobs, tx).is_break() {
                self.queue.close();
            }
        }
    }

    /// Lists one directory. `buffer` and `jobs` are only passed in to be reused;
    /// `jobs` is empty before and, unless the scan was stopped, after.
    fn list(
        &self,
        job: &Job,
        buffer: &mut DirBuffer,
        jobs: &mut Vec<Job>,
        tx: &Sender<Listing>,
    ) -> ControlFlow<()> {
        let blank = || Listing::reuse(self.used.try_recv().ok(), job.ticket);
        let mut listing = blank();
        let mut closed = false;
        let skip = self.skip.as_deref().filter(|_| job.ticket == Ticket::ROOT);

        let result = platform::read_dir(&job.path, buffer, |name, meta| {
            if skip == Some(name) {
                return ControlFlow::Continue(());
            }
            let meta = self.classify(job, name, meta);
            let descend = meta.kind == Kind::Dir && !meta.flags.is_uncounted();
            let ticket = descend.then(|| Ticket(self.next_ticket.fetch_add(1, Ordering::Relaxed)));
            if let Some(ticket) = ticket {
                let path = job.path.join(platform::name_to_os(name));
                jobs.push(Job {
                    path,
                    ticket,
                    dev: meta.dev,
                });
            }
            listing.push(name, meta, ticket);

            if listing.entries.len() == CHUNK {
                let full = std::mem::replace(&mut listing, blank());
                closed = self.deliver(full, jobs, tx).is_break();
            }
            if closed {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        });
        if closed {
            return ControlFlow::Break(());
        }
        listing.error = result.err();
        listing.last = true;
        self.deliver(listing, jobs, tx)
    }

    /// Sends the listing before queueing its subdirectories, so that a directory
    /// always reaches the tree before its contents do.
    fn deliver(
        &self,
        listing: Listing,
        jobs: &mut Vec<Job>,
        tx: &Sender<Listing>,
    ) -> ControlFlow<()> {
        if tx.send(listing).is_err() {
            return ControlFlow::Break(());
        }
        self.queue.extend(jobs);
        ControlFlow::Continue(())
    }

    fn classify(&self, job: &Job, name: &[u8], meta: io::Result<Meta>) -> Meta {
        let mut meta = meta.unwrap_or_else(|_| {
            let mut meta = Meta::new(Kind::File);
            meta.flags.insert(Flags::READ_ERROR);
            meta
        });
        let Settings { options, root_dev } = &self.settings;
        let is_dir = meta.kind == Kind::Dir;
        let name = platform::name_to_os(name);
        let known = !meta.flags.contains(Flags::READ_ERROR);

        if options
            .exclude
            .is_match(&job.path, Path::new(&name), is_dir)
        {
            meta.flags = Flags::EXCLUDED;
        } else if options.one_file_system && known && meta.dev != *root_dev {
            meta.flags = Flags::OTHER_FS;
        } else if is_dir
            && !options.include_kernfs
            && meta.dev != job.dev
            && platform::is_kernfs(&job.path.join(&name))
        {
            meta.flags = Flags::KERNFS;
        }
        meta
    }
}
