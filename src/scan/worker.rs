use super::queue::{Member, Queue};
use super::{Batch, Entry, Part, Settings, Ticket};
use crate::platform::{self, DirBuffer};
use crate::tree::{Flags, Kind, Meta};
use crossbeam_channel::{Receiver, Sender};
use std::cmp::Reverse;
use std::io;
use std::ops::{ControlFlow, Range};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// Entries per batch. Keeps huge directories from arriving as one lump.
const BATCH: usize = 1024;
/// Nothing that was found waits longer than this, unless the disk is that slow.
const DELAY: Duration = Duration::from_millis(20);
/// Entries between two looks at the clock.
const CLOCK: usize = 32;
/// Tickets that a worker reserves at once.
const TICKETS: u64 = 256;

/// Workers that read from a hard disk at the same time.
const HARD_DISK_WORKERS: usize = 4;
/// Time between two looks at how busy these are.
const CPU_CHECK: Duration = Duration::from_millis(10);
/// CPU time for what happens to be in the cache already.
const CPU_BURST: Duration = Duration::from_millis(20);

/// A directory that is still to be read, and may be read by any worker.
pub(super) struct Job {
    pub path: PathBuf,
    pub ticket: Ticket,
    pub dev: u64,
}

pub(super) struct Shared {
    pub settings: Settings,
    /// An entry of the first directory that is left out.
    pub skip: Option<Vec<u8>>,
    pub next_ticket: AtomicU64,
    pub queue: Queue<Job>,
    /// Batches the receiver is done with.
    pub used: Receiver<Batch>,
}

impl Shared {
    /// If this fails, workers that did start go on.
    pub fn start(self: &Arc<Self>, workers: usize, tx: &Sender<Batch>) -> io::Result<()> {
        for _ in 0..workers {
            let (shared, tx) = (Arc::clone(self), tx.clone());
            thread::Builder::new()
                .name("rncdu-scan".to_owned())
                .spawn(move || Worker::new(&shared, &tx).run())?;
        }
        Ok(())
    }

    /// For hard disks: starts with a few workers, because every additional one makes the
    /// disk seek more. A real one keeps them waiting nearly all the time. If they get to
    /// use the CPU, the data comes from the cache or from a fast disk that only claims to
    /// be a hard disk, as many virtual ones do, and the other workers join in.
    pub fn start_careful(self: &Arc<Self>, cpus: usize, tx: Sender<Batch>) -> io::Result<()> {
        let few = cpus.min(HARD_DISK_WORKERS);
        self.start(few, &tx)?;
        if few == cpus {
            return Ok(());
        }
        let shared = Arc::clone(self);
        let watch = move || {
            let start = (Instant::now(), platform::cpu_time());
            while !shared.queue.wait_for_end(CPU_CHECK) {
                let used = platform::cpu_time().saturating_sub(start.1);
                if used > CPU_BURST + start.0.elapsed() / 3 {
                    // If that fails, it only takes longer.
                    let _ = shared.start(cpus - few, &tx);
                    return;
                }
            }
        };
        thread::Builder::new()
            .name("rncdu-watch".to_owned())
            .spawn(watch)?;
        Ok(())
    }
}

/// A directory that is still to be read, inside one that this worker has read.
struct Todo {
    /// Number of names below the job that the parent is.
    depth: usize,
    /// Where the name starts in `Worker::names`. It ends where the next one starts.
    name: usize,
    ticket: Ticket,
    dev: u64,
}

/// A directory inside the one that is being read.
struct Found {
    ino: u64,
    name: Range<usize>,
    ticket: Ticket,
    dev: u64,
}

/// Goes through a directory tree depth first, so all it needs to know about directories
/// that are still to be read is their name: the parents are part of the current path.
struct Worker<'a> {
    shared: &'a Shared,
    tx: &'a Sender<Batch>,
    member: Member<'a, Job>,
    /// Only empty while a directory is being read.
    buffer: Option<DirBuffer>,
    /// The directory that was read last, and how deep that is below the job.
    path: PathBuf,
    depth: usize,
    todo: Vec<Todo>,
    names: Vec<u8>,
    found: Vec<Found>,
    found_names: Vec<u8>,
    tickets: Range<u64>,
    batch: Batch,
    delivered: Instant,
}

impl<'a> Worker<'a> {
    fn new(shared: &'a Shared, tx: &'a Sender<Batch>) -> Self {
        Worker {
            shared,
            tx,
            member: shared.queue.join(),
            buffer: None,
            path: PathBuf::new(),
            depth: 0,
            todo: Vec::new(),
            names: Vec::new(),
            found: Vec::new(),
            found_names: Vec::new(),
            tickets: 0..0,
            batch: Batch::default(),
            delivered: Instant::now(),
        }
    }

    fn run(mut self) {
        while let Some(job) = self.next() {
            if self.work(job).is_break() {
                self.shared.queue.close();
                return;
            }
        }
    }

    fn next(&mut self) -> Option<Job> {
        if let Some(job) = self.member.take() {
            return Some(job);
        }
        // Whoever waits must not sit on results.
        if self.deliver().is_break() {
            self.shared.queue.close();
            return None;
        }
        self.member.wait()
    }

    /// Reads a directory and everything inside, except for what other workers take over.
    fn work(&mut self, job: Job) -> ControlFlow<()> {
        self.path = job.path;
        self.depth = 0;
        self.list(job.ticket, job.dev)?;
        while let Some(todo) = self.todo.pop() {
            while self.depth > todo.depth {
                self.path.pop();
                self.depth -= 1;
            }
            self.path
                .push(platform::name_to_os(&self.names[todo.name..]));
            self.depth += 1;
            self.names.truncate(todo.name);
            self.list(todo.ticket, todo.dev)?;
        }
        ControlFlow::Continue(())
    }

    /// Reads one directory.
    fn list(&mut self, ticket: Ticket, dev: u64) -> ControlFlow<()> {
        let shared = self.shared;
        let skip = shared.skip.as_deref().filter(|_| ticket == Ticket::ROOT);
        // Taken out for as long as the rest of `self` is needed as well.
        let mut buffer = self.buffer.take().unwrap_or_default();
        let path = std::mem::take(&mut self.path);
        let mut stopped = false;

        let result = platform::read_dir(&path, &mut buffer, |name, meta| {
            if skip == Some(name) {
                return ControlFlow::Continue(());
            }
            let meta = shared.classify(&path, dev, name, meta);
            let is_open = meta.kind == Kind::Dir && !meta.flags.is_uncounted();
            let ticket_inside = is_open.then(|| self.ticket());
            if let Some(ticket) = ticket_inside {
                let start = self.found_names.len();
                self.found_names.extend_from_slice(name);
                self.found.push(Found {
                    ino: meta.ino,
                    name: start..self.found_names.len(),
                    ticket,
                    dev: meta.dev,
                });
            }
            self.batch.names.extend_from_slice(name);
            self.batch.entries.push(Entry {
                name_end: self.batch.names.len(),
                meta,
                ticket: ticket_inside,
            });
            if self.is_due() {
                self.finish_part(ticket, None, false);
                stopped = self.deliver().is_break();
            }
            if stopped {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        });
        self.buffer = Some(buffer);
        self.path = path;
        if stopped {
            return ControlFlow::Break(());
        }
        self.finish_part(ticket, result.err(), true);
        self.plan();

        if self.todo.len() > 1 && shared.queue.is_wanted() {
            // Others may only start inside directories that the receiver knows.
            self.deliver()?;
            self.share();
        } else if self.is_due() {
            self.deliver()?;
        }
        ControlFlow::Continue(())
    }

    /// Queues the directories that were just found. Those with a low inode number come
    /// first: that is close to the order on the disk, so a hard disk has to seek less and
    /// read-ahead pays off.
    fn plan(&mut self) {
        self.found.sort_unstable_by_key(|found| Reverse(found.ino));
        for found in self.found.drain(..) {
            self.todo.push(Todo {
                depth: self.depth,
                name: self.names.len(),
                ticket: found.ticket,
                dev: found.dev,
            });
            self.names.extend_from_slice(&self.found_names[found.name]);
        }
        self.found_names.clear();
    }

    /// Gives the older half of the work away. It is higher up, so there is more to it.
    fn share(&mut self) {
        let half = self.todo.len() / 2;
        let names_end = self.todo[half].name;
        let (path, names, depth) = (&self.path, &self.names, self.depth);
        let mut ends: Vec<usize> = self.todo[1..=half].iter().map(|todo| todo.name).collect();
        let jobs = self
            .todo
            .drain(..half)
            .zip(ends.drain(..))
            .map(|(todo, end)| {
                // `path` is `depth` names below the job.
                let parent = path.ancestors().nth(depth - todo.depth);
                let name = platform::name_to_os(&names[todo.name..end]);
                Job {
                    path: parent.unwrap_or(path).join(name),
                    ticket: todo.ticket,
                    dev: todo.dev,
                }
            });
        self.shared.queue.share(jobs);
        self.names.drain(..names_end);
        for todo in &mut self.todo {
            todo.name -= names_end;
        }
    }

    fn ticket(&mut self) -> Ticket {
        if self.tickets.is_empty() {
            let first = self
                .shared
                .next_ticket
                .fetch_add(TICKETS, Ordering::Relaxed);
            self.tickets = first..first + TICKETS;
        }
        let ticket = Ticket(self.tickets.start);
        self.tickets.start += 1;
        ticket
    }

    /// Whether the batch should be delivered now.
    fn is_due(&self) -> bool {
        let entries = self.batch.entries.len();
        entries >= BATCH || entries.is_multiple_of(CLOCK) && self.delivered.elapsed() >= DELAY
    }

    fn finish_part(&mut self, dir: Ticket, error: Option<io::Error>, last: bool) {
        self.batch.parts.push(Part {
            dir,
            entries_end: self.batch.entries.len(),
            error,
            last,
        });
    }

    /// Breaks when the receiver is gone.
    fn deliver(&mut self) -> ControlFlow<()> {
        self.delivered = Instant::now();
        if self.batch.parts.is_empty() {
            return ControlFlow::Continue(());
        }
        let mut next = self.shared.used.try_recv().unwrap_or_default();
        next.names.clear();
        next.entries.clear();
        next.parts.clear();
        let batch = std::mem::replace(&mut self.batch, next);
        match self.tx.send(batch) {
            Ok(()) => ControlFlow::Continue(()),
            Err(_) => ControlFlow::Break(()),
        }
    }
}

impl Shared {
    fn classify(&self, dir: &Path, dev: u64, name: &[u8], meta: io::Result<Meta>) -> Meta {
        let mut meta = meta.unwrap_or_else(|_| {
            let mut meta = Meta::new(Kind::File);
            meta.flags.insert(Flags::READ_ERROR);
            meta
        });
        let Settings { options, root_dev } = &self.settings;
        let is_dir = meta.kind == Kind::Dir;
        let name = platform::name_to_os(name);
        let known = !meta.flags.contains(Flags::READ_ERROR);

        if options.exclude.is_match(dir, Path::new(&name), is_dir) {
            meta.flags = Flags::EXCLUDED;
        } else if options.one_file_system && known && meta.dev != *root_dev {
            meta.flags = Flags::OTHER_FS;
        } else if is_dir
            && !options.include_kernfs
            && meta.dev != dev
            && platform::is_kernfs(&dir.join(&name))
        {
            meta.flags = Flags::KERNFS;
        }
        meta
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::scan::{Ingest, ScanOptions};
    use crate::tree::Tree;
    use crossbeam_channel::bounded;
    use std::fs;

    #[test]
    fn a_careful_start_finds_everything() {
        let tmp = tempfile::tempdir().unwrap();
        for n in 0..300 {
            let dir = tmp.path().join(format!("{}/{}/{n}", n % 3, n % 20));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("file"), "").unwrap();
        }
        let root = platform::stat(tmp.path()).unwrap();
        for cpus in [1, 4, 5, 32] {
            let (tx, batches) = bounded(2);
            let (_used_tx, used) = bounded(2);
            let shared = Arc::new(Shared {
                settings: Settings {
                    options: Arc::new(ScanOptions::default()),
                    root_dev: root.dev,
                },
                skip: None,
                next_ticket: AtomicU64::new(1),
                queue: Queue::new(Job {
                    path: tmp.path().to_owned(),
                    ticket: Ticket::ROOT,
                    dev: root.dev,
                }),
                used,
            });
            shared.start_careful(cpus, tx).unwrap();
            let mut tree = Tree::new(b"root", &root).unwrap();
            let mut ingest = Ingest::new(tree.root());
            for batch in &batches {
                ingest.apply(&mut tree, &batch).unwrap();
            }
            let items = tree.dir(tree.root()).unwrap().items;
            assert_eq!(items, 3 + 60 + 300 + 300, "{cpus} CPUs");
        }
    }
}
