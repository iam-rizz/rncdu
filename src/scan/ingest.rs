use super::{Batch, Ticket};
use crate::tree::{NodeId, Tree, TreeError};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

/// Applies batches to a tree, matching tickets to directories.
pub struct Ingest {
    open: HashMap<Ticket, NodeId, BuildHasherDefault<TicketHasher>>,
    /// The directory of the last part.
    dir: NodeId,
}

/// Tickets are numbers that this program has handed out in order, so spreading them out
/// is enough.
#[derive(Default)]
struct TicketHasher(u64);

impl Hasher for TicketHasher {
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.write_u64(byte.into());
        }
    }

    fn write_u64(&mut self, n: u64) {
        let product = (self.0 ^ n).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        self.0 = product ^ (product >> 32);
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

impl Ingest {
    /// `dir` is the directory that is scanned. Nothing in it may be found again.
    pub fn new(dir: NodeId) -> Self {
        Ingest {
            open: HashMap::from_iter([(Ticket::ROOT, dir)]),
            dir,
        }
    }

    /// Returns the directory that was read last.
    pub fn apply(&mut self, tree: &mut Tree, batch: &Batch) -> Result<NodeId, TreeError> {
        let (mut entry_start, mut name_start) = (0, 0);
        for part in &batch.parts {
            let entries = &batch.entries[entry_start..part.entries_end];
            entry_start = part.entries_end;
            let known = if part.last {
                self.open.remove(&part.dir)
            } else {
                self.open.get(&part.dir).copied()
            };
            let Some(dir) = known else {
                debug_assert!(false, "contents of an unknown directory");
                name_start = entries.last().map_or(name_start, |entry| entry.name_end);
                continue;
            };
            let mut additions = tree.add_to(dir);
            for entry in entries {
                let name = &batch.names[name_start..entry.name_end];
                name_start = entry.name_end;
                let id = additions.add(name, &entry.meta)?;
                if let Some(ticket) = entry.ticket {
                    self.open.insert(ticket, id);
                }
            }
            drop(additions);
            if let Some(err) = &part.error {
                tree.mark_error(dir, err.raw_os_error());
            }
            self.dir = dir;
        }
        Ok(self.dir)
    }
}
