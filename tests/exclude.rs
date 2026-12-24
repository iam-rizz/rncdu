#![allow(clippy::unwrap_used, clippy::expect_used)]

use rncdu::exclude::Exclude;
use std::path::Path;

fn hit(pattern: &str, parent: &str, name: &str, is_dir: bool) -> bool {
    Exclude::new(&[pattern])
        .unwrap()
        .is_match(Path::new(parent), Path::new(name), is_dir)
}

#[test]
fn plain_patterns_match_the_name() {
    assert!(hit("*.tmp", "/a/b", "x.tmp", false));
    assert!(hit("node_modules", "/a", "node_modules", true));
    assert!(!hit("node_modules", "/node_modules", "x", false));
    assert!(!hit("*.tmp", "/a", "x.tmpl", false));
}

#[test]
fn leading_slash_matches_the_absolute_path() {
    assert!(hit("/var/cache", "/var", "cache", true));
    assert!(!hit("/var/cache", "/srv/var", "cache", true));
    assert!(hit("/var/*/x", "/var/a", "x", false));
    assert!(!hit("/var/*/x", "/var/a/b", "x", false));
}

#[test]
fn inner_slash_matches_the_end_of_the_path() {
    assert!(hit("web/dist", "/home/me/web", "dist", true));
    assert!(hit("web/dist", "/web", "dist", true));
    assert!(!hit("web/dist", "/home/me/myweb", "dist", true));
}

#[test]
fn trailing_slash_means_directories_only() {
    assert!(hit("build/", "/a", "build", true));
    assert!(!hit("build/", "/a", "build", false));
}

#[test]
fn no_patterns_match_nothing() {
    assert!(!Exclude::default().is_match(Path::new("/"), Path::new("x"), true));
}

#[test]
fn broken_patterns_are_reported() {
    assert!(Exclude::new(&["a[b"]).is_err());
}
