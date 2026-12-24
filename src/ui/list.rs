//! The rows of one directory: order, filter, cursor and scrolling.

use crate::tree::{Item, Moved, NodeId, Tree};
use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    /// Largest first.
    Size,
    Name,
    /// Most items first.
    Items,
    /// Newest first.
    Modified,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SizeKind {
    Disk,
    Apparent,
}

impl SizeKind {
    pub fn of(self, item: &Item<'_>) -> u64 {
        match self {
            SizeKind::Disk => item.disk,
            SizeKind::Apparent => item.apparent,
        }
    }
}

/// Where the cursor was in a directory.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    pub selected: NodeId,
    /// Distance from the first visible row.
    pub row: usize,
}

pub struct List {
    dir: NodeId,
    rows: Vec<NodeId>,
    total: usize,
    largest: u64,
    sort: SortKey,
    reversed: bool,
    size: SizeKind,
    filter: String,
    cursor: usize,
    /// Until the user moves the cursor, it stays on the first row. After that it
    /// stays on its item, wherever that goes.
    follow: Option<NodeId>,
    /// The name of the item to follow, until a new scan has found it.
    lost: Option<Vec<u8>>,
    offset: usize,
    height: usize,
}

impl List {
    pub fn new(dir: NodeId, size: SizeKind) -> Self {
        List {
            dir,
            rows: Vec::new(),
            total: 0,
            largest: 0,
            sort: SortKey::Size,
            reversed: false,
            size,
            filter: String::new(),
            cursor: 0,
            follow: None,
            lost: None,
            offset: 0,
            height: 0,
        }
    }

    pub fn dir(&self) -> NodeId {
        self.dir
    }

    pub fn rows(&self) -> &[NodeId] {
        &self.rows
    }

    /// Number of items in the directory, including those the filter hides.
    pub fn total(&self) -> usize {
        self.total
    }

    /// Size of the largest item in the directory, which gets the longest bar.
    pub fn largest(&self) -> u64 {
        self.largest
    }

    pub fn sort(&self) -> SortKey {
        self.sort
    }

    pub fn is_reversed(&self) -> bool {
        self.reversed
    }

    pub fn size(&self) -> SizeKind {
        self.size
    }

    pub fn filter(&self) -> &str {
        &self.filter
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Index of the first visible row.
    pub fn offset(&self) -> usize {
        self.offset
    }

    pub fn selected(&self) -> Option<NodeId> {
        self.rows.get(self.cursor).copied()
    }

    /// What `open` needs to come back to the current view.
    pub fn place(&self) -> Option<Place> {
        Some(Place {
            selected: self.selected()?,
            row: self.cursor - self.offset,
        })
    }

    /// Whether the user has moved the cursor.
    pub fn is_placed(&self) -> bool {
        self.follow.is_some()
    }

    /// Shows another directory. Call `refresh` afterwards.
    pub fn open(&mut self, dir: NodeId, place: Option<Place>) {
        self.dir = dir;
        self.rows.clear();
        self.filter.clear();
        // `refresh` keeps the distance between these two when it finds the item.
        self.cursor = place.map_or(0, |place| place.row);
        self.offset = 0;
        self.follow = place.map(|place| place.selected);
        self.lost = None;
    }

    /// Call before the directory is scanned again: its items come back as new ones.
    pub fn expect_rescan(&mut self, tree: &Tree) {
        if let Some(id) = self.follow.take() {
            self.lost = Some(tree.item(id).name.to_vec());
        }
    }

    /// Call before `id` is removed. If it is selected, the next item takes over.
    pub fn forget(&mut self, id: NodeId) {
        if self.selected() == Some(id) {
            let next = self.rows.get(self.cursor + 1);
            let before = self.cursor.checked_sub(1).and_then(|at| self.rows.get(at));
            self.follow = next.or(before).copied();
        }
    }

    /// Call after the tree was compacted, and `refresh` after that.
    pub fn relocate(&mut self, moved: &Moved, root: NodeId) {
        self.dir = moved.get(self.dir).unwrap_or(root);
        self.follow = self.follow.and_then(|id| moved.get(id));
        self.rows.clear();
    }

    /// Selects an order, or reverses it if it is active already. Call `refresh`
    /// afterwards.
    pub fn sort_by(&mut self, key: SortKey) {
        self.reversed = self.sort == key && !self.reversed;
        self.sort = key;
    }

    /// Switches between disk usage and apparent size. Call `refresh` afterwards.
    pub fn toggle_size(&mut self) {
        self.size = match self.size {
            SizeKind::Disk => SizeKind::Apparent,
            SizeKind::Apparent => SizeKind::Disk,
        };
    }

    /// Only shows items whose name contains `filter`. Call `refresh` afterwards.
    pub fn set_filter(&mut self, filter: &str) {
        filter.clone_into(&mut self.filter);
    }

    /// Reads the directory from the tree again.
    pub fn refresh(&mut self, tree: &Tree) {
        let filter = self.filter.to_lowercase();
        let mut rows = Vec::with_capacity(self.total);
        self.total = 0;
        self.largest = 0;
        for id in tree.children(self.dir) {
            let item = tree.item(id);
            self.total += 1;
            self.largest = self.largest.max(self.size.of(&item));
            if self.lost.as_deref() == Some(item.name) {
                self.follow = Some(id);
                self.lost = None;
            }
            if filter.is_empty() || matches(item.name, &filter) {
                rows.push((self.key(tree, id, &item), item.name, id));
            }
        }

        rows.sort_unstable_by(|(key_a, a, _), (key_b, b, _)| {
            let order = match self.sort {
                SortKey::Name => compare_names(a, b),
                _ => key_b.cmp(key_a),
            };
            let order = if self.reversed {
                order.reverse()
            } else {
                order
            };
            order.then_with(|| compare_names(a, b))
        });
        self.rows.clear();
        self.rows.extend(rows.into_iter().map(|(_, _, id)| id));

        let before = self.cursor;
        self.cursor = self
            .follow
            .and_then(|id| self.rows.iter().position(|&row| row == id))
            .unwrap_or(0);
        self.offset = (self.offset + self.cursor).saturating_sub(before);
        self.keep_in_view();
    }

    /// Sort key for numeric orders. An unknown time sorts below every known one.
    fn key(&self, tree: &Tree, id: NodeId, item: &Item<'_>) -> u64 {
        match self.sort {
            SortKey::Name => 0,
            SortKey::Size => self.size.of(item),
            SortKey::Items => tree.dir(id).map_or(0, |dir| dir.items),
            // Flipping the sign bit keeps the order of signed numbers.
            SortKey::Modified => item.mtime.map_or(0, |time| (time as u64) ^ (1 << 63)),
        }
    }

    /// Tells the list how many rows are visible.
    pub fn set_height(&mut self, height: usize) {
        self.height = height;
        self.keep_in_view();
    }

    pub fn height(&self) -> usize {
        self.height
    }

    pub fn move_by(&mut self, rows: isize) {
        self.select(self.cursor.saturating_add_signed(rows));
    }

    /// Moves the cursor to a row. Does nothing if there is no such row.
    pub fn move_to(&mut self, row: usize) {
        if row < self.rows.len() {
            self.select(row);
        }
    }

    /// Moves the view. The cursor only comes along when it would leave the view.
    pub fn scroll(&mut self, rows: isize) {
        self.offset = self
            .offset
            .saturating_add_signed(rows)
            .min(self.last_offset());
        let last = (self.offset + self.height.max(1) - 1).max(self.offset);
        let row = self.cursor.clamp(self.offset, last);
        if row != self.cursor {
            self.select(row);
        }
    }

    fn select(&mut self, row: usize) {
        self.cursor = row.min(self.rows.len().saturating_sub(1));
        self.follow = self.selected();
        self.lost = None;
        self.keep_in_view();
    }

    fn last_offset(&self) -> usize {
        self.rows.len().saturating_sub(self.height)
    }

    fn keep_in_view(&mut self) {
        let lowest = (self.cursor + 1).saturating_sub(self.height);
        self.offset = self
            .offset
            .min(self.last_offset())
            .clamp(lowest.min(self.cursor), self.cursor);
    }
}

/// `filter` must be lowercase.
fn matches(name: &[u8], filter: &str) -> bool {
    String::from_utf8_lossy(name)
        .to_lowercase()
        .contains(filter)
}

/// Without regard to the case of ASCII letters.
fn compare_names(a: &[u8], b: &[u8]) -> Ordering {
    // Names in large directories often start alike. Skipping that part in blocks is a
    // lot faster than folding the case of every byte.
    const BLOCK: usize = 8;
    let (blocks_a, blocks_b) = (a.as_chunks::<BLOCK>().0, b.as_chunks::<BLOCK>().0);
    let alike = blocks_a
        .iter()
        .zip(blocks_b)
        .take_while(|(a, b)| a == b)
        .count()
        * BLOCK;
    let folded = a[alike..]
        .iter()
        .map(u8::to_ascii_lowercase)
        .cmp(b[alike..].iter().map(u8::to_ascii_lowercase));
    folded.then_with(|| a.cmp(b))
}
