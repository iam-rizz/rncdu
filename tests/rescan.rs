#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

mod common;

use common::{assert_same, exclude, find, find_id, rescan, scan, scan_with, scan_with_settings};
use rncdu::exclude::Exclude;
use rncdu::scan::{self, ScanOptions};
use rncdu::tree::Flags;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::symlink;
use std::path::Path;
use tempfile::TempDir;

fn fixture() -> TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("a/b/c")).unwrap();
    fs::create_dir(root.join("other")).unwrap();
    fs::write(root.join("a/big"), vec![1; 300_000]).unwrap();
    fs::write(root.join("a/b/c/link"), vec![1; 20_000]).unwrap();
    fs::hard_link(root.join("a/b/c/link"), root.join("other/link")).unwrap();
    fs::hard_link(root.join("a/b/c/link"), root.join("a/link")).unwrap();
    tmp
}

/// Everything that can happen to a directory between two scans.
fn change(dir: &Path) {
    fs::remove_file(dir.join("big")).unwrap();
    fs::remove_file(dir.join("link")).unwrap();
    fs::create_dir_all(dir.join("new/deep")).unwrap();
    fs::write(dir.join("new/deep/file"), vec![1; 70_000]).unwrap();
    fs::write(dir.join("new/skip.tmp"), "x").unwrap();
    fs::rename(dir.join("b/c"), dir.join("c")).unwrap();
    symlink("c", dir.join("symlink")).unwrap();
}

#[test]
fn gives_the_same_result_as_a_full_scan() {
    for start in ["", "a"] {
        let tmp = fixture();
        let (mut tree, settings) = scan_with_settings(tmp.path(), exclude(&["*.tmp"]));
        change(&tmp.path().join("a"));
        let dir = find_id(&tree, start);
        rescan(&mut tree, dir, &settings);
        assert_same(&tree, &scan_with(tmp.path(), exclude(&["*.tmp"])));
        assert!(
            find(&tree, "a/new/skip.tmp")
                .flags
                .contains(Flags::EXCLUDED)
        );

        // Also when old items no longer take up memory.
        tree.compact();
        assert_same(&tree, &scan_with(tmp.path(), exclude(&["*.tmp"])));
    }
}

#[test]
fn an_unchanged_directory_stays_the_same() {
    let tmp = fixture();
    let (mut tree, settings) = scan_with_settings(tmp.path(), ScanOptions::default());
    for path in ["a/b", "other", "a", "", "a/b/c"] {
        let dir = find_id(&tree, path);
        rescan(&mut tree, dir, &settings);
        assert_same(&tree, &scan(tmp.path()));
    }
}

/// /proc is on another filesystem than /, so its contents are only counted there.
#[test]
fn stays_on_the_filesystem_of_the_first_scan() {
    let options = || ScanOptions {
        one_file_system: true,
        include_kernfs: true,
        exclude: Exclude::new(&["/[!p]*", "/proc/*/*"]).unwrap(),
        ..ScanOptions::default()
    };
    let (mut tree, settings) = scan_with_settings(Path::new("/"), options());
    let proc = find_id(&tree, "proc");
    assert!(tree.item(proc).flags.contains(Flags::OTHER_FS));
    let root = tree.root();
    rescan(&mut tree, root, &settings);
    assert!(find(&tree, "proc").flags.contains(Flags::OTHER_FS));
}

#[test]
fn a_directory_that_is_gone_is_an_error() {
    let tmp = fixture();
    let (_, settings) = scan_with_settings(tmp.path(), ScanOptions::default());
    fs::remove_dir_all(tmp.path().join("a")).unwrap();
    let error = |settings| {
        scan::rescan(&tmp.path().join("a"), settings)
            .err()
            .unwrap()
            .kind()
    };
    assert_eq!(error(&settings), ErrorKind::NotFound);
    // Links are not followed, not even to a directory.
    symlink("other", tmp.path().join("a")).unwrap();
    assert_eq!(error(&settings), ErrorKind::NotADirectory);
}
