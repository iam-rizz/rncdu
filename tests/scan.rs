#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::{assert_same, exclude, find, find_id, scan, scan_with};
use rncdu::scan::{self, ScanOptions};
use rncdu::tree::{Flags, Kind};
use std::ffi::OsStr;
use std::fs::{self, File, Permissions};
use std::num::NonZeroUsize;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::Path;

#[test]
fn builds_nested_totals() {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir_all(tmp.path().join("a/b")).unwrap();
    fs::write(tmp.path().join("a/b/f"), vec![1; 10_000]).unwrap();

    let tree = scan(tmp.path());
    let disk = |path: &str| fs::metadata(tmp.path().join(path)).unwrap().blocks() * 512;

    assert_eq!(find(&tree, "a/b/f").apparent, 10_000);
    assert_eq!(
        find(&tree, "a").disk,
        disk("a") + disk("a/b") + disk("a/b/f")
    );
    assert_eq!(tree.dir(tree.root()).unwrap().items, 3);
    assert_eq!(
        tree.item(tree.root()).name,
        tmp.path().canonicalize().unwrap().as_os_str().as_bytes()
    );
}

#[test]
fn symlink_loops_are_not_followed() {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir(tmp.path().join("a")).unwrap();
    symlink("..", tmp.path().join("a/up")).unwrap();

    let tree = scan(tmp.path());
    assert_eq!(tree.len(), 3);
    assert_eq!(find(&tree, "a/up").kind, Kind::Other);
}

#[test]
fn sparse_files_have_two_sizes() {
    let tmp = tempfile::tempdir().unwrap();
    File::create(tmp.path().join("sparse"))
        .unwrap()
        .set_len(50_000_000)
        .unwrap();

    let tree = scan(tmp.path());
    assert_eq!(find(&tree, "sparse").apparent, 50_000_000);
    assert!(find(&tree, "sparse").disk < 1_000_000);
}

#[test]
fn hardlinks_are_counted_once() {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir(tmp.path().join("a")).unwrap();
    fs::write(tmp.path().join("a/one"), vec![1; 100_000]).unwrap();
    fs::hard_link(tmp.path().join("a/one"), tmp.path().join("two")).unwrap();

    let tree = scan(tmp.path());
    let root = tree.item(tree.root());
    let own = tree.dir(tree.root()).unwrap().own_apparent;
    let own_a = tree.dir(find_id(&tree, "a")).unwrap().own_apparent;
    assert_eq!(root.apparent, own + own_a + 100_000);
    assert!(find(&tree, "two").flags.contains(Flags::HARDLINK));
    assert_eq!(tree.nlink(find_id(&tree, "two")), 2);
}

#[test]
fn non_utf8_names_survive() {
    let tmp = tempfile::tempdir().unwrap();
    let name = OsStr::from_bytes(b"bad\xffdir");
    // Some filesystems (APFS, ZFS with utf8only) refuse such names.
    if fs::create_dir(tmp.path().join(name)).is_err() {
        return;
    }
    fs::write(tmp.path().join(name).join("inside"), "x").unwrap();

    let tree = scan(tmp.path());
    let dir = tree.children(tree.root()).next().unwrap();
    assert_eq!(tree.item(dir).name, b"bad\xffdir");
    assert_eq!(tree.children(dir).count(), 1);
}

#[test]
fn directories_larger_than_one_batch_arrive_completely() {
    let tmp = tempfile::tempdir().unwrap();
    for n in 0..2500 {
        if n % 2 == 0 {
            fs::create_dir(tmp.path().join(n.to_string())).unwrap();
            fs::write(tmp.path().join(format!("{n}/f")), "").unwrap();
        } else {
            fs::write(tmp.path().join(n.to_string()), "").unwrap();
        }
    }
    let tree = scan(tmp.path());
    assert_eq!(tree.children(tree.root()).count(), 2500);
    assert_eq!(tree.dir(tree.root()).unwrap().items, 2500 + 1250);
}

#[test]
fn excluded_directories_are_shown_but_not_entered() {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir(tmp.path().join("skip")).unwrap();
    fs::write(tmp.path().join("skip/f"), vec![1; 9000]).unwrap();

    let tree = scan_with(tmp.path(), exclude(&["skip"]));
    let skip = find_id(&tree, "skip");
    assert!(tree.item(skip).flags.contains(Flags::EXCLUDED));
    assert_eq!(tree.children(skip).count(), 0);
    assert_eq!(tree.dir(tree.root()).unwrap().items, 0);
}

#[test]
fn unreadable_directories_are_flagged() {
    let tmp = tempfile::tempdir().unwrap();
    let locked = tmp.path().join("a/locked");
    fs::create_dir_all(&locked).unwrap();
    fs::set_permissions(&locked, Permissions::from_mode(0o000)).unwrap();
    let is_root = fs::read_dir(&locked).is_ok();

    let tree = scan(tmp.path());
    fs::set_permissions(&locked, Permissions::from_mode(0o755)).unwrap();
    if is_root {
        return; // Root may read everything, nothing to see here.
    }
    assert!(find(&tree, "a/locked").flags.contains(Flags::READ_ERROR));
    assert!(find(&tree, "a").flags.contains(Flags::SUB_ERROR));
    assert_eq!(tree.error_code(find_id(&tree, "a/locked")), Some(13));
}

/// Batches are reused, so nothing of one directory may show up in another.
#[test]
fn directories_do_not_leak_into_each_other() {
    let tmp = tempfile::tempdir().unwrap();
    let locked = |n: usize| n.is_multiple_of(5);
    let path = |n: usize| tmp.path().join(format!("d{n}"));
    for n in 0..200 {
        fs::create_dir(path(n)).unwrap();
        for file in 0..n % 9 {
            fs::write(path(n).join(format!("{n}-{file}")), "").unwrap();
        }
        if locked(n) {
            fs::set_permissions(path(n), Permissions::from_mode(0o000)).unwrap();
        }
    }
    let is_root = fs::read_dir(path(0)).is_ok();
    let trees = [NonZeroUsize::MIN, NonZeroUsize::new(8).unwrap()].map(|threads| {
        scan_with(
            tmp.path(),
            ScanOptions {
                threads: Some(threads),
                ..ScanOptions::default()
            },
        )
    });
    for n in 0..200 {
        fs::set_permissions(path(n), Permissions::from_mode(0o755)).unwrap();
    }
    if is_root {
        return; // Root may read everything, so no directory fails.
    }
    for tree in &trees {
        for n in 0..200 {
            let dir = find_id(tree, &format!("d{n}"));
            let failed = tree.item(dir).flags.contains(Flags::READ_ERROR);
            assert_eq!(failed, locked(n), "d{n}");
            let names: Vec<_> = tree.children(dir).map(|id| tree.item(id).name).collect();
            let files = if locked(n) { 0 } else { n % 9 };
            assert_eq!(names.len(), files, "d{n}");
            assert!(
                names
                    .iter()
                    .all(|name| name.starts_with(format!("{n}-").as_bytes()))
            );
        }
    }
}

#[test]
fn paths_beyond_path_max_are_scanned() {
    let tmp = tempfile::tempdir().unwrap();
    let name = "d".repeat(200);
    // Build bottom-up by renaming, since the full path is too long to create.
    let build = tmp.path().join("build");
    let next = tmp.path().join("next");
    fs::create_dir(&build).unwrap();
    fs::write(build.join("leaf"), "x").unwrap();
    for _ in 0..30 {
        fs::create_dir(&next).unwrap();
        fs::rename(&build, next.join(&name)).unwrap();
        fs::rename(&next, &build).unwrap();
    }

    let tree = scan(tmp.path());
    assert_eq!(tree.error_count(), 0);
    assert_eq!(tree.dir(tree.root()).unwrap().items, 32);
}

#[test]
fn one_thread_gives_the_same_result() {
    let tmp = tempfile::tempdir().unwrap();
    for n in 0..50 {
        fs::create_dir_all(tmp.path().join(format!("{}/{n}", n % 7))).unwrap();
        fs::write(
            tmp.path().join(format!("{}/{n}/f", n % 7)),
            vec![1; n * 100],
        )
        .unwrap();
    }
    let options = ScanOptions {
        threads: Some(NonZeroUsize::MIN),
        ..ScanOptions::default()
    };
    assert_same(&scan(tmp.path()), &scan_with(tmp.path(), options));
}

/// Workers take over directories from each other at every depth.
#[test]
fn many_threads_give_the_same_result() {
    fn fill(dir: &Path, depth: usize) {
        fs::write(dir.join("file"), vec![1; depth * 1000]).unwrap();
        for n in 0..if depth == 0 { 0 } else { 3 } {
            let dir = dir.join(format!("{depth}-{n}"));
            fs::create_dir(&dir).unwrap();
            fill(&dir, depth - 1);
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    fill(tmp.path(), 6);
    let expected = scan(tmp.path());
    // 3 + 9 + ... + 729 directories, and a file in each and in the first one.
    assert_eq!(expected.dir(expected.root()).unwrap().items, 1092 * 2 + 1);
    for threads in [1, 2, 3, 12, 50] {
        let options = ScanOptions {
            threads: NonZeroUsize::new(threads),
            ..ScanOptions::default()
        };
        assert_same(&expected, &scan_with(tmp.path(), options));
    }
}

/// /dev normally holds two mounts: shm (tmpfs) and pts (a kernel filesystem).
#[cfg(target_os = "linux")]
#[test]
fn mounts_follow_the_options() {
    let is_mount = |path: &str| {
        let dev = |path: &str| fs::metadata(path).map(|meta| meta.dev()).ok();
        dev(path).is_some() && dev(path) != dev("/dev")
    };
    if !is_mount("/dev/shm") || !is_mount("/dev/pts") {
        return;
    }
    let flags = |options: ScanOptions| {
        let tree = scan_with(Path::new("/dev"), options);
        (find(&tree, "shm").flags, find(&tree, "pts").flags)
    };

    let (shm, pts) = flags(ScanOptions::default());
    assert!(!shm.is_uncounted());
    assert!(pts.contains(Flags::KERNFS));

    let (_, pts) = flags(ScanOptions {
        include_kernfs: true,
        ..ScanOptions::default()
    });
    assert!(!pts.is_uncounted());

    let (shm, pts) = flags(ScanOptions {
        one_file_system: true,
        ..ScanOptions::default()
    });
    assert!(shm.contains(Flags::OTHER_FS));
    assert!(pts.contains(Flags::OTHER_FS));
}

#[test]
fn bad_roots_fail_immediately() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("file"), "").unwrap();
    assert!(scan::start(&tmp.path().join("file"), ScanOptions::default()).is_err());
    assert!(scan::start(&tmp.path().join("missing"), ScanOptions::default()).is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn dropping_a_scan_stops_the_workers() {
    let workers = || {
        fs::read_dir("/proc/self/task")
            .unwrap()
            .filter_map(|task| fs::read_to_string(task.ok()?.path().join("comm")).ok())
            .filter(|name| name.starts_with("rncdu-scan"))
            .count()
    };
    let scan = scan::start(Path::new("/usr"), ScanOptions::default()).unwrap();
    drop(scan);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while workers() > 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "workers still running"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}
