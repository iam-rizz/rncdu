#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::{assert_same, find, find_id};
use rncdu::export;
use rncdu::tree::{Flags, Kind, Meta, Tree};

fn dir(size: u64, dev: u64) -> Meta {
    Meta {
        disk: size,
        apparent: size,
        dev,
        ..Meta::new(Kind::Dir)
    }
}

fn sample() -> Tree {
    let mut t = Tree::new(
        b"/data",
        &Meta {
            mtime: Some(-5),
            ..dir(4096, 9)
        },
    )
    .unwrap();
    let a = t.add(t.root(), b"a", &dir(4096, 9)).unwrap();
    let mount = t.add(t.root(), b"mnt", &dir(0, 12)).unwrap();
    let link = Meta {
        disk: 8192,
        apparent: 5000,
        ino: 77,
        nlink: 3,
        ..Meta::new(Kind::File)
    };
    t.add(a, b"one", &link).unwrap();
    t.add(mount, b"two", &link).unwrap();
    t.add(
        a,
        b"quote\" slash\\ bell\x07 raw\xff",
        &Meta {
            apparent: 1,
            ..Meta::new(Kind::File)
        },
    )
    .unwrap();
    t.add(a, b"pipe", &Meta::new(Kind::Other)).unwrap();
    for (name, flag) in [
        (b"p".as_slice(), Flags::EXCLUDED),
        (b"o", Flags::OTHER_FS),
        (b"k", Flags::KERNFS),
    ] {
        let mut meta = Meta::new(Kind::File);
        meta.flags.insert(flag);
        t.add(t.root(), name, &meta).unwrap();
    }
    t.mark_error(mount, Some(13));
    t
}

fn to_bytes(tree: &Tree) -> Vec<u8> {
    let mut out = Vec::new();
    export::write(tree, &mut out).unwrap();
    out
}

#[test]
fn round_trip_keeps_everything() {
    let before = sample();
    let after = export::read(to_bytes(&before).as_slice()).unwrap();
    assert_same(&before, &after);
    assert_eq!(after.item(after.root()).mtime, Some(-5));
    assert_eq!(after.dir(find_id(&after, "mnt")).unwrap().dev, 12);
    assert_eq!(find(&after, "a/pipe").kind, Kind::Other);
}

/// Captured from ncdu 2.9.2 with `-e`, shortened.
const NCDU: &[u8] = b"[1,2,{\"progname\":\"ncdu\",\"progver\":\"2.9.2\",\"timestamp\":1798124832},\n\
[{\"name\":\"/fx\",\"asize\":100,\"dev\":61,\"uid\":1000,\"gid\":1000,\"mode\":16877,\"mtime\":1798124831},\n\
[{\"name\":\"noread\",\"asize\":60,\"read_error\":true}],\n\
[{\"name\":\"c\",\"asize\":180},\n\
{\"name\":\"skip.tmp\",\"excluded\":\"pattern\"},\n\
{\"name\":\"bad\xffname\",\"asize\":1,\"dsize\":4096},\n\
{\"name\":\"sym\",\"asize\":4,\"notreg\":true},\n\
{\"name\":\"link2\",\"asize\":100000,\"dsize\":102400,\"ino\":1845,\"hlnkc\":true,\"nlink\":3}],\n\
[{\"name\":\"a\",\"asize\":80},\n\
{\"name\":\"big\",\"asize\":100000,\"dsize\":102400,\"ino\":1845,\"hlnkc\":true,\"nlink\":3}]]]";

#[test]
fn reads_a_real_ncdu_export() {
    let t = export::read(NCDU).unwrap();
    let root = t.item(t.root());
    assert_eq!(root.name, b"/fx");
    assert_eq!(root.mtime, Some(1_798_124_831));
    assert_eq!(root.disk, 102_400 + 4096);
    assert_eq!(root.apparent, 100 + 60 + 180 + 1 + 4 + 100_000 + 80);
    assert_eq!(t.dir(t.root()).unwrap().items, 7);
    assert!(root.flags.contains(Flags::SUB_ERROR));
    assert!(find(&t, "noread").flags.contains(Flags::READ_ERROR));
    assert!(find(&t, "c/skip.tmp").flags.contains(Flags::EXCLUDED));
    assert!(
        t.children(find_id(&t, "c"))
            .any(|id| t.item(id).name == b"bad\xffname")
    );
}

#[test]
fn deep_nesting_is_fine() {
    let depth = 2_000;
    let mut text = br#"[1,0,{},[{"name":"/"}"#.to_vec();
    text.extend(br#",[{"name":"d","dsize":1}"#.repeat(depth));
    text.extend(b"]".repeat(depth + 2));

    let t = export::read(text.as_slice()).unwrap();
    assert_eq!(t.item(t.root()).disk, 2_000);
    assert_eq!(
        export::read(to_bytes(&t).as_slice()).unwrap().len(),
        t.len()
    );
}

#[test]
fn unknown_fields_and_escapes() {
    let text = br#" [ 1 , 9 , {"a":[1,{"b":null}]} , [ {"future":{"x":[true,"]"]},"name":"\u0041\ud83d\ude00\n\/"} ] , "more" ] "#;
    let t = export::read(text.as_slice()).unwrap();
    assert_eq!(t.item(t.root()).name, "A\u{1f600}\n/".as_bytes());
}

#[test]
fn old_hardlinks_without_a_count() {
    let text = br#"[1,0,{},[{"name":"/"},{"name":"a","dsize":5,"ino":3,"hlnkc":true},{"name":"b","dsize":5,"ino":3,"hlnkc":true}]]"#;
    let t = export::read(text.as_slice()).unwrap();
    assert_eq!(t.item(t.root()).disk, 5);
}

#[test]
fn broken_files_report_the_position() {
    let message = |text: &[u8]| export::read(text).err().expect("must fail").to_string();

    assert_eq!(message(b""), "not an ncdu export: expected '[' at byte 0");
    assert_eq!(
        message(b"hello"),
        "not an ncdu export: expected '[' at byte 0"
    );
    assert_eq!(message(b"[2,0,{},[]]"), "unsupported format version 2");
    assert_eq!(
        message(br#"[1,0,{},[{"name":"/"}"#),
        "expected ',' or ']' at byte 21"
    );
    assert_eq!(
        message(br#"[1,0,{},[{"asize":1}]]"#),
        "item without a name at byte 20"
    );
    assert_eq!(
        message(br#"[1,0,{},[{"name":"/"}]] x"#),
        "unexpected data after the end at byte 24"
    );
    assert_eq!(
        message(br#"[1,0,{},[{"name":"\ud800x"}]]"#),
        "unpaired surrogate in string at byte 25"
    );
}

#[test]
fn every_truncation_is_an_error() {
    for len in 0..NCDU.len() {
        assert!(
            export::read(&NCDU[..len]).is_err(),
            "accepted a file cut at byte {len}"
        );
    }
}
