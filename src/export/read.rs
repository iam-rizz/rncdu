use super::json::{Json, JsonError};
use crate::tree::{Flags, Kind, Meta, NodeId, Tree, TreeError};
use std::fmt;
use std::io::Read;

#[derive(Debug)]
pub enum ImportError {
    Json(JsonError),
    Version(i128),
    Tree(TreeError),
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ImportError::Json(err) => err.fmt(f),
            ImportError::Version(found) => write!(f, "unsupported format version {found}"),
            ImportError::Tree(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for ImportError {}

impl From<JsonError> for ImportError {
    fn from(err: JsonError) -> Self {
        ImportError::Json(err)
    }
}

impl From<TreeError> for ImportError {
    fn from(err: TreeError) -> Self {
        ImportError::Tree(err)
    }
}

/// Reads an export made by ncdu or rncdu. `input` does not need to be buffered.
pub fn read(input: impl Read) -> Result<Tree, ImportError> {
    let mut json = Json::new(input);
    let mut name = Vec::new();
    let mut scratch = Vec::new();

    json.expect(b'[', "not an ncdu export: expected '['")?;
    let major = json.number()?;
    if major != 1 {
        return Err(ImportError::Version(major));
    }
    json.expect(b',', "expected ','")?;
    json.number()?;
    json.expect(b',', "expected ','")?;
    json.skip()?;
    json.expect(b',', "expected ','")?;

    json.expect(b'[', "expected a directory")?;
    let root = read_item(&mut json, Kind::Dir, 0, &mut name, &mut scratch)?;
    let mut tree = Tree::new(&name, &root)?;

    let mut dir = Some(tree.root());
    while let Some(current) = dir {
        if json.eat(b']')? {
            dir = tree.parent(current);
            continue;
        }
        json.expect(b',', "expected ',' or ']'")?;
        let kind = if json.eat(b'[')? {
            Kind::Dir
        } else {
            Kind::File
        };
        let id = read_child(&mut json, &mut tree, current, kind, &mut name, &mut scratch)?;
        if kind == Kind::Dir {
            dir = Some(id);
        }
    }

    // Later minor versions may append more elements.
    while json.eat(b',')? {
        json.skip()?;
    }
    json.expect(b']', "expected ']'")?;
    if json.peek()?.is_some() {
        json.error("unexpected data after the end")?;
    }
    Ok(tree)
}

fn read_child(
    json: &mut Json<impl Read>,
    tree: &mut Tree,
    parent: NodeId,
    kind: Kind,
    name: &mut Vec<u8>,
    scratch: &mut Vec<u8>,
) -> Result<NodeId, ImportError> {
    let dev = tree.dir(parent).map_or(0, |d| d.dev);
    let meta = read_item(json, kind, dev, name, scratch)?;
    Ok(tree.add(parent, name, &meta)?)
}

fn read_item(
    json: &mut Json<impl Read>,
    kind: Kind,
    parent_dev: u64,
    name: &mut Vec<u8>,
    scratch: &mut Vec<u8>,
) -> Result<Meta, JsonError> {
    let mut meta = Meta {
        dev: parent_dev,
        ..Meta::new(kind)
    };
    let mut named = false;

    json.expect(b'{', "expected an item")?;
    loop {
        json.string(scratch)?;
        json.expect(b':', "expected ':'")?;
        match scratch.as_slice() {
            b"name" => {
                json.string(name)?;
                named = true;
            }
            b"asize" => meta.apparent = unsigned(json)?,
            b"dsize" => meta.disk = unsigned(json)?,
            b"dev" => meta.dev = unsigned(json)?,
            b"ino" => meta.ino = unsigned(json)?,
            b"nlink" => meta.nlink = u32::try_from(unsigned(json)?).unwrap_or(u32::MAX),
            // ncdu 1.x marks hardlinks without giving a link count.
            b"hlnkc" => {
                if json.boolean()? {
                    meta.nlink = meta.nlink.max(2);
                }
            }
            b"notreg" => {
                if json.boolean()? && kind == Kind::File {
                    meta.kind = Kind::Other;
                }
            }
            b"read_error" => {
                if json.boolean()? {
                    meta.flags.insert(Flags::READ_ERROR);
                }
            }
            b"mtime" => {
                let mtime = json
                    .number()?
                    .clamp(i128::from(i64::MIN) + 1, i128::from(i64::MAX));
                meta.mtime = Some(mtime as i64);
            }
            b"excluded" => {
                json.string(scratch)?;
                meta.flags.insert(match scratch.as_slice() {
                    b"otherfs" | b"othfs" => Flags::OTHER_FS,
                    b"kernfs" => Flags::KERNFS,
                    _ => Flags::EXCLUDED,
                });
            }
            _ => json.skip()?,
        }
        if json.eat(b'}')? {
            break;
        }
        json.expect(b',', "expected ',' or '}'")?;
    }
    if !named {
        return json.error("item without a name");
    }
    Ok(meta)
}

fn unsigned(json: &mut Json<impl Read>) -> Result<u64, JsonError> {
    Ok(json.number()?.clamp(0, i128::from(u64::MAX)) as u64)
}
