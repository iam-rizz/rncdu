use super::queue::{Member, Queue};
use super::{Batch, Entry, Part, Settings, Ticket};
use crate::platform::{self, DirBuffer};
use crate::tree::{Flags, Kind, Meta};
use crossbeam_channel::{Receiver, Sender};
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

/// Time between two looks at how busy the workers are.
const BOOST_CHECK: Duration = Duration::from_millis(30);
/// Never more workers than this, however slow the disk is.
const MAX_WORKERS: usize = 64;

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
    /// Entries that were delivered.
    pub found: AtomicU64,
    pub queue: Queue<Job>,
    /// Batches the receiver is done with.
    pub used: Receiver<Batch>,
}

impl Shared {
    pub fn start(self: &Arc<Self>, workers: usize, tx: &Sender<Batch>) -> io::Result<()> {
        for _ in 0..workers {
            let (shared, tx) = (Arc::clone(self), tx.clone());
            let result = thread::Builder::new()
                .name("rncdu-scan".to_owned())
                .spawn(move || Worker::new(&shared, &tx).run());
            if let Err(err) = result {
                self.queue.close();
                return Err(err);
            }
        }
        Ok(())
    }

    /// Adds workers for as long as they mostly wait for the disk and more of them help.
    /// Disks and network filesystems answer many requests at once.
    pub fn start_booster(self: &Arc<Self>, workers: usize, tx: Sender<Batch>) -> io::Result<()> {
        let shared = Arc::clone(self);
        let result = thread::Builder::new()
            .name("rncdu-boost".to_owned())
            .spawn(move || shared.boost(workers, &tx));
        result.map(drop).inspect_err(|_| self.queue.close())
    }

    fn boost(self: &Arc<Self>, cpus: usize, tx: &Sender<Batch>) {
        let mut workers = cpus;
        let mut before = (Instant::now(), platform::cpu_time(), 0);
        while workers < MAX_WORKERS && !self.queue.wait_for_end(BOOST_CHECK) {
            let now = (
                Instant::now(),
                platform::cpu_time(),
                self.found.load(Ordering::Relaxed),
            );
            let time = now.0.duration_since(before.0);
            let used = now.1.saturating_sub(before.1);
            before = now;
            // Not if they wait for work or for the receiver instead.
            let is_waiting =
                used < time.mul_f64(cpus as f64 / 2.0) && !self.queue.is_wanted() && !tx.is_full();
            if is_waiting {
                let more = workers.min(MAX_WORKERS - workers);
                // The ones that are there already can do it, too.
                if self.start(more, tx).is_err() {
                    return;
                }
                workers += more;
            }
        }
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
                self.todo.push(Todo {
                    depth: self.depth,
                    name: self.names.len(),
                    ticket,
                    dev: meta.dev,
                });
                self.names.extend_from_slice(name);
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

        if self.todo.len() > 1 && shared.queue.is_wanted() {
            // Others may only start inside directories that the receiver knows.
            self.deliver()?;
            self.share();
        } else if self.is_due() {
            self.deliver()?;
        }
        ControlFlow::Continue(())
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
        let found = batch.entries.len() as u64;
        self.shared.found.fetch_add(found, Ordering::Relaxed);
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
