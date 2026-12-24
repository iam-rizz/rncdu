#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

mod common;

use common::{
    assert_same, exclude, find, find_id, grow, rescan, scan, scan_with, scan_with_settings,
};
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

#[test]
fn growing_upwards_gives_the_same_result_as_a_full_scan() {
    let tmp = fixture();
    fs::write(tmp.path().join("skip.tmp"), "x").unwrap();
    // Only the one right above is known already, not everything with that name.
    fs::create_dir_all(tmp.path().join("other/b/c")).unwrap();
    fs::write(tmp.path().join("other/b/c/file"), "x").unwrap();
    let options = || exclude(&["*.tmp"]);
    let (mut tree, settings) = scan_with_settings(&tmp.path().join("a/b/c"), options());
    for above in ["a/b", "a", ""] {
        grow(&mut tree, &settings);
        assert_same(&tree, &scan_with(&tmp.path().join(above), options()));
    }
    let dir = find_id(&tree, "a/b");
    rescan(&mut tree, dir, &settings);
    tree.compact();
    assert_same(&tree, &scan_with(tmp.path(), options()));
}

/// The directory is not even read again.
#[test]
fn growing_upwards_keeps_what_is_known() {
    let tmp = fixture();
    let (mut tree, settings) = scan_with_settings(&tmp.path().join("a"), ScanOptions::default());
    let big = find_id(&tree, "big");
    fs::remove_file(tmp.path().join("a/big")).unwrap();
    grow(&mut tree, &settings);
    assert_eq!(find_id(&tree, "a/big"), big);
    assert_eq!(find(&tree, "other/link").name, b"link");
}

#[test]
fn growing_upwards_has_limits() {
    let above = |path: &str, options| {
        let (_, settings) = scan_with_settings(Path::new(path), options);
        scan::scan_above(Path::new(path), &settings)
            .err()
            .map(|err| err.kind())
    };
    let top = ScanOptions {
        exclude: Exclude::new(&["/*"]).unwrap(),
        ..ScanOptions::default()
    };
    assert_eq!(above("/", top), Some(ErrorKind::NotFound));
    let one_file_system = ScanOptions {
        one_file_system: true,
        ..ScanOptions::default()
    };
    let tmp = fixture();
    let inside = tmp.path().join("a").canonicalize().unwrap();
    assert_eq!(above(inside.to_str().unwrap(), one_file_system), None);
    let one_file_system = ScanOptions {
        one_file_system: true,
        exclude: Exclude::new(&["/proc/*"]).unwrap(),
        ..ScanOptions::default()
    };
    assert_eq!(
        above("/proc", one_file_system),
        Some(ErrorKind::CrossesDevices)
    );
}
