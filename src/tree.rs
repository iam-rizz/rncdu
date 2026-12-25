//! In-memory directory tree. Knows nothing about the filesystem.

use std::collections::HashMap;
use std::fmt;

const NONE: u32 = u32::MAX;
const UNKNOWN_MTIME: i64 = i64::MIN;

/// Above this many links, a link set keeps an index of the directories it covers.
/// Without it, adding the n-th link would cost O(n), which hurts on inodes with
/// tens of thousands of links.
const LINK_INDEX_THRESHOLD: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NodeId(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Dir,
    File,
    /// Symlink, socket, pipe, device or junction.
    Other,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flags(u8);

impl Flags {
    pub const READ_ERROR: Flags = Flags(1);
    /// Something below this directory could not be read.
    pub const SUB_ERROR: Flags = Flags(1 << 1);
    /// Matched an exclude pattern.
    pub const EXCLUDED: Flags = Flags(1 << 2);
    pub const OTHER_FS: Flags = Flags(1 << 3);
    pub const KERNFS: Flags = Flags(1 << 4);
    pub const HARDLINK: Flags = Flags(1 << 5);
    /// No longer part of the tree. Never visible from outside.
    const REMOVED: Flags = Flags(1 << 6);

    pub fn contains(self, other: Flags) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn insert(&mut self, other: Flags) {
        self.0 |= other.0;
    }

    /// Removes flags. Returns whether they were set.
    fn take(&mut self, other: Flags) -> bool {
        let found = self.contains(other);
        self.0 &= !other.0;
        found
    }

    /// Whether the size of an item with these flags may be too small.
    fn is_incomplete(self) -> bool {
        self.0 & (Self::READ_ERROR.0 | Self::SUB_ERROR.0) != 0
    }

    /// Visible in the list, but not part of any total.
    pub fn is_uncounted(self) -> bool {
        self.0 & (Self::EXCLUDED.0 | Self::OTHER_FS.0 | Self::KERNFS.0) != 0
    }
}

/// Everything known about an item before it joins the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Meta {
    pub kind: Kind,
    pub flags: Flags,
    pub disk: u64,
    pub apparent: u64,
    /// Seconds since the Unix epoch, UTC.
    pub mtime: Option<i64>,
    /// 0 when the platform has no stable identity.
    pub ino: u64,
    /// Only stored for directories. Other items share the device of their parent.
    pub dev: u64,
    pub nlink: u32,
}

impl Meta {
    pub fn new(kind: Kind) -> Self {
        Meta {
            kind,
            flags: Flags::default(),
            disk: 0,
            apparent: 0,
            mtime: None,
            ino: 0,
            dev: 0,
            nlink: 1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeError {
    Full,
    NameTooLong,
}

impl fmt::Display for TreeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            TreeError::Full => "too many items to keep in memory (limit is about 4 billion)",
            TreeError::NameTooLong => "a file name is longer than 65535 bytes",
        })
    }
}

impl std::error::Error for TreeError {}

struct Node {
    disk: u64,
    apparent: u64,
    mtime: i64,
    ino: u64,
    parent: u32,
    first_child: u32,
    next_sibling: u32,
    name_off: u32,
    dir: u32,
    name_len: u16,
    kind: Kind,
    flags: Flags,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirData {
    /// Size of the directory entry itself, without its contents.
    pub own_disk: u64,
    pub own_apparent: u64,
    /// Counted items below this directory, at any depth.
    pub items: u64,
    pub dev: u64,
}

/// Read-only view of one item. For directories the sizes include all contents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Item<'a> {
    pub name: &'a [u8],
    pub kind: Kind,
    pub flags: Flags,
    pub disk: u64,
    pub apparent: u64,
    pub mtime: Option<i64>,
    pub ino: u64,
}

struct LinkSet {
    nlink: u32,
    /// Sizes of the first link seen. Later links reuse them so that totals stay
    /// consistent even if the file grows during the scan.
    disk: u64,
    apparent: u64,
    links: Links,
}

enum Links {
    /// The links themselves.
    Few(Vec<u32>),
    /// Every directory that contains a link, at any depth. Counts the links directly
    /// inside it plus the subdirectories that are listed here as well.
    Many(HashMap<u32, u32>),
}

/// Where the items of a tree went when it was compacted.
pub struct Moved(Vec<u32>);

impl Moved {
    /// `None` if the item had been removed.
    pub fn get(&self, id: NodeId) -> Option<NodeId> {
        let new = self.0.get(id.0 as usize).copied()?;
        (new != NONE).then_some(NodeId(new))
    }
}

/// Items on their way into one directory.
pub struct Additions<'a> {
    tree: &'a mut Tree,
    parent: u32,
    /// Not part of any total yet.
    items: u64,
    disk: u64,
    apparent: u64,
}

impl Additions<'_> {
    pub fn add(&mut self, name: &[u8], meta: &Meta) -> Result<NodeId, TreeError> {
        let mut meta = *meta;
        // `mark_error` puts it back, and is the only one to do that.
        let failed = meta.flags.take(Flags::READ_ERROR);
        if meta.flags.is_uncounted() {
            meta.disk = 0;
            meta.apparent = 0;
            meta.nlink = 1;
        }
        let linked = meta.kind != Kind::Dir && meta.nlink > 1 && meta.ino != 0;
        if linked {
            meta.flags.insert(Flags::HARDLINK);
        }

        let tree = &mut *self.tree;
        let id = tree.push_node(self.parent, name, &meta)?;
        tree.nodes[id.0 as usize].next_sibling = tree.nodes[self.parent as usize].first_child;
        tree.nodes[self.parent as usize].first_child = id.0;

        if meta.flags.is_uncounted() {
            return Ok(id);
        }
        self.items += 1;
        if linked {
            tree.count_link(id.0, self.parent, &meta);
        } else {
            self.disk = self.disk.saturating_add(meta.disk);
            self.apparent = self.apparent.saturating_add(meta.apparent);
        }
        if failed {
            tree.mark_error(id, None);
        }
        Ok(id)
    }
}

impl Drop for Additions<'_> {
    fn drop(&mut self) {
        if self.items > 0 {
            self.tree.count_items(self.parent, self.items);
            self.tree.grow(self.parent, NONE, self.disk, self.apparent);
        }
    }
}

pub struct Tree {
    nodes: Vec<Node>,
    dirs: Vec<DirData>,
    names: Vec<u8>,
    links: HashMap<(u64, u64), LinkSet>,
    errors: HashMap<u32, i32>,
    error_count: u64,
    /// Removed items that still take up memory.
    removed: usize,
}

impl Tree {
    /// `name` is the full path of the scanned directory.
    pub fn new(name: &[u8], meta: &Meta) -> Result<Self, TreeError> {
        let mut tree = Tree {
            nodes: Vec::new(),
            dirs: Vec::new(),
            names: Vec::new(),
            links: HashMap::new(),
            errors: HashMap::new(),
            error_count: 0,
            removed: 0,
        };
        let mut meta = Meta {
            kind: Kind::Dir,
            ..*meta
        };
        let failed = meta.flags.take(Flags::READ_ERROR);
        let root = tree.push_node(NONE, name, &meta)?;
        if failed {
            tree.mark_error(root, None);
        }
        Ok(tree)
    }

    pub fn root(&self) -> NodeId {
        NodeId(0)
    }

    /// Number of items in the tree, including the root and uncounted items.
    pub fn len(&self) -> usize {
        self.nodes.len() - self.removed
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Items that could not be read.
    pub fn error_count(&self) -> u64 {
        self.error_count
    }

    /// Adds an item to `parent`, which must be a directory, and updates the totals
    /// of every directory above it.
    pub fn add(&mut self, parent: NodeId, name: &[u8], meta: &Meta) -> Result<NodeId, TreeError> {
        self.add_to(parent).add(name, meta)
    }

    /// Adds several items to the same directory. That is faster than one by one, because
    /// the totals of the directories above change only once, when the result is dropped.
    pub fn add_to(&mut self, parent: NodeId) -> Additions<'_> {
        Additions {
            tree: self,
            parent: parent.0,
            items: 0,
            disk: 0,
            apparent: 0,
        }
    }

    /// Flags `id` as unreadable and every directory above it as incomplete.
    /// `code` is the raw OS error, when there is one.
    pub fn mark_error(&mut self, id: NodeId, code: Option<i32>) {
        let flags = &mut self.nodes[id.0 as usize].flags;
        if !flags.contains(Flags::READ_ERROR) {
            flags.insert(Flags::READ_ERROR);
            self.error_count += 1;
        }
        if let Some(code) = code {
            self.errors.insert(id.0, code);
        }
        let mut cur = self.nodes[id.0 as usize].parent;
        while cur != NONE {
            let node = &mut self.nodes[cur as usize];
            if node.flags.contains(Flags::SUB_ERROR) {
                break;
            }
            node.flags.insert(Flags::SUB_ERROR);
            cur = node.parent;
        }
    }

    /// Takes an item out of the tree, with everything inside. The root always stays.
    pub fn remove(&mut self, id: NodeId) {
        let node = &self.nodes[id.0 as usize];
        let (parent, next) = (node.parent, node.next_sibling);
        if parent == NONE {
            return;
        }
        let first = self.nodes[parent as usize].first_child;
        if first == id.0 {
            self.nodes[parent as usize].first_child = next;
        } else {
            let mut before = first;
            while self.nodes[before as usize].next_sibling != id.0 {
                before = self.nodes[before as usize].next_sibling;
            }
            self.nodes[before as usize].next_sibling = next;
        }
        self.discard(id.0);
        self.recheck_errors(parent);
    }

    /// Removes the contents of a directory and replaces what is known about the
    /// directory itself, except for its name.
    pub fn clear(&mut self, dir: NodeId, meta: &Meta) {
        let mut child = self.nodes[dir.0 as usize].first_child;
        self.nodes[dir.0 as usize].first_child = NONE;
        while child != NONE {
            let next = self.nodes[child as usize].next_sibling;
            self.discard(child);
            child = next;
        }

        let index = self.nodes[dir.0 as usize].dir as usize;
        let old = self.dirs[index];
        self.shrink(dir.0, NONE, old.own_disk, old.own_apparent);
        self.grow(dir.0, NONE, meta.disk, meta.apparent);
        self.dirs[index] = DirData {
            own_disk: meta.disk,
            own_apparent: meta.apparent,
            items: old.items,
            dev: meta.dev,
        };

        self.forget_error(dir.0);
        let node = &mut self.nodes[dir.0 as usize];
        node.flags = Flags::default();
        node.mtime = meta.mtime.unwrap_or(UNKNOWN_MTIME);
        node.ino = meta.ino;
        self.recheck_errors(self.nodes[dir.0 as usize].parent);
    }

    /// The path of the directory above the root, if there is one.
    pub fn path_above(&self) -> Option<&[u8]> {
        let name = self.item(self.root()).name;
        let end = name.iter().rposition(|&byte| byte == b'/')?;
        // The slash belongs to the path if there is nothing else.
        (name.len() > 1).then(|| &name[..end.max(1)])
    }

    /// Makes the directory above the root the new root. So far, the old root is the only
    /// item in there. Returns the new id of the old root, or `None` if there is nothing
    /// above it. All other ids stay the same.
    pub fn add_above(&mut self, meta: &Meta) -> Result<Option<NodeId>, TreeError> {
        let root = self.root();
        let Some(above) = self.path_above() else {
            return Ok(None);
        };
        let len = above.len() as u16;
        let old = self.item(root);
        let name = old.name[len.into()..].strip_prefix(b"/");
        let name = name.unwrap_or(&old.name[len.into()..]).to_vec();
        let data = self.dirs[0];
        let copy = Meta {
            kind: Kind::Dir,
            flags: old.flags,
            disk: old.disk,
            apparent: old.apparent,
            mtime: old.mtime,
            ino: old.ino,
            dev: data.dev,
            nlink: 1,
        };

        // The root stays in the first place, so its contents move to a new node. The old
        // name starts with the new one.
        let id = self.push_node(root.0, &name, &copy)?;
        let index = self.nodes[id.0 as usize].dir as usize;
        self.dirs[index] = data;
        let mut child = self.nodes[0].first_child;
        self.nodes[id.0 as usize].first_child = child;
        while child != NONE {
            self.nodes[child as usize].parent = id.0;
            child = self.nodes[child as usize].next_sibling;
        }
        if let Some(code) = self.errors.remove(&root.0) {
            self.errors.insert(id.0, code);
        }
        for set in self.links.values_mut() {
            if let Links::Many(dirs) = &mut set.links
                && let Some(count) = dirs.remove(&root.0)
            {
                dirs.insert(id.0, count);
                dirs.insert(root.0, 1);
            }
        }

        let node = &mut self.nodes[0];
        node.name_len = len;
        node.first_child = id.0;
        node.mtime = meta.mtime.unwrap_or(UNKNOWN_MTIME);
        node.ino = meta.ino;
        node.disk = node.disk.saturating_add(meta.disk);
        node.apparent = node.apparent.saturating_add(meta.apparent);
        let incomplete = node.flags.is_incomplete();
        node.flags = Flags::default();
        if incomplete {
            node.flags.insert(Flags::SUB_ERROR);
        }
        self.dirs[0] = DirData {
            own_disk: meta.disk,
            own_apparent: meta.apparent,
            items: data.items.saturating_add(1),
            dev: meta.dev,
        };
        Ok(Some(id))
    }

    /// Whether removed items use more memory than the ones that are left.
    pub fn is_sparse(&self) -> bool {
        self.removed > self.len()
    }

    /// Frees the memory of removed items. All other items get a new `NodeId`.
    pub fn compact(&mut self) -> Moved {
        // Items only ever move towards the start, so this works in place.
        let mut moved = vec![NONE; self.nodes.len()];
        let (mut nodes, mut dirs, mut names) = (0, 0, 0);
        for (old, new) in moved.iter_mut().enumerate() {
            if self.nodes[old].flags.contains(Flags::REMOVED) {
                continue;
            }
            // Smaller than `old`, which is a valid index.
            *new = nodes as u32;
            self.nodes.swap(nodes, old);
            let node = &mut self.nodes[nodes];
            let start = node.name_off as usize;
            let len = usize::from(node.name_len);
            self.names.copy_within(start..start + len, names);
            node.name_off = names as u32;
            names += len;
            if node.dir != NONE {
                self.dirs[dirs] = self.dirs[node.dir as usize];
                node.dir = dirs as u32;
                dirs += 1;
            }
            nodes += 1;
        }
        self.nodes.truncate(nodes);
        self.nodes.shrink_to_fit();
        self.dirs.truncate(dirs);
        self.dirs.shrink_to_fit();
        self.names.truncate(names);
        self.names.shrink_to_fit();
        self.removed = 0;

        let new = |old: u32| moved.get(old as usize).copied().unwrap_or(NONE);
        for node in &mut self.nodes {
            node.parent = new(node.parent);
            node.first_child = new(node.first_child);
            node.next_sibling = new(node.next_sibling);
        }
        for set in self.links.values_mut() {
            match &mut set.links {
                Links::Few(nodes) => nodes.iter_mut().for_each(|node| *node = new(*node)),
                Links::Many(dirs) => {
                    *dirs = dirs.iter().map(|(&dir, &n)| (new(dir), n)).collect();
                }
            }
        }
        self.errors = self.errors.iter().map(|(&id, &e)| (new(id), e)).collect();
        Moved(moved)
    }

    pub fn item(&self, id: NodeId) -> Item<'_> {
        let node = &self.nodes[id.0 as usize];
        let start = node.name_off as usize;
        Item {
            name: &self.names[start..start + usize::from(node.name_len)],
            kind: node.kind,
            flags: node.flags,
            disk: node.disk,
            apparent: node.apparent,
            mtime: (node.mtime != UNKNOWN_MTIME).then_some(node.mtime),
            ino: node.ino,
        }
    }

    pub fn dir(&self, id: NodeId) -> Option<&DirData> {
        self.dirs.get(self.nodes[id.0 as usize].dir as usize)
    }

    pub fn error_code(&self, id: NodeId) -> Option<i32> {
        self.errors.get(&id.0).copied()
    }

    /// Link count reported by the filesystem. 1 for anything that is not a hardlink.
    pub fn nlink(&self, id: NodeId) -> u32 {
        let node = &self.nodes[id.0 as usize];
        if !node.flags.contains(Flags::HARDLINK) {
            return 1;
        }
        let key = (self.dev_of(node.parent), node.ino);
        self.links.get(&key).map_or(1, |set| set.nlink)
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        let parent = self.nodes[id.0 as usize].parent;
        (parent != NONE).then_some(NodeId(parent))
    }

    /// The full path of an item, starting with the name of the root.
    pub fn path(&self, id: NodeId) -> Vec<u8> {
        let mut parts = vec![self.item(id).name];
        let mut cur = id;
        while let Some(parent) = self.parent(cur) {
            parts.push(self.item(parent).name);
            cur = parent;
        }
        let mut path = Vec::new();
        for part in parts.into_iter().rev() {
            if !path.is_empty() && !path.ends_with(b"/") {
                path.push(b'/');
            }
            path.extend_from_slice(part);
        }
        path
    }

    pub fn first_child(&self, id: NodeId) -> Option<NodeId> {
        let child = self.nodes[id.0 as usize].first_child;
        (child != NONE).then_some(NodeId(child))
    }

    pub fn next_sibling(&self, id: NodeId) -> Option<NodeId> {
        let next = self.nodes[id.0 as usize].next_sibling;
        (next != NONE).then_some(NodeId(next))
    }

    pub fn children(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(self.first_child(id), |&child| self.next_sibling(child))
    }

    fn push_node(&mut self, parent: u32, name: &[u8], meta: &Meta) -> Result<NodeId, TreeError> {
        let name_len = u16::try_from(name.len()).map_err(|_| TreeError::NameTooLong)?;
        let id = u32::try_from(self.nodes.len()).map_err(|_| TreeError::Full)?;
        let name_off = u32::try_from(self.names.len()).map_err(|_| TreeError::Full)?;
        if id == NONE {
            return Err(TreeError::Full);
        }
        let dir = if meta.kind == Kind::Dir {
            self.dirs.push(DirData {
                own_disk: meta.disk,
                own_apparent: meta.apparent,
                items: 0,
                dev: meta.dev,
            });
            // Never more directories than nodes, so this cannot truncate.
            (self.dirs.len() - 1) as u32
        } else {
            NONE
        };
        self.names.extend_from_slice(name);
        self.nodes.push(Node {
            disk: meta.disk,
            apparent: meta.apparent,
            mtime: meta.mtime.unwrap_or(UNKNOWN_MTIME),
            ino: meta.ino,
            parent,
            first_child: NONE,
            next_sibling: NONE,
            name_off,
            dir,
            name_len,
            kind: meta.kind,
            flags: meta.flags,
        });
        Ok(NodeId(id))
    }

    fn dev_of(&self, dir: u32) -> u64 {
        self.dir(NodeId(dir)).map_or(0, |d| d.dev)
    }

    fn count_items(&mut self, mut cur: u32, items: u64) {
        while cur != NONE {
            let node = &self.nodes[cur as usize];
            let data = &mut self.dirs[node.dir as usize];
            data.items = data.items.saturating_add(items);
            cur = node.parent;
        }
    }

    /// Adds sizes to the directories from `cur` upwards, stopping before `until`.
    fn grow(&mut self, mut cur: u32, until: u32, disk: u64, apparent: u64) {
        while cur != until {
            let node = &mut self.nodes[cur as usize];
            node.disk = node.disk.saturating_add(disk);
            node.apparent = node.apparent.saturating_add(apparent);
            cur = node.parent;
        }
    }

    /// The opposite of `grow`.
    fn shrink(&mut self, mut cur: u32, until: u32, disk: u64, apparent: u64) {
        while cur != until {
            let node = &mut self.nodes[cur as usize];
            node.disk = node.disk.saturating_sub(disk);
            node.apparent = node.apparent.saturating_sub(apparent);
            cur = node.parent;
        }
    }

    /// Takes an item that is no longer linked to its siblings out of all totals.
    /// Leaves `SUB_ERROR` in the directories above as it is.
    fn discard(&mut self, id: u32) {
        // Links first: what a directory has left after that belongs to it alone.
        let mut stack = vec![id];
        while let Some(cur) = stack.pop() {
            let mut child = self.nodes[cur as usize].first_child;
            while child != NONE {
                stack.push(child);
                child = self.nodes[child as usize].next_sibling;
            }
            if self.nodes[cur as usize].flags.contains(Flags::HARDLINK) {
                self.uncount_link(cur);
            }
            self.forget_error(cur);
            self.nodes[cur as usize].flags.insert(Flags::REMOVED);
            self.removed += 1;
        }

        let node = &self.nodes[id as usize];
        let (parent, flags) = (node.parent, node.flags);
        let (disk, apparent) = (node.disk, node.apparent);
        if flags.is_uncounted() {
            return;
        }
        if !flags.contains(Flags::HARDLINK) {
            self.shrink(parent, NONE, disk, apparent);
        }
        let items = 1 + self.dir(NodeId(id)).map_or(0, |dir| dir.items);
        let mut cur = parent;
        while cur != NONE {
            let node = &self.nodes[cur as usize];
            let data = &mut self.dirs[node.dir as usize];
            data.items = data.items.saturating_sub(items);
            cur = node.parent;
        }
    }

    fn forget_error(&mut self, id: u32) {
        if self.nodes[id as usize].flags.take(Flags::READ_ERROR) {
            self.error_count -= 1;
            self.errors.remove(&id);
        }
    }

    /// Clears `SUB_ERROR` from `dir` upwards where nothing inside is incomplete.
    fn recheck_errors(&mut self, mut dir: u32) {
        while dir != NONE && self.nodes[dir as usize].flags.contains(Flags::SUB_ERROR) {
            let mut children = self.children(NodeId(dir));
            if children.any(|child| self.item(child).flags.is_incomplete()) {
                return;
            }
            drop(children);
            let node = &mut self.nodes[dir as usize];
            node.flags.take(Flags::SUB_ERROR);
            dir = node.parent;
        }
    }

    /// Counts an inode once per directory: only the directories that do not
    /// contain another link to it grow.
    fn count_link(&mut self, id: u32, parent: u32, meta: &Meta) {
        let key = (self.dev_of(parent), meta.ino);
        let mut set = self.links.remove(&key).unwrap_or_else(|| LinkSet {
            nlink: meta.nlink,
            disk: meta.disk,
            apparent: meta.apparent,
            links: Links::Few(Vec::new()),
        });
        // The latest count is the right one, also after scanning a directory again.
        set.nlink = meta.nlink;

        let until = match &mut set.links {
            Links::Few(nodes) => {
                let until = self.uncovered_until(nodes, parent);
                nodes.push(id);
                if nodes.len() > LINK_INDEX_THRESHOLD {
                    let mut dirs = HashMap::new();
                    for &node in nodes.iter() {
                        self.cover(&mut dirs, self.nodes[node as usize].parent);
                    }
                    set.links = Links::Many(dirs);
                }
                until
            }
            Links::Many(dirs) => self.cover(dirs, parent),
        };
        self.grow(parent, until, set.disk, set.apparent);
        self.links.insert(key, set);
    }

    /// Only the directories without another link to the same inode shrink.
    fn uncount_link(&mut self, id: u32) {
        let node = &self.nodes[id as usize];
        let parent = node.parent;
        let key = (self.dev_of(parent), node.ino);
        let Some(mut set) = self.links.remove(&key) else {
            return;
        };
        let (until, is_last) = match &mut set.links {
            Links::Few(nodes) => {
                nodes.retain(|&node| node != id);
                (self.uncovered_until(nodes, parent), nodes.is_empty())
            }
            Links::Many(dirs) => (self.uncover(dirs, parent), dirs.is_empty()),
        };
        self.shrink(parent, until, set.disk, set.apparent);
        if !is_last {
            set.nlink = set.nlink.saturating_sub(1).max(1);
            self.links.insert(key, set);
        }
    }

    /// The first directory from `dir` upwards that contains one of `nodes`.
    fn uncovered_until(&self, nodes: &[u32], mut dir: u32) -> u32 {
        while dir != NONE && !nodes.iter().any(|&node| self.is_below(node, dir)) {
            dir = self.nodes[dir as usize].parent;
        }
        dir
    }

    /// Counts a link in `dir`. Returns the first directory from there upwards that
    /// contained one already.
    fn cover(&self, dirs: &mut HashMap<u32, u32>, mut dir: u32) -> u32 {
        while dir != NONE {
            let count = dirs.entry(dir).or_insert(0);
            *count += 1;
            if *count > 1 {
                break;
            }
            dir = self.nodes[dir as usize].parent;
        }
        dir
    }

    /// Undoes `cover`. Returns the first directory that still contains a link.
    fn uncover(&self, dirs: &mut HashMap<u32, u32>, mut dir: u32) -> u32 {
        while let Some(count) = dirs.get_mut(&dir) {
            *count -= 1;
            if *count > 0 {
                break;
            }
            dirs.remove(&dir);
            dir = self.nodes[dir as usize].parent;
        }
        dir
    }

    fn is_below(&self, node: u32, dir: u32) -> bool {
        let mut cur = self.nodes[node as usize].parent;
        while cur != NONE {
            if cur == dir {
                return true;
            }
            cur = self.nodes[cur as usize].parent;
        }
        false
    }
}
