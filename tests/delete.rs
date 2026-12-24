//! Every test works in a temporary directory of its own.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

mod common;

use common::{find_id, scan};
use rncdu::delete::{Outcome, Reason, Target, Update, delete, start};
use rncdu::platform::Dir;
use std::ffi::OsStr;
use std::fs::{self, File, Permissions};
use std::ops::ControlFlow;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use tempfile::TempDir;

/// `tree/` is what gets scanned. `precious/` is beside it and must always survive.
fn fixture() -> TempDir {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir_all(tmp.path().join("tree/a/deep/er")).unwrap();
    fs::create_dir(tmp.path().join("precious")).unwrap();
    for file in [
        "tree/a/1",
        "tree/a/deep/2",
        "tree/a/deep/er/3",
        "tree/b",
        "precious/file",
    ] {
        fs::write(tmp.path().join(file), file).unwrap();
    }
    tmp
}

fn target(tmp: &TempDir, path: &str) -> Target {
    let tree = scan(&tmp.path().join("tree"));
    Target::new(&tree, find_id(&tree, path)).unwrap()
}

fn run(target: &Target) -> Outcome {
    delete(target, |_| ControlFlow::Continue(()))
}

/// The paths and reasons of all failures.
fn failures(outcome: &Outcome) -> Vec<String> {
    assert_eq!(outcome.failed, outcome.failures.len() as u64);
    let mut all: Vec<_> = outcome
        .failures
        .iter()
        .map(|f| format!("{}: {}", String::from_utf8_lossy(&f.path), f.reason))
        .collect();
    all.sort();
    all
}

fn exists(tmp: &TempDir, path: &str) -> bool {
    tmp.path().join(path).symlink_metadata().is_ok()
}

fn is_root() -> bool {
    File::open("/proc/1/environ").is_ok()
}

#[test]
fn deletes_a_directory_with_everything_inside() {
    let tmp = fixture();
    let target = target(&tmp, "a");
    fs::write(tmp.path().join("tree/a/deep/new"), "after the scan").unwrap();
    let outcome = run(&target);
    assert!(outcome.complete);
    assert_eq!((outcome.removed, outcome.failed), (7, 0));
    assert!(!exists(&tmp, "tree/a"));
    assert!(exists(&tmp, "tree/b") && exists(&tmp, "precious/file"));
}

#[test]
fn deletes_a_file() {
    let tmp = fixture();
    let outcome = run(&target(&tmp, "a/deep/2"));
    assert!(outcome.complete);
    assert_eq!(outcome.removed, 1);
    assert!(!exists(&tmp, "tree/a/deep/2"));
    assert!(exists(&tmp, "tree/a/deep/er/3"));
}

#[test]
fn the_scanned_directory_itself_is_no_target() {
    let tmp = fixture();
    let tree = scan(&tmp.path().join("tree"));
    assert!(Target::new(&tree, tree.root()).is_none());
}

#[test]
fn links_go_but_not_what_they_point_to() {
    let tmp = fixture();
    let precious = tmp.path().join("precious");
    symlink(&precious, tmp.path().join("tree/a/link")).unwrap();
    symlink(precious.join("file"), tmp.path().join("tree/a/deep/link")).unwrap();
    symlink("..", tmp.path().join("tree/a/up")).unwrap();
    fs::hard_link(precious.join("file"), tmp.path().join("tree/a/hard")).unwrap();
    symlink(&precious, tmp.path().join("tree/top")).unwrap();

    assert!(run(&target(&tmp, "a")).complete);
    assert!(run(&target(&tmp, "top")).complete);
    assert!(!exists(&tmp, "tree/a") && !exists(&tmp, "tree/top"));
    assert_eq!(fs::read(precious.join("file")).unwrap(), b"precious/file");
}

#[test]
fn refuses_what_is_no_longer_the_same() {
    let tmp = fixture();
    let root = tmp.path().join("tree");
    let (a, b) = (target(&tmp, "a"), target(&tmp, "b"));

    // The old ones stay around, so their inode numbers cannot be used again.
    fs::rename(root.join("a"), tmp.path().join("old-a")).unwrap();
    fs::rename(root.join("b"), tmp.path().join("old-b")).unwrap();
    for target in [&a, &b] {
        let outcome = run(target);
        assert!(!outcome.complete);
        assert_eq!(outcome.removed, 0);
        assert!(matches!(outcome.failures[0].reason, Reason::Io(_)));
    }

    fs::create_dir(root.join("a")).unwrap();
    fs::write(root.join("a/other"), "x").unwrap();
    fs::write(root.join("b"), "x").unwrap();
    assert_eq!(failures(&run(&a)), ["a: Changed since the scan"]);
    assert_eq!(failures(&run(&b)), ["b: Changed since the scan"]);

    // A link to the very same directory is something else as well.
    fs::remove_dir_all(root.join("a")).unwrap();
    symlink(tmp.path().join("old-a"), root.join("a")).unwrap();
    assert_eq!(failures(&run(&a)), ["a: Changed since the scan"]);
    assert!(exists(&tmp, "tree/a/1") && exists(&tmp, "tree/b"));
}

#[test]
fn refuses_when_a_directory_above_was_replaced() {
    let tmp = fixture();
    let target = target(&tmp, "a/deep/2");
    let deep = tmp.path().join("tree/a/deep");
    fs::rename(&deep, tmp.path().join("old")).unwrap();
    // The same file under the same path, but in another directory.
    fs::create_dir(&deep).unwrap();
    fs::hard_link(tmp.path().join("old/2"), deep.join("2")).unwrap();
    assert_eq!(failures(&run(&target)), ["2: Changed since the scan"]);
    assert!(exists(&tmp, "tree/a/deep/2"));
}

#[test]
fn continues_after_a_failure() {
    if is_root() {
        return;
    }
    let tmp = fixture();
    let locked = tmp.path().join("tree/a/deep");
    let target = target(&tmp, "a");
    fs::set_permissions(&locked, Permissions::from_mode(0o500)).unwrap();
    let outcome = run(&target);
    fs::set_permissions(&locked, Permissions::from_mode(0o700)).unwrap();

    assert!(!outcome.complete);
    assert_eq!(
        failures(&outcome),
        [
            "a/deep/2: Permission denied",
            "a/deep/er: Permission denied"
        ]
    );
    assert_eq!(outcome.removed, 2, "a/1 and a/deep/er/3");
    assert!(exists(&tmp, "tree/a/deep/2") && exists(&tmp, "tree/a/deep/er"));
    assert!(!exists(&tmp, "tree/a/1"));
}

#[test]
fn directories_nobody_may_read() {
    if is_root() {
        return;
    }
    let tmp = fixture();
    for name in ["empty", "full"] {
        fs::create_dir(tmp.path().join("tree/a").join(name)).unwrap();
    }
    fs::write(tmp.path().join("tree/a/full/file"), "x").unwrap();
    for name in ["empty", "full"] {
        let path = tmp.path().join("tree/a").join(name);
        fs::set_permissions(path, Permissions::from_mode(0o0)).unwrap();
    }
    let outcome = run(&target(&tmp, "a"));
    assert_eq!(failures(&outcome), ["a/full: Permission denied"]);
    assert!(!exists(&tmp, "tree/a/empty"));
    let full = tmp.path().join("tree/a/full");
    fs::set_permissions(&full, Permissions::from_mode(0o700)).unwrap();
    assert!(full.join("file").exists());
}

#[test]
fn many_failures_are_counted_but_not_all_kept() {
    if is_root() {
        return;
    }
    let tmp = fixture();
    let dir = tmp.path().join("tree/many");
    fs::create_dir(&dir).unwrap();
    for n in 0..250 {
        File::create(dir.join(n.to_string())).unwrap();
    }
    let target = target(&tmp, "many");
    fs::set_permissions(&dir, Permissions::from_mode(0o500)).unwrap();
    let outcome = run(&target);
    fs::set_permissions(&dir, Permissions::from_mode(0o700)).unwrap();
    assert_eq!((outcome.failed, outcome.failures.len()), (250, 100));
}

#[test]
fn stops_after_the_current_item() {
    let tmp = fixture();
    let target = target(&tmp, "a");
    let outcome = delete(&target, |step| {
        assert!(step.path().starts_with(b"a"));
        if step.removed == 2 {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    });
    assert!(!outcome.complete);
    assert_eq!((outcome.removed, outcome.failed), (2, 0));
    assert!(exists(&tmp, "tree/a"));
}

#[test]
fn names_can_be_any_bytes() {
    let tmp = fixture();
    let dir = tmp.path().join("tree").join(OsStr::from_bytes(b"d\xff\n"));
    fs::create_dir(&dir).unwrap();
    for name in [&b"\xfe"[..], b"-rf", b" ", b"*", b"...", &[b'x'; 255]] {
        File::create(dir.join(OsStr::from_bytes(name))).unwrap();
    }
    let tree = scan(&tmp.path().join("tree"));
    let id = tree
        .children(tree.root())
        .find(|&id| tree.item(id).name.starts_with(b"d"))
        .unwrap();
    let outcome = run(&Target::new(&tree, id).unwrap());
    assert!(outcome.complete);
    assert_eq!(outcome.removed, 7);
    assert!(exists(&tmp, "tree/a") && exists(&tmp, "tree/b"));
}

/// Far beyond the longest path the system accepts and the usual limit of 1,024 open files.
#[test]
fn very_deep_directories() {
    const DEPTH: usize = 3000;
    let tmp = fixture();
    // Built from the inside out, so that every path stays short.
    let (a, b) = (tmp.path().join("one"), tmp.path().join("two"));
    fs::create_dir(&a).unwrap();
    fs::write(a.join("file"), "x").unwrap();
    for _ in 1..DEPTH {
        fs::create_dir(&b).unwrap();
        fs::rename(&a, b.join("directory")).unwrap();
        fs::write(b.join("file"), "x").unwrap();
        fs::rename(&b, &a).unwrap();
    }
    fs::rename(&a, tmp.path().join("tree/nested")).unwrap();

    let target = target(&tmp, "nested");
    let mut most = 0;
    let outcome = delete(&target, |step| {
        if step.removed % 500 == 0 {
            most = most.max(fs::read_dir("/proc/self/fd").unwrap().count());
        }
        ControlFlow::Continue(())
    });
    assert_eq!(failures(&outcome), [""; 0]);
    assert!(outcome.complete);
    assert_eq!(outcome.removed, 2 * DEPTH as u64);
    assert!(most < 500, "{most} files were open at the same time");
}

/// While the target is deleted, a directory inside keeps turning into a link to
/// something precious and back.
#[test]
fn a_directory_replaced_by_a_link_does_not_redirect_it() {
    for _ in 0..20 {
        let tmp = tempfile::tempdir().unwrap();
        let (root, precious) = (tmp.path().join("tree"), tmp.path().join("precious"));
        fs::create_dir_all(root.join("a")).unwrap();
        fs::create_dir(&precious).unwrap();
        for n in 0..40 {
            fs::create_dir(root.join(format!("a/{n}"))).unwrap();
            fs::write(precious.join(n.to_string()), "x").unwrap();
            for file in 0..20 {
                fs::write(root.join(format!("a/{n}/{file}")), "x").unwrap();
            }
        }
        let tree = scan(&root);
        let target = Target::new(&tree, find_id(&tree, "a")).unwrap();

        let done = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| {
                let aside = tmp.path().join("aside");
                while !done.load(Ordering::Relaxed) {
                    for n in 0..40 {
                        let dir = root.join(format!("a/{n}"));
                        if fs::rename(&dir, &aside).is_ok() {
                            let _ = symlink(&precious, &dir);
                            let _ = fs::remove_file(&dir);
                            let _ = fs::rename(&aside, &dir);
                            let _ = fs::remove_dir_all(&aside);
                        }
                    }
                }
            });
            run(&target);
            done.store(true, Ordering::Relaxed);
        });
        assert_eq!(fs::read_dir(&precious).unwrap().count(), 40);
    }
}

#[test]
fn runs_in_the_background() {
    let tmp = fixture();
    let deletion = start(target(&tmp, "a")).unwrap();
    let last = deletion.updates.iter().last().unwrap();
    assert!(matches!(last, Update::Done(outcome) if outcome.complete));
    assert!(!exists(&tmp, "tree/a"));

    let deletion = start(target(&tmp, "b")).unwrap();
    drop(deletion);
    assert!(exists(&tmp, "precious/file"));
}

/// Runs `inside_a_mount_namespace` as root of a user namespace, where it may mount.
#[test]
fn mounted_directories_survive() {
    let test = std::env::current_exe().unwrap();
    let result = Command::new("unshare")
        .args(["--user", "--map-root-user", "--mount"])
        .arg(test)
        .args(["--ignored", "--exact", "inside_a_mount_namespace"])
        .output();
    let required = std::env::var_os("RNCDU_REQUIRE_NAMESPACES").is_some();
    match result {
        Ok(output) if output.status.success() => {
            let text = String::from_utf8_lossy(&output.stdout);
            assert!(text.contains("1 passed"), "{text}");
        }
        Ok(output) => {
            let (out, err) = (
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr),
            );
            let not_allowed = !out.contains("running 1 test");
            assert!(not_allowed && !required, "{out}{err}");
            eprintln!("skipped, no user namespaces: {err}");
        }
        Err(err) => assert!(!required, "{err}"),
    }
}

#[test]
#[ignore = "needs the right to mount, see mounted_directories_survive"]
fn inside_a_mount_namespace() {
    fn mount(args: &[&OsStr]) {
        assert!(Command::new("mount").args(args).status().unwrap().success());
    }
    let tmp = fixture();
    let precious = tmp.path().join("precious");
    let bind = |to: &Path| {
        fs::create_dir(to).unwrap();
        mount(&["--bind".as_ref(), precious.as_ref(), to.as_ref()]);
        // The dangerous kind: the device number is the same.
        assert_eq!(
            Dir::open(to).unwrap().id().unwrap(),
            Dir::open(&precious).unwrap().id().unwrap()
        );
    };
    let root = tmp.path().join("tree");
    bind(&root.join("a/deep/bind"));
    bind(&root.join("top"));
    let other = root.join("a/tmpfs");
    fs::create_dir(&other).unwrap();
    mount(
        &["-t", "tmpfs", "none"]
            .map(OsStr::new)
            .iter()
            .copied()
            .chain([other.as_ref()])
            .collect::<Vec<_>>(),
    );
    fs::write(other.join("file"), "x").unwrap();
    fs::write(root.join("a/mounted"), "").unwrap();
    mount(&[
        "--bind".as_ref(),
        precious.join("file").as_ref(),
        root.join("a/mounted").as_ref(),
    ]);

    let outcome = run(&target(&tmp, "a"));
    assert_eq!(
        failures(&outcome),
        [
            "a/deep/bind: On another filesystem or mounted",
            "a/mounted: Device or resource busy",
            "a/tmpfs: On another filesystem or mounted",
        ]
    );
    assert_eq!(
        failures(&run(&target(&tmp, "top"))),
        ["top: On another filesystem or mounted"]
    );
    assert_eq!(fs::read(precious.join("file")).unwrap(), b"precious/file");
    assert!(other.join("file").exists());
    assert!(!root.join("a/1").exists() && !root.join("a/deep/er").exists());
}
