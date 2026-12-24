use crate::tree::{Flags, Kind, NodeId, Tree};
use std::io::{self, Write};
use std::time::{SystemTime, UNIX_EPOCH};

const BUFFER: usize = 64 * 1024;

/// Writes the whole tree. Buffers internally, so `out` does not have to.
pub fn write(tree: &Tree, out: &mut impl Write) -> io::Result<()> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut buf = Vec::with_capacity(BUFFER + 4096);
    buf.extend(b"[1,2,{\"progname\":\"rncdu\",\"progver\":\"");
    buf.extend(env!("CARGO_PKG_VERSION").as_bytes());
    number(&mut buf, b"\",\"timestamp\":", timestamp);
    buf.push(b'}');

    // Depth-first without recursion, so that deep trees cannot overflow the stack.
    let mut next = Some(tree.root());
    while let Some(id) = next {
        if buf.len() >= BUFFER {
            out.write_all(&buf)?;
            buf.clear();
        }
        buf.extend(b",\n");
        let is_array = is_array(tree, id);
        if is_array {
            buf.push(b'[');
        }
        write_item(tree, id, &mut buf);

        next = tree.first_child(id);
        if next.is_none() && is_array {
            buf.push(b']');
        }
        let mut done = id;
        while next.is_none() {
            next = tree.next_sibling(done);
            if next.is_none() {
                match tree.parent(done) {
                    Some(parent) => done = parent,
                    None => break,
                }
                buf.push(b']');
            }
        }
    }
    buf.extend(b"]\n");
    out.write_all(&buf)?;
    out.flush()
}

/// Excluded directories are plain objects, like in ncdu.
fn is_array(tree: &Tree, id: NodeId) -> bool {
    let item = tree.item(id);
    item.kind == Kind::Dir && !item.flags.is_uncounted()
}

fn write_item(tree: &Tree, id: NodeId, buf: &mut Vec<u8>) {
    let item = tree.item(id);
    buf.extend(b"{\"name\":\"");
    escape(buf, item.name);
    buf.push(b'"');

    let excluded = [
        (Flags::EXCLUDED, "pattern"),
        (Flags::OTHER_FS, "otherfs"),
        (Flags::KERNFS, "kernfs"),
    ];
    if let Some((_, reason)) = excluded.iter().find(|(flag, _)| item.flags.contains(*flag)) {
        buf.extend(b",\"excluded\":\"");
        buf.extend(reason.as_bytes());
        buf.extend(b"\"}");
        return;
    }

    let dir = tree.dir(id);
    let (disk, apparent) = dir.map_or((item.disk, item.apparent), |d| (d.own_disk, d.own_apparent));
    if apparent != 0 {
        number(buf, b",\"asize\":", apparent);
    }
    if disk != 0 {
        number(buf, b",\"dsize\":", disk);
    }
    if let Some(dir) = dir {
        let parent = tree.parent(id).and_then(|parent| tree.dir(parent));
        if parent.map(|parent| parent.dev) != Some(dir.dev) {
            number(buf, b",\"dev\":", dir.dev);
        }
    }
    if item.flags.contains(Flags::HARDLINK) {
        // ncdu ignores the link when "notreg" is present as well, so a hardlinked
        // symlink is written like ncdu does it: as a link only.
        number(buf, b",\"ino\":", item.ino);
        number(buf, b",\"hlnkc\":true,\"nlink\":", tree.nlink(id).into());
    } else if item.kind == Kind::Other {
        buf.extend(b",\"notreg\":true");
    }
    if let Some(mtime) = item.mtime {
        if mtime < 0 {
            number(buf, b",\"mtime\":-", mtime.unsigned_abs());
        } else {
            number(buf, b",\"mtime\":", mtime.unsigned_abs());
        }
    }
    if item.flags.contains(Flags::READ_ERROR) {
        buf.extend(b",\"read_error\":true");
    }
    buf.push(b'}');
}

/// Appends `label` and `value`. Exports contain millions of these, so this avoids
/// both `write!` and copies whose length is only known at run time. The latter call
/// `memcpy`, which is slow for a few bytes in musl.
fn number<const N: usize>(buf: &mut Vec<u8>, label: &[u8; N], mut value: u64) {
    buf.extend(label);
    let mut digits = [0; 20]; // u64::MAX has 20 digits.
    let mut start = digits.len();
    loop {
        start -= 1;
        digits[start] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    for &digit in &digits[start..] {
        buf.push(digit);
    }
}

/// Bytes that are not valid UTF-8 are written as they are, like ncdu does.
fn escape(buf: &mut Vec<u8>, name: &[u8]) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for &byte in name {
        match byte {
            b'"' | b'\\' => buf.extend([b'\\', byte]),
            0..0x20 | 0x7f => {
                let (high, low) = (usize::from(byte >> 4), usize::from(byte & 15));
                buf.extend([b'\\', b'u', b'0', b'0', HEX[high], HEX[low]]);
            }
            _ => buf.push(byte),
        }
    }
}
