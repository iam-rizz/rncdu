use super::{Listing, Ticket};
use crate::tree::{NodeId, Tree, TreeError};
use std::collections::HashMap;

/// Applies listings to a tree, matching tickets to directories.
pub struct Ingest {
    open: HashMap<Ticket, NodeId>,
}

impl Ingest {
    /// `dir` is the directory that is scanned. Nothing in it may be found again.
    pub fn new(dir: NodeId) -> Self {
        Ingest {
            open: HashMap::from([(Ticket::ROOT, dir)]),
        }
    }

    /// Returns the directory that the listing belongs to.
    pub fn apply(&mut self, tree: &mut Tree, listing: &Listing) -> Result<NodeId, TreeError> {
        let Some(&dir) = self.open.get(&listing.dir) else {
            debug_assert!(false, "listing for an unknown directory");
            return Ok(tree.root());
        };
        let mut start = 0;
        for entry in &listing.entries {
            let name = &listing.names[start..entry.name_end];
            start = entry.name_end;
            let id = tree.add(dir, name, &entry.meta)?;
            if let Some(ticket) = entry.ticket {
                self.open.insert(ticket, id);
            }
        }
        if let Some(err) = &listing.error {
            tree.mark_error(dir, err.raw_os_error());
        }
        if listing.last {
            self.open.remove(&listing.dir);
        }
        Ok(dir)
    }
}
