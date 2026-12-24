//! Deletes items permanently.
//!
//! What was confirmed is what gets deleted: an item that is no longer the one from the
//! scan is refused. Links are deleted, never followed, and nothing on another filesystem
//! or behind a mount point is touched.

use crate::format::reason;
use crate::platform::{Dir, DirBuffer, Entries, FileId, name_to_os};
use crate::tree::{Kind, NodeId, Tree};
use crossbeam_channel::{Receiver, bounded};
use std::fmt;
use std::io;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// Directories that are kept open on the way down. The ones above are opened again
/// later, so that deep trees do not run into the limit for open files.
const OPEN: usize = 32;
/// Failures that are kept with their path. The rest is only counted.
const MAX_FAILURES: usize = 100;
/// Time between progress reports.
const REPORT: Duration = Duration::from_millis(50);

/// An item to delete, as it was during the scan.
#[derive(Clone, Debug)]
pub struct Target {
    dir: PathBuf,
    dir_id: FileId,
    name: Vec<u8>,
    kind: Kind,
    ino: u64,
}

impl Target {
    /// `None` for the root, which cannot be deleted.
    pub fn new(tree: &Tree, id: NodeId) -> Option<Self> {
        let parent = tree.parent(id)?;
        let item = tree.item(id);
        Some(Target {
            dir: PathBuf::from(name_to_os(&tree.path(parent)).into_owned()),
            dir_id: FileId {
                dev: tree.dir(parent)?.dev,
                ino: tree.item(parent).ino,
            },
            name: item.name.to_vec(),
            kind: item.kind,
            ino: item.ino,
        })
    }
}

#[derive(Debug)]
pub enum Reason {
    /// Something else has the same name now.
    Changed,
    /// The scan could not read it, so there is nothing to compare it with.
    NotScanned,
    /// Another filesystem, a btrfs subvolume or a bind mount.
    Mounted,
    /// A directory went somewhere else in the middle of it.
    Moved,
    Io(io::Error),
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Reason::Changed => f.write_str("Changed since the scan"),
            Reason::NotScanned => f.write_str("Could not be read by the scan"),
            Reason::Mounted => f.write_str("On another filesystem or mounted"),
            Reason::Moved => f.write_str("Moved while it was being deleted"),
            Reason::Io(err) => f.write_str(&reason(err)),
        }
    }
}

impl From<io::Error> for Reason {
    fn from(err: io::Error) -> Self {
        Reason::Io(err)
    }
}

#[derive(Debug)]
pub struct Failure {
    /// Relative to the directory of the target.
    pub path: Vec<u8>,
    pub reason: Reason,
}

#[derive(Debug, Default)]
pub struct Outcome {
    /// Items that are gone, including the target itself.
    pub removed: u64,
    /// The first failures. `failed` counts all of them.
    pub failures: Vec<Failure>,
    pub failed: u64,
    /// The target and everything inside is gone.
    pub complete: bool,
}

/// What `delete` is doing right now.
pub struct Step<'a> {
    pub removed: u64,
    frames: &'a [Frame],
    target: &'a Target,
}

impl Step<'_> {
    /// The directory being emptied, relative to the directory of the target.
    pub fn path(&self) -> Vec<u8> {
        path(self.target, self.frames, None)
    }
}

/// A directory that is being emptied.
struct Frame {
    /// `None` while more than `OPEN` directories further down are open.
    dir: Option<Dir>,
    id: FileId,
    name: Vec<u8>,
    entries: Entries,
    /// Something inside is still there, so the directory has to stay.
    keep: bool,
}

/// Deletes `target` and everything inside, including what the scan did not see. `observe`
/// runs after every item and can stop it.
pub fn delete(target: &Target, observe: impl FnMut(Step<'_>) -> ControlFlow<()>) -> Outcome {
    let mut walk = Walk {
        target,
        observe,
        outcome: Outcome::default(),
        frames: Vec::new(),
        buffer: DirBuffer::default(),
    };
    if let Err(reason) = walk.run() {
        walk.fail(None, reason);
    }
    walk.outcome
}

struct Walk<'a, F> {
    target: &'a Target,
    observe: F,
    outcome: Outcome,
    /// From the target down to the directory that is being emptied.
    frames: Vec<Frame>,
    buffer: DirBuffer,
}

impl<F: FnMut(Step<'_>) -> ControlFlow<()>> Walk<'_, F> {
    /// An error means that it cannot go on, or did not even start.
    fn run(&mut self) -> Result<(), Reason> {
        let target = self.target;
        let name = target.name.as_slice();
        if target.ino == 0 || target.dir_id.ino == 0 {
            return Err(Reason::NotScanned);
        }
        let outside = Dir::open(&target.dir)?;
        if outside.id()? != target.dir_id {
            return Err(Reason::Changed);
        }
        let meta = outside.stat(name)?;
        if meta.kind != target.kind || meta.ino != target.ino {
            return Err(Reason::Changed);
        }
        if target.kind != Kind::Dir {
            outside.unlink(name)?;
            self.outcome.removed += 1;
            self.outcome.complete = true;
            return Ok(());
        }

        match self.enter(&outside, name)? {
            // It may have been replaced since the check above.
            Some(frame) if frame.id.ino != target.ino => return Err(Reason::Changed),
            Some(frame) => self.frames.push(frame),
            None => {
                self.outcome.removed += 1;
                self.outcome.complete = true;
            }
        }
        let mut name = Vec::new();
        while let Some(frame) = self.frames.last_mut() {
            match frame.entries.next_into(&mut name) {
                Some(is_dir) => self.entry(&name, is_dir),
                None => self.leave(&outside)?,
            }
            let step = Step {
                removed: self.outcome.removed,
                frames: &self.frames,
                target,
            };
            if (self.observe)(step).is_break() {
                break;
            }
        }
        Ok(())
    }

    /// Deletes one entry of the current directory, or starts to empty it.
    fn entry(&mut self, name: &[u8], is_dir: Option<bool>) {
        // Borrowed separately from the rest of `self`, and put back below.
        let Some(dir) = self.frames.last_mut().and_then(|frame| frame.dir.take()) else {
            return;
        };
        let result = self.remove(&dir, name, is_dir);
        if let Some(frame) = self.frames.last_mut() {
            frame.dir = Some(dir);
        }
        match result {
            Ok(Some(frame)) => {
                self.frames.push(frame);
                if let Some(at) = self.frames.len().checked_sub(OPEN + 1) {
                    self.frames[at].dir = None;
                }
            }
            Ok(None) => self.outcome.removed += 1,
            // Somebody else was faster.
            Err(Reason::Io(err)) if err.kind() == io::ErrorKind::NotFound => {}
            Err(reason) => self.fail(Some(name), reason),
        }
    }

    /// Returns a directory that has to be emptied first, or `None` if the entry is gone.
    fn remove(
        &mut self,
        dir: &Dir,
        name: &[u8],
        is_dir: Option<bool>,
    ) -> Result<Option<Frame>, Reason> {
        let is_dir = match is_dir {
            Some(is_dir) => is_dir,
            None => dir.stat(name)?.kind == Kind::Dir,
        };
        if is_dir {
            return self.enter(dir, name);
        }
        dir.unlink(name)?;
        Ok(None)
    }

    /// Opens a directory to empty it. Returns `None` if it is gone already.
    fn enter(&mut self, parent: &Dir, name: &[u8]) -> Result<Option<Frame>, Reason> {
        let dir = match parent.open_child(name) {
            Ok(dir) => dir,
            // An empty directory can be deleted even if nobody may look inside.
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
                return match parent.rmdir(name) {
                    Ok(()) => Ok(None),
                    Err(_) => Err(err.into()),
                };
            }
            Err(err) => return Err(err.into()),
        };
        let id = dir.id()?;
        if id.dev != self.target.dir_id.dev || dir.is_mount(parent)? {
            return Err(Reason::Mounted);
        }
        let entries = dir.entries(&mut self.buffer)?;
        Ok(Some(Frame {
            dir: Some(dir),
            id,
            name: name.to_vec(),
            entries,
            keep: false,
        }))
    }

    /// Deletes the current directory, which has no entries left, and goes back up.
    fn leave(&mut self, outside: &Dir) -> Result<(), Reason> {
        let Some(done) = self.frames.pop() else {
            return Ok(());
        };
        let parent = match self.frames.last_mut() {
            Some(up) => {
                if up.dir.is_none() {
                    let dir = done.dir.as_ref().ok_or(Reason::Moved)?.open_parent()?;
                    if dir.id()? != up.id {
                        return Err(Reason::Moved);
                    }
                    up.dir = Some(dir);
                }
                up.keep |= done.keep;
                up.dir.as_ref().ok_or(Reason::Moved)?
            }
            None => outside,
        };
        if done.keep {
            return Ok(());
        }
        match parent.rmdir(&done.name) {
            Ok(()) => self.outcome.removed += 1,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => {
                self.fail(Some(&done.name), err.into());
                return Ok(());
            }
        }
        self.outcome.complete = self.frames.is_empty();
        Ok(())
    }

    /// Records that `name` in the current directory is still there. `None` stands for
    /// the current directory itself.
    fn fail(&mut self, name: Option<&[u8]>, reason: Reason) {
        self.outcome.failed += 1;
        if self.outcome.failures.len() < MAX_FAILURES {
            // Without a directory to be in, the only item is the target.
            let name = name.filter(|_| !self.frames.is_empty());
            let path = path(self.target, &self.frames, name);
            self.outcome.failures.push(Failure { path, reason });
        }
        if let Some(frame) = self.frames.last_mut() {
            frame.keep = true;
        }
    }
}

fn path(target: &Target, frames: &[Frame], name: Option<&[u8]>) -> Vec<u8> {
    let inside = frames.iter().skip(1).map(|frame| frame.name.as_slice());
    let mut path = target.name.clone();
    for part in inside.chain(name) {
        path.push(b'/');
        path.extend_from_slice(part);
    }
    path
}

/// Sent by a deletion that runs in the background.
#[derive(Debug)]
pub enum Update {
    Progress {
        removed: u64,
        path: Vec<u8>,
    },
    /// Always the last one.
    Done(Outcome),
}

/// A deletion in the background. Dropping it stops it after the current item.
pub struct Deletion {
    pub updates: Receiver<Update>,
    stop: Arc<AtomicBool>,
}

impl Deletion {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for Deletion {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Deletes `target` on another thread.
pub fn start(target: Target) -> io::Result<Deletion> {
    let (tx, updates) = bounded(1);
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = Arc::clone(&stop);
    thread::Builder::new()
        .name("rncdu-delete".to_owned())
        .spawn(move || {
            let mut reported = Instant::now();
            let outcome = delete(&target, |step| {
                if stopped.load(Ordering::Relaxed) {
                    return ControlFlow::Break(());
                }
                if reported.elapsed() >= REPORT {
                    reported = Instant::now();
                    // If the last report was not read yet, this one is not needed.
                    let _ = tx.try_send(Update::Progress {
                        removed: step.removed,
                        path: step.path(),
                    });
                }
                ControlFlow::Continue(())
            });
            // Fails if the program is about to end anyway.
            let _ = tx.send(Update::Done(outcome));
        })?;
    Ok(Deletion { updates, stop })
}
