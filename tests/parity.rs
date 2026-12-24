//! Compares scans with ncdu and du. Skipped when ncdu is missing, unless
//! `RNCDU_REQUIRE_NCDU` is set (as in CI).
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::{assert_same, exclude, scan_with};
use rncdu::export;
use rncdu::tree::Tree;
use std::ffi::OsStr;
use std::fs::{self, File, Permissions};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::process::Command;

fn fixture() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let at = |path: &str| tmp.path().join(path);
    fs::create_dir_all(at("a/b/c")).unwrap();
    fs::create_dir_all(at("d/node_modules/x")).unwrap();
    fs::create_dir(at("locked")).unwrap();
    fs::write(at("locked/hidden"), "x").unwrap();
    fs::write(at("a/big"), vec![7; 300_000]).unwrap();
    fs::hard_link(at("a/big"), at("a/b/again")).unwrap();
    fs::hard_link(at("a/big"), at("d/again")).unwrap();
    fs::write(at("d/node_modules/x/f"), vec![7; 5000]).unwrap();
    fs::write(at("a/b/c/skip.tmp"), vec![7; 5000]).unwrap();
    File::create(at("d/sparse"))
        .unwrap()
        .set_len(9_000_000)
        .unwrap();
    symlink("../a", at("d/link")).unwrap();
    fs::hard_link(at("d/link"), at("d/link2")).unwrap();
    fs::write(
        tmp.path().join(OsStr::from_bytes(b"bad\xff\"\\\n\x7fname")),
        "x",
    )
    .unwrap();
    for n in 0..1500 {
        fs::write(at(&format!("a/b/c/{n}")), vec![7; n]).unwrap();
    }
    fs::set_permissions(at("locked"), Permissions::from_mode(0o000)).unwrap();
    // Settle delayed allocation, which changes block counts after the fact.
    assert!(
        Command::new("sync")
            .arg("-f")
            .arg(tmp.path())
            .status()
            .unwrap()
            .success()
    );
    tmp
}

fn unlock(tmp: &tempfile::TempDir) {
    fs::set_permissions(tmp.path().join("locked"), Permissions::from_mode(0o755)).unwrap();
}

/// Runs ncdu with the given arguments and reads the export it prints.
fn ncdu(args: &[&OsStr]) -> Option<Tree> {
    let output = Command::new("ncdu")
        .args(["--ignore-config", "-0", "-o", "-"])
        .args(args)
        .output();
    match output {
        Ok(output) => {
            // Some builds print a terminal code before the JSON.
            let start = output
                .stdout
                .windows(3)
                .position(|w| w == b"[1,")
                .expect("no export");
            Some(export::read(&output.stdout[start..]).unwrap())
        }
        Err(_) if std::env::var_os("RNCDU_REQUIRE_NCDU").is_none() => {
            eprintln!("ncdu is not installed, skipping");
            None
        }
        Err(err) => panic!("cannot run ncdu: {err}"),
    }
}

#[test]
fn same_tree_as_ncdu() {
    let tmp = fixture();
    let patterns = ["*.tmp", "node_modules"];
    let ours = scan_with(tmp.path(), exclude(&patterns));
    let args = [
        "--exclude-kernfs",
        "--exclude",
        patterns[0],
        "--exclude",
        patterns[1],
    ];
    let mut args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
    args.push(tmp.path().as_os_str());
    let theirs = ncdu(&args);
    unlock(&tmp);
    if let Some(theirs) = theirs {
        assert_same(&ours, &theirs);
    }
}

#[test]
fn ncdu_reads_our_export() {
    let tmp = fixture();
    let ours = scan_with(tmp.path(), exclude(&["*.tmp"]));
    unlock(&tmp);
    let file = tmp.path().join("export.json");
    export::write_file(&ours, &file).unwrap();
    if let Some(theirs) = ncdu(&[OsStr::new("-f"), file.as_os_str()]) {
        assert_same(&ours, &theirs);
    }
}

#[test]
fn same_total_as_du() {
    let tmp = fixture();
    let ours = scan_with(tmp.path(), exclude(&[]));
    let du = Command::new("du")
        .args(["-s", "-B1"])
        .arg(tmp.path())
        .output()
        .unwrap();
    unlock(&tmp);
    let total: u64 = String::from_utf8(du.stdout)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(ours.item(ours.root()).disk, total);
}
