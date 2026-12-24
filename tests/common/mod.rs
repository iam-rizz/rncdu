#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use rncdu::exclude::Exclude;
use rncdu::scan::{ScanOptions, scan_to_tree};
use rncdu::tree::{Flags, Item, NodeId, Tree};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub fn scan(path: &Path) -> Tree {
    scan_with(path, ScanOptions::default())
}

pub fn scan_with(path: &Path, options: ScanOptions) -> Tree {
    scan_to_tree(path, options, |_| {}).unwrap()
}

pub fn exclude(patterns: &[&str]) -> ScanOptions {
    ScanOptions {
        exclude: Exclude::new(patterns).unwrap(),
        ..ScanOptions::default()
    }
}

/// Finds an item by its path relative to the root.
pub fn find<'a>(tree: &'a Tree, path: &str) -> Item<'a> {
    tree.item(find_id(tree, path))
}

pub fn find_id(tree: &Tree, path: &str) -> NodeId {
    path.split('/')
        .filter(|part| !part.is_empty())
        .fold(tree.root(), |dir, part| {
            tree.children(dir)
                .find(|&id| tree.item(id).name == part.as_bytes())
                .unwrap_or_else(|| panic!("{part:?} not found in {path:?}"))
        })
}

#[derive(Debug, PartialEq, Eq)]
pub struct Row {
    pub disk: u64,
    pub apparent: u64,
    pub own: Option<(u64, u64)>,
    pub items: Option<u64>,
    pub flags: Flags,
    pub nlink: u32,
}

/// Every item keyed by its path, for comparing whole trees.
pub fn flatten(tree: &Tree) -> BTreeMap<Vec<u8>, Row> {
    let mut rows = BTreeMap::new();
    let mut stack = vec![(tree.root(), Vec::new())];
    while let Some((id, path)) = stack.pop() {
        for child in tree.children(id) {
            let mut path: Vec<u8> = path.clone();
            path.push(b'/');
            path.extend_from_slice(tree.item(child).name);
            stack.push((child, path));
        }
        let item = tree.item(id);
        // Exports do not say whether an excluded item is a directory.
        let dir = tree.dir(id).filter(|_| !item.flags.is_uncounted());
        let row = Row {
            disk: item.disk,
            apparent: item.apparent,
            own: dir.map(|d| (d.own_disk, d.own_apparent)),
            items: dir.map(|d| d.items),
            flags: item.flags,
            nlink: tree.nlink(id),
        };
        assert!(rows.insert(path, row).is_none(), "duplicate path");
    }
    rows
}

/// Compares two trees and prints only the paths that differ.
pub fn assert_same(left: &Tree, right: &Tree) {
    let (left, right) = (flatten(left), flatten(right));
    let paths: BTreeSet<_> = left.keys().chain(right.keys()).collect();
    let differences: Vec<_> = paths
        .into_iter()
        .filter(|path| left.get(*path) != right.get(*path))
        .map(|path| {
            let name = String::from_utf8_lossy(path);
            format!(
                "{name:?}\n  left:  {:?}\n  right: {:?}",
                left.get(path),
                right.get(path)
            )
        })
        .collect();
    assert!(
        differences.is_empty(),
        "{} paths differ:\n{}",
        differences.len(),
        differences.join("\n")
    );
}
