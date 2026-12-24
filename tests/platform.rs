#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use rncdu::platform::{self, DirBuffer};
use rncdu::tree::Kind;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::ops::ControlFlow;
use std::os::unix::fs::{MetadataExt, symlink};

#[test]
fn lists_entries_with_metadata() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("file"), vec![1; 5000]).unwrap();
    fs::create_dir(tmp.path().join("sub")).unwrap();
    symlink("nowhere", tmp.path().join("link")).unwrap();

    let mut seen = BTreeMap::new();
    platform::read_dir(tmp.path(), &mut DirBuffer::default(), |name, meta| {
        seen.insert(name.to_vec(), meta.unwrap());
        ControlFlow::Continue(())
    })
    .unwrap();

    assert_eq!(seen.len(), 3);
    let real = fs::metadata(tmp.path().join("file")).unwrap();
    let file = &seen[b"file".as_slice()];
    assert_eq!(file.kind, Kind::File);
    assert_eq!(file.apparent, 5000);
    assert_eq!(file.disk, real.blocks() * 512);
    assert_eq!(file.ino, real.ino());
    assert_eq!(file.mtime, Some(real.mtime()));
    assert_eq!(seen[b"sub".as_slice()].kind, Kind::Dir);
    assert_eq!(seen[b"link".as_slice()].kind, Kind::Other);
}

/// The buffer holds about 1000 of these names, so this also covers refilling it.
#[test]
fn a_reused_buffer_lists_each_directory_correctly() {
    let tmp = tempfile::tempdir().unwrap();
    let mut buffer = DirBuffer::default();
    for (dir, files) in [("many", 3000), ("few", 2), ("none", 0)] {
        let path = tmp.path().join(dir);
        fs::create_dir(&path).unwrap();
        for n in 0..files {
            fs::write(path.join(format!("{dir}-{n}")), "").unwrap();
        }
        let mut names = BTreeSet::new();
        platform::read_dir(&path, &mut buffer, |name, _| {
            names.insert(String::from_utf8(name.to_vec()).unwrap());
            ControlFlow::Continue(())
        })
        .unwrap();
        let expected: BTreeSet<_> = (0..files).map(|n| format!("{dir}-{n}")).collect();
        assert_eq!(names, expected);
    }
}

#[test]
fn stops_when_asked() {
    let tmp = tempfile::tempdir().unwrap();
    for n in 0..5 {
        fs::write(tmp.path().join(n.to_string()), "").unwrap();
    }
    let mut count = 0;
    platform::read_dir(tmp.path(), &mut DirBuffer::default(), |_, _| {
        count += 1;
        ControlFlow::Break(())
    })
    .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn does_not_list_through_a_symlink() {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir(tmp.path().join("real")).unwrap();
    symlink("real", tmp.path().join("link")).unwrap();
    assert!(
        platform::read_dir(
            &tmp.path().join("link"),
            &mut DirBuffer::default(),
            |_, _| ControlFlow::Continue(())
        )
        .is_err()
    );
}

#[cfg(target_os = "linux")]
#[test]
fn recognises_kernel_filesystems() {
    assert!(platform::is_kernfs("/proc".as_ref()));
    assert!(platform::is_kernfs("/sys".as_ref()));
    assert!(!platform::is_kernfs(&std::env::temp_dir()));
}
