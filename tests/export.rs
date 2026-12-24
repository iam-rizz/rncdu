#![allow(clippy::unwrap_used, clippy::expect_used)]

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

/// The export without its first line, which holds a timestamp.
fn body(tree: &Tree) -> Vec<u8> {
    let mut out = Vec::new();
    export::write(tree, &mut out).unwrap();
    let start = out.iter().position(|&byte| byte == b'\n').unwrap() + 1;
    out.split_off(start)
}

#[test]
fn header_names_the_format_and_program() {
    let t = Tree::new(b"/x", &dir(0, 5)).unwrap();
    let mut out = Vec::new();
    export::write(&t, &mut out).unwrap();
    assert!(out.starts_with(b"[1,2,{\"progname\":\"rncdu\",\"progver\":\""));
}

#[test]
fn writes_the_ncdu_layout() {
    let mut t = Tree::new(b"/x", &dir(10, 5)).unwrap();
    let a = t.add(t.root(), b"a", &dir(20, 5)).unwrap();
    t.add(
        a,
        b"f",
        &Meta {
            disk: 512,
            apparent: 3,
            mtime: Some(7),
            ..Meta::new(Kind::File)
        },
    )
    .unwrap();
    t.add(t.root(), b"empty", &dir(0, 5)).unwrap();

    assert_eq!(
        String::from_utf8(body(&t)).unwrap(),
        concat!(
            "[{\"name\":\"/x\",\"asize\":10,\"dsize\":10,\"dev\":5},\n",
            "[{\"name\":\"empty\"}],\n",
            "[{\"name\":\"a\",\"asize\":20,\"dsize\":20},\n",
            "{\"name\":\"f\",\"asize\":3,\"dsize\":512,\"mtime\":7}]]]\n",
        )
    );
}

#[test]
fn an_empty_root_is_closed() {
    let t = Tree::new(b"/x", &dir(0, 5)).unwrap();
    assert_eq!(body(&t), b"[{\"name\":\"/x\",\"dev\":5}]]\n");
}

#[test]
fn writes_the_full_number_range() {
    let mut t = Tree::new(b"/", &dir(0, u64::MAX)).unwrap();
    for (disk, mtime) in [(1, 0), (10, i64::MIN + 1), (u64::MAX, i64::MAX)] {
        let meta = Meta {
            disk,
            mtime: Some(mtime),
            ..Meta::new(Kind::File)
        };
        t.add(t.root(), b"f", &meta).unwrap();
    }
    assert_eq!(
        String::from_utf8(body(&t)).unwrap(),
        concat!(
            "[{\"name\":\"/\",\"dev\":18446744073709551615},\n",
            "{\"name\":\"f\",\"dsize\":18446744073709551615,\"mtime\":9223372036854775807},\n",
            "{\"name\":\"f\",\"dsize\":10,\"mtime\":-9223372036854775807},\n",
            "{\"name\":\"f\",\"dsize\":1,\"mtime\":0}]]\n",
        )
    );
}

/// One item with every kind of field, compared without the enclosing root.
#[test]
fn writes_every_field() {
    let item = |name: &[u8], meta: Meta| {
        let mut t = Tree::new(b"/", &dir(0, 5)).unwrap();
        t.add(t.root(), name, &meta).unwrap();
        let body = body(&t);
        body[b"[{\"name\":\"/\",\"dev\":5},\n".len()..body.len() - b"]]\n".len()].to_vec()
    };
    let flagged = |kind: Kind, flag: Flags| {
        let mut meta = Meta::new(kind);
        meta.flags.insert(flag);
        meta
    };
    let file = Meta::new(Kind::File);
    let link = Meta {
        ino: 77,
        nlink: 3,
        ..file
    };

    assert_eq!(
        item(b"l", link),
        br#"{"name":"l","ino":77,"hlnkc":true,"nlink":3}"#
    );
    assert_eq!(
        item(
            b"s",
            Meta {
                kind: Kind::Other,
                ..link
            }
        ),
        br#"{"name":"s","ino":77,"hlnkc":true,"nlink":3}"#
    );
    assert_eq!(
        item(b"o", Meta::new(Kind::Other)),
        br#"{"name":"o","notreg":true}"#
    );
    assert_eq!(
        item(
            b"t",
            Meta {
                mtime: Some(-5),
                ..file
            }
        ),
        br#"{"name":"t","mtime":-5}"#
    );
    assert_eq!(item(b"m", dir(0, 6)), br#"[{"name":"m","dev":6}]"#);
    assert_eq!(
        item(b"e", flagged(Kind::File, Flags::READ_ERROR)),
        br#"{"name":"e","read_error":true}"#
    );
    assert_eq!(
        item(b"p", flagged(Kind::Dir, Flags::EXCLUDED)),
        br#"{"name":"p","excluded":"pattern"}"#
    );
    assert_eq!(
        item(b"f", flagged(Kind::Dir, Flags::OTHER_FS)),
        br#"{"name":"f","excluded":"otherfs"}"#
    );
    assert_eq!(
        item(b"k", flagged(Kind::Dir, Flags::KERNFS)),
        br#"{"name":"k","excluded":"kernfs"}"#
    );
    assert_eq!(
        item(b"q\" b\\ c\x07 d\x7f r\xff", file),
        b"{\"name\":\"q\\\" b\\\\ c\\u0007 d\\u007f r\xff\"}"
    );
}
