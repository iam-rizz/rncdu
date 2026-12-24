#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::io::Write;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn rncdu(args: &[&str], dir: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rncdu"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

fn fixture() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir(tmp.path().join("data")).unwrap();
    fs::write(tmp.path().join("data/f"), vec![1; 2048]).unwrap();
    tmp
}

#[test]
fn prints_a_summary() {
    let tmp = fixture();
    let out = rncdu(&["data"], tmp.path());
    assert!(out.status.success());
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .contains("Items:         1\n")
    );
    assert!(out.stderr.is_empty());
}

#[test]
fn exports_and_imports_through_pipes() {
    let tmp = fixture();
    let first = rncdu(&["-o", "-", "data"], tmp.path());
    assert!(first.status.success());

    let mut child = Command::new(env!("CARGO_BIN_EXE_rncdu"))
        .args(["-f", "-", "-o", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&first.stdout)
        .unwrap();
    let second = child.wait_with_output().unwrap();

    // Everything after the header, which holds a timestamp, is identical.
    let body = |out: &[u8]| {
        String::from_utf8(out.to_vec())
            .unwrap()
            .split_once('\n')
            .unwrap()
            .1
            .to_owned()
    };
    assert_eq!(body(&first.stdout), body(&second.stdout));
}

#[test]
fn export_replaces_files_and_keeps_symlinks() {
    let tmp = fixture();
    fs::write(tmp.path().join("real.json"), "old").unwrap();
    symlink("real.json", tmp.path().join("link.json")).unwrap();

    assert!(
        rncdu(&["-o", "link.json", "data"], tmp.path())
            .status
            .success()
    );
    assert!(tmp.path().join("link.json").is_symlink());
    assert!(
        fs::read_to_string(tmp.path().join("real.json"))
            .unwrap()
            .starts_with("[1,2,")
    );
    // No temporary file is left behind.
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 3);
}

#[test]
fn export_to_a_device() {
    let tmp = fixture();
    assert!(
        rncdu(&["-o", "/dev/null", "data"], tmp.path())
            .status
            .success()
    );
}

#[test]
fn failures_exit_with_1() {
    let tmp = fixture();
    fs::write(tmp.path().join("broken.json"), "[1,").unwrap();
    for (args, message) in [
        (vec!["missing"], "rncdu: missing: No such file or directory"),
        (
            vec!["-f", "broken.json"],
            "rncdu: broken.json: expected a number at byte 3",
        ),
        (
            vec!["-o", "no/dir.json", "data"],
            "rncdu: no/dir.json: No such file or directory",
        ),
        (
            vec!["--exclude", "a[b", "data"],
            "rncdu: error parsing glob",
        ),
    ] {
        let out = rncdu(&args, tmp.path());
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert!(stderr.starts_with(message), "{args:?}: {stderr}");
    }
}

#[test]
fn wrong_arguments_exit_with_2() {
    let tmp = fixture();
    assert_eq!(rncdu(&["--nope"], tmp.path()).status.code(), Some(2));
    assert_eq!(rncdu(&["-t", "0"], tmp.path()).status.code(), Some(2));
    assert_eq!(
        rncdu(&["-f", "x.json", "data"], tmp.path()).status.code(),
        Some(2)
    );
}
