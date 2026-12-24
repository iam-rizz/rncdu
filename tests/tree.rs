#![allow(clippy::unwrap_used, clippy::expect_used)]

use proptest::prelude::*;
use rncdu::tree::{Flags, Kind, Meta, NodeId, Tree, TreeError};
use std::collections::BTreeMap;

fn dir(size: u64) -> Meta {
    Meta {
        disk: size,
        apparent: size,
        dev: 1,
        ..Meta::new(Kind::Dir)
    }
}

fn file(disk: u64, apparent: u64) -> Meta {
    Meta {
        disk,
        apparent,
        ..Meta::new(Kind::File)
    }
}

fn link(ino: u64, size: u64) -> Meta {
    Meta {
        ino,
        nlink: 3,
        ..file(size, size)
    }
}

#[test]
fn totals_reach_every_ancestor() {
    let mut t = Tree::new(b"/root", &dir(10)).unwrap();
    let a = t.add(t.root(), b"a", &dir(10)).unwrap();
    let b = t.add(a, b"b", &dir(10)).unwrap();
    t.add(b, b"f", &file(100, 70)).unwrap();

    assert_eq!(t.item(b).disk, 110);
    assert_eq!(t.item(a).disk, 120);
    assert_eq!(t.item(t.root()).disk, 130);
    assert_eq!(t.item(t.root()).apparent, 100);
    assert_eq!(t.dir(t.root()).unwrap().items, 3);
    assert_eq!(t.dir(t.root()).unwrap().own_disk, 10);
    assert_eq!(t.dir(b).unwrap().items, 1);
}

#[test]
fn navigation_and_names() {
    let mut t = Tree::new(b"/root", &dir(0)).unwrap();
    let a = t.add(t.root(), b"bad\xffname", &file(1, 1)).unwrap();
    let b = t.add(t.root(), b"b", &file(2, 2)).unwrap();

    assert_eq!(t.item(a).name, b"bad\xffname");
    assert_eq!(t.children(t.root()).collect::<Vec<_>>(), vec![b, a]);
    assert_eq!(t.parent(a), Some(t.root()));
    assert_eq!(t.parent(t.root()), None);
    assert!(t.dir(a).is_none());
}

#[test]
fn excluded_items_are_visible_but_not_counted() {
    let mut t = Tree::new(b"/", &dir(0)).unwrap();
    let mut meta = file(50, 50);
    meta.flags.insert(Flags::EXCLUDED);
    let x = t.add(t.root(), b"x", &meta).unwrap();

    assert_eq!(t.item(x).disk, 0);
    assert_eq!(t.item(t.root()).disk, 0);
    assert_eq!(t.dir(t.root()).unwrap().items, 0);
    assert_eq!(t.children(t.root()).count(), 1);
}

#[test]
fn errors_mark_ancestors() {
    let mut t = Tree::new(b"/", &dir(0)).unwrap();
    let a = t.add(t.root(), b"a", &dir(0)).unwrap();
    let b = t.add(a, b"b", &dir(0)).unwrap();
    t.mark_error(b, Some(13));

    assert!(t.item(b).flags.contains(Flags::READ_ERROR));
    assert!(!t.item(b).flags.contains(Flags::SUB_ERROR));
    assert!(t.item(a).flags.contains(Flags::SUB_ERROR));
    assert!(t.item(t.root()).flags.contains(Flags::SUB_ERROR));
    assert_eq!(t.error_code(b), Some(13));
    assert_eq!(t.error_count(), 1);
}

#[test]
fn hardlinks_count_once_per_directory() {
    let mut t = Tree::new(b"/", &dir(0)).unwrap();
    let a = t.add(t.root(), b"a", &dir(0)).unwrap();
    let b = t.add(t.root(), b"b", &dir(0)).unwrap();
    let first = t.add(a, b"one", &link(7, 100)).unwrap();
    t.add(a, b"two", &link(7, 100)).unwrap();
    t.add(b, b"three", &link(7, 100)).unwrap();

    assert_eq!(t.item(a).disk, 100);
    assert_eq!(t.item(b).disk, 100);
    assert_eq!(t.item(t.root()).disk, 100);
    assert_eq!(t.dir(t.root()).unwrap().items, 5);
    assert_eq!(t.nlink(first), 3);
}

#[test]
fn same_inode_on_another_device_is_another_file() {
    let mut t = Tree::new(b"/", &dir(0)).unwrap();
    let mount = t.add(t.root(), b"mnt", &Meta { dev: 2, ..dir(0) }).unwrap();
    t.add(t.root(), b"x", &link(7, 100)).unwrap();
    t.add(mount, b"y", &link(7, 100)).unwrap();

    assert_eq!(t.item(t.root()).disk, 200);
}

#[test]
fn oversized_name_is_rejected_without_side_effects() {
    let mut t = Tree::new(b"/", &dir(0)).unwrap();
    let long = vec![b'x'; 70_000];
    assert_eq!(
        t.add(t.root(), &long, &file(1, 1)),
        Err(TreeError::NameTooLong)
    );
    assert_eq!(t.len(), 1);
    assert_eq!(t.item(t.root()).disk, 0);
}

/// Recomputes a directory from scratch: own sizes plus each inode once.
fn recount(t: &Tree, id: NodeId, links: &mut BTreeMap<u64, u64>) -> u64 {
    let mut sum = t.dir(id).unwrap().own_disk;
    for child in t.children(id) {
        let item = t.item(child);
        if item.kind == Kind::Dir {
            sum += recount(t, child, links);
        } else if item.flags.contains(Flags::HARDLINK) {
            links.insert(item.ino, item.disk);
        } else {
            sum += item.disk;
        }
    }
    sum
}

proptest! {
    /// Few inodes and many links, so the indexed and plain paths both run.
    #[test]
    fn totals_match_a_full_recount(ops in prop::collection::vec((any::<prop::sample::Index>(), 0u8..4, 1u64..4), 1..150)) {
        let mut t = Tree::new(b"/", &dir(1)).unwrap();
        let mut dirs = vec![t.root()];
        for (pick, op, n) in ops {
            let parent = dirs[pick.index(dirs.len())];
            match op {
                0 => dirs.push(t.add(parent, b"d", &dir(n)).unwrap()),
                1 => { t.add(parent, b"f", &file(n * 10, n)).unwrap(); }
                _ => { t.add(parent, b"l", &link(n, n * 1000)).unwrap(); }
            }
        }
        for &d in &dirs {
            let mut links = BTreeMap::new();
            let plain = recount(&t, d, &mut links);
            prop_assert_eq!(t.item(d).disk, plain + links.values().sum::<u64>());
        }
    }
}

#[test]
fn paths_start_at_the_root() {
    for (root, expected) in [("/", "/a/b"), ("/home/me", "/home/me/a/b")] {
        let mut tree = Tree::new(root.as_bytes(), &Meta::new(Kind::Dir)).unwrap();
        let a = tree.add(tree.root(), b"a", &Meta::new(Kind::Dir)).unwrap();
        let b = tree.add(a, b"b", &Meta::new(Kind::File)).unwrap();
        assert_eq!(tree.path(b), expected.as_bytes());
        assert_eq!(tree.path(tree.root()), root.as_bytes());
    }
}
