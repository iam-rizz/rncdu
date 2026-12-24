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

/// Compares the totals and flags of every directory with a recount.
fn check(t: &Tree) -> Result<(), TestCaseError> {
    let mut stack = vec![t.root()];
    let mut live = 0;
    let mut errors = 0;
    while let Some(id) = stack.pop() {
        live += 1;
        let item = t.item(id);
        errors += u64::from(item.flags.contains(Flags::READ_ERROR));
        if item.kind != Kind::Dir {
            continue;
        }
        let mut links = BTreeMap::new();
        let plain = recount(t, id, &mut links);
        prop_assert_eq!(item.disk, plain + links.values().sum::<u64>());

        let mut items = 0;
        let mut incomplete = false;
        for child in t.children(id) {
            prop_assert_eq!(t.parent(child), Some(id));
            let flags = t.item(child).flags;
            if !flags.is_uncounted() {
                items += 1 + t.dir(child).map_or(0, |d| d.items);
            }
            incomplete |= flags.contains(Flags::READ_ERROR) || flags.contains(Flags::SUB_ERROR);
            stack.push(child);
        }
        prop_assert_eq!(t.dir(id).unwrap().items, items);
        prop_assert_eq!(item.flags.contains(Flags::SUB_ERROR), incomplete);
    }
    prop_assert_eq!(t.len(), live);
    prop_assert_eq!(t.error_count(), errors);
    Ok(())
}

/// Every directory that is still part of the tree.
fn all_dirs(t: &Tree) -> Vec<NodeId> {
    let mut dirs = vec![t.root()];
    let mut at = 0;
    while at < dirs.len() {
        let children = t.children(dirs[at]);
        let found: Vec<_> = children.filter(|&c| t.dir(c).is_some()).collect();
        dirs.extend(found);
        at += 1;
    }
    dirs
}

proptest! {
    /// Few inodes and many links, so the indexed and plain paths both run.
    #[test]
    fn totals_match_a_full_recount(ops in prop::collection::vec((any::<prop::sample::Index>(), 0u8..21, 1u64..4), 1..200)) {
        let mut t = Tree::new(b"/some/where/very/deep", &dir(1)).unwrap();
        for (pick, op, n) in ops {
            let dirs = all_dirs(&t);
            let parent = dirs[pick.index(dirs.len())];
            match op {
                0..4 => { t.add(parent, b"d", &dir(n)).unwrap(); }
                4..6 => {
                    let mut meta = file(n * 10, n);
                    for (bit, flag) in [(1, Flags::READ_ERROR), (2, Flags::EXCLUDED)] {
                        if n & bit != 0 {
                            meta.flags.insert(flag);
                        }
                    }
                    t.add(parent, b"f", &meta).unwrap();
                }
                6..15 => { t.add(parent, b"l", &link(n, n * 1000)).unwrap(); }
                15 => {
                    t.mark_error(parent, Some(13));
                }
                16..18 => {
                    let children: Vec<_> = t.children(parent).collect();
                    if !children.is_empty() {
                        t.remove(children[pick.index(children.len())]);
                    }
                }
                18 => t.clear(parent, &dir(n * 7)),
                19 => {
                    let known = |t: &Tree, d| (t.path(d), t.item(d).disk, t.item(d).flags, t.error_code(d));
                    let (root, before) = (t.root(), known(&t, t.root()));
                    let above = t.path_above().map(<[u8]>::to_vec);
                    let old = t.add_above(&dir(n * 5)).unwrap();
                    prop_assert_eq!(old.is_some(), above.is_some());
                    if let (Some(old), Some(above)) = (old, above) {
                        prop_assert_eq!(known(&t, old), before);
                        prop_assert_eq!(t.path(root), above);
                        prop_assert_eq!(t.children(root).collect::<Vec<_>>(), vec![old]);
                    }
                }
                _ => {
                    let names = |t: &Tree| {
                        let ids = all_dirs(t);
                        ids.iter().map(|&d| (t.path(d), t.item(d).disk, t.error_code(d))).collect::<Vec<_>>()
                    };
                    let before = names(&t);
                    let moved = t.compact();
                    prop_assert_eq!(before, names(&t));
                    prop_assert_eq!(t.path(moved.get(parent).unwrap()), t.path(all_dirs(&t)[pick.index(dirs.len())]));
                }
            }
            check(&t)?;
        }
    }
}

#[test]
fn removing_the_last_link_in_a_directory_shrinks_only_that_directory() {
    let mut t = Tree::new(b"/", &dir(0)).unwrap();
    let a = t.add(t.root(), b"a", &dir(0)).unwrap();
    let b = t.add(t.root(), b"b", &dir(0)).unwrap();
    let one = t.add(a, b"one", &link(7, 100)).unwrap();
    let two = t.add(b, b"two", &link(7, 100)).unwrap();

    t.remove(one);
    assert_eq!((t.item(a).disk, t.item(b).disk), (0, 100));
    assert_eq!(t.item(t.root()).disk, 100);
    assert_eq!(t.nlink(two), 2, "one link less than before");
    t.remove(two);
    assert_eq!(t.item(t.root()).disk, 0);
}

#[test]
fn removing_an_uncounted_item_changes_no_total() {
    let mut t = Tree::new(b"/", &dir(5)).unwrap();
    let mut meta = dir(50);
    meta.flags.insert(Flags::EXCLUDED);
    let x = t.add(t.root(), b"x", &meta).unwrap();
    t.remove(x);
    assert_eq!(t.item(t.root()).disk, 5);
    assert_eq!(t.dir(t.root()).unwrap().items, 0);
    assert_eq!(t.children(t.root()).count(), 0);
}

#[test]
fn clearing_replaces_what_is_known_about_the_directory() {
    let mut t = Tree::new(b"/", &dir(1)).unwrap();
    let a = t.add(t.root(), b"a", &dir(10)).unwrap();
    t.add(a, b"f", &file(100, 100)).unwrap();
    t.mark_error(a, Some(13));

    let fresh = Meta {
        ino: 9,
        dev: 4,
        mtime: Some(77),
        ..dir(20)
    };
    t.clear(a, &fresh);
    let item = t.item(a);
    assert_eq!((item.disk, item.ino, item.mtime), (20, 9, Some(77)));
    assert_eq!((item.name, item.flags), (&b"a"[..], Flags::default()));
    assert_eq!(t.dir(a).unwrap().dev, 4);
    assert_eq!(t.error_code(a), None);
    assert_eq!(t.item(t.root()).disk, 21);
    assert!(!t.item(t.root()).flags.contains(Flags::SUB_ERROR));
}

#[test]
fn compacting_forgets_removed_items() {
    let mut t = Tree::new(b"/", &dir(0)).unwrap();
    let a = t.add(t.root(), b"a", &dir(0)).unwrap();
    let gone = t.add(a, b"gone", &file(1, 1)).unwrap();
    let kept = t.add(t.root(), b"kept", &file(2, 2)).unwrap();
    assert!(!t.is_sparse());
    t.remove(a);
    assert!(!t.is_sparse(), "half of the items are still in use");
    t.remove(kept);
    let kept = t.add(t.root(), b"kept", &file(3, 3)).unwrap();
    assert!(t.is_sparse());

    let moved = t.compact();
    assert!(!t.is_sparse());
    assert_eq!(moved.get(gone), None);
    let kept = moved.get(kept).unwrap();
    assert_eq!((t.item(kept).name, t.item(kept).disk), (&b"kept"[..], 3));
    assert_eq!(t.children(t.root()).collect::<Vec<_>>(), [kept]);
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

#[test]
fn the_directory_above_becomes_the_root() {
    let mut t = Tree::new(b"/home/me", &dir(10)).unwrap();
    let a = t.add(t.root(), b"a", &dir(1)).unwrap();
    let f = t.add(t.root(), b"f", &file(100, 50)).unwrap();
    t.mark_error(t.root(), Some(13));

    assert_eq!(t.path_above(), Some(&b"/home"[..]));
    let me = t.add_above(&dir(7)).unwrap().unwrap();
    assert_eq!(t.path(t.root()), b"/home");
    assert_eq!(
        (t.path(me), t.path(a)),
        (b"/home/me".to_vec(), b"/home/me/a".to_vec())
    );
    assert_eq!((t.item(me).disk, t.item(t.root()).disk), (111, 118));
    assert_eq!((t.parent(f), t.parent(me)), (Some(me), Some(t.root())));
    assert_eq!(t.error_code(me), Some(13));
    assert_eq!(t.item(t.root()).flags, Flags::SUB_ERROR);

    let home = t.add_above(&dir(7)).unwrap().unwrap();
    assert_eq!(
        (t.item(home).name, t.path(a)),
        (&b"home"[..], b"/home/me/a".to_vec())
    );
    assert_eq!(t.path(t.root()), b"/");
    assert_eq!(t.path_above(), None);
    assert_eq!(t.add_above(&dir(7)), Ok(None));
    assert_eq!(t.dir(t.root()).unwrap().items, 4);
}
