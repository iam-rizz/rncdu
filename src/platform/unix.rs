use crate::tree::{Kind, Meta};
use rustix::fs::{AtFlags, CWD, FileType, Mode, OFlags, RawDir, Stat, StatxAttributes, StatxFlags};
use std::borrow::Cow;
use std::ffi::OsStr;
use std::io;
use std::mem::MaybeUninit;
use std::ops::ControlFlow;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::Duration;

/// Longest path handed to the kernel in one call. PATH_MAX is 4096 on Linux but
/// only 1024 on macOS, both including the trailing NUL.
const MAX_PATH_CHUNK: usize = 1000;

const DIR_BUFFER: usize = 32 * 1024;

/// Memory for reading directories. Each worker keeps one: allocating it for every
/// directory makes the workers queue for the allocator, most of all with musl.
pub struct DirBuffer(Box<[MaybeUninit<u8>]>);

impl Default for DirBuffer {
    fn default() -> Self {
        DirBuffer(Box::new_uninit_slice(DIR_BUFFER))
    }
}

pub fn name_to_os(name: &[u8]) -> Cow<'_, OsStr> {
    Cow::Borrowed(OsStr::from_bytes(name))
}

pub fn path_to_bytes(path: &Path) -> Cow<'_, [u8]> {
    Cow::Borrowed(path.as_os_str().as_bytes())
}

/// CPU time that all threads of this program have used together.
pub fn cpu_time() -> Duration {
    let time = rustix::time::clock_gettime(rustix::time::ClockId::ProcessCPUTime);
    Duration::try_from(time).unwrap_or_default()
}

/// Metadata of `path` itself. Symlinks are not followed.
pub fn stat(path: &Path) -> io::Result<Meta> {
    let stat = rustix::fs::statat(CWD, path, AtFlags::SYMLINK_NOFOLLOW)?;
    Ok(to_meta(&stat))
}

/// Calls `visit` for every entry of `path` until it returns `Break`.
///
/// The outer error means the directory could not be read (any further). The error
/// passed to `visit` concerns that one entry.
pub fn read_dir(
    path: &Path,
    buffer: &mut DirBuffer,
    mut visit: impl FnMut(&[u8], io::Result<Meta>) -> ControlFlow<()>,
) -> io::Result<()> {
    let fd = open_dir(path)?;
    let mut dir = RawDir::new(&fd, &mut buffer.0);
    while let Some(entry) = dir.next() {
        let entry = entry?;
        let name = entry.file_name();
        if matches!(name.to_bytes(), b"." | b"..") {
            continue;
        }
        let meta = match rustix::fs::statat(&fd, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => Ok(to_meta(&stat)),
            // Deleted between listing and stat: it is simply gone.
            Err(rustix::io::Errno::NOENT) => continue,
            Err(err) => Err(err.into()),
        };
        if visit(name.to_bytes(), meta).is_break() {
            break;
        }
    }
    Ok(())
}

/// Tells files and directories apart, no matter what they are called.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileId {
    pub dev: u64,
    pub ino: u64,
}

/// An open directory. It stays the same one when somebody renames it or puts something
/// else in its place, so operations on its entries cannot be redirected.
pub struct Dir(OwnedFd);

impl Dir {
    /// Does not follow a symlink in the last component of `path`.
    pub fn open(path: &Path) -> io::Result<Dir> {
        open_dir(path).map(Dir)
    }

    /// Fails if `name` is a symlink.
    pub fn open_child(&self, name: &[u8]) -> io::Result<Dir> {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
        let fd = rustix::fs::openat(&self.0, name, flags, Mode::empty())?;
        Ok(Dir(fd))
    }

    pub fn open_parent(&self) -> io::Result<Dir> {
        self.open_child(b"..")
    }

    pub fn id(&self) -> io::Result<FileId> {
        let meta = to_meta(&rustix::fs::fstat(&self.0)?);
        Ok(FileId {
            dev: meta.dev,
            ino: meta.ino,
        })
    }

    /// Metadata of an entry itself. Symlinks are not followed.
    pub fn stat(&self, name: &[u8]) -> io::Result<Meta> {
        let stat = rustix::fs::statat(&self.0, name, AtFlags::SYMLINK_NOFOLLOW)?;
        Ok(to_meta(&stat))
    }

    /// Whether something is mounted on this directory, which was opened from `parent`.
    /// Unlike the device number, this also recognizes bind mounts.
    pub fn is_mount(&self, parent: &Dir) -> io::Result<bool> {
        let flags = AtFlags::EMPTY_PATH;
        if let Ok(stat) = rustix::fs::statx(&self.0, c"", flags, StatxFlags::empty()) {
            let root = StatxAttributes::MOUNT_ROOT;
            if stat.stx_attributes_mask.contains(root) {
                return Ok(stat.stx_attributes.contains(root));
            }
        }
        // Before Linux 5.8.
        Ok(self.mount_id()? != parent.mount_id()?)
    }

    fn mount_id(&self) -> io::Result<u64> {
        let info = std::fs::read_to_string(format!("/proc/self/fdinfo/{}", self.0.as_raw_fd()))?;
        info.lines()
            .find_map(|line| line.strip_prefix("mnt_id:")?.trim().parse().ok())
            .ok_or_else(|| io::Error::from(io::ErrorKind::Unsupported))
    }

    /// Reads all entries at once: it is not defined what happens to a directory that
    /// is read while its entries disappear.
    pub fn entries(&self, buffer: &mut DirBuffer) -> io::Result<Entries> {
        let mut entries = Entries::default();
        let mut dir = RawDir::new(&self.0, &mut buffer.0);
        while let Some(entry) = dir.next() {
            let entry = entry?;
            let name = entry.file_name().to_bytes();
            if matches!(name, b"." | b"..") {
                continue;
            }
            entries.names.extend_from_slice(name);
            let is_dir = match entry.file_type() {
                FileType::Directory => Some(true),
                FileType::Unknown => None,
                _ => Some(false),
            };
            entries.ends.push((entries.names.len(), is_dir));
        }
        Ok(entries)
    }

    /// Deletes an entry that is not a directory. Links are deleted, not followed.
    pub fn unlink(&self, name: &[u8]) -> io::Result<()> {
        Ok(rustix::fs::unlinkat(&self.0, name, AtFlags::empty())?)
    }

    /// Deletes an empty directory.
    pub fn rmdir(&self, name: &[u8]) -> io::Result<()> {
        Ok(rustix::fs::unlinkat(&self.0, name, AtFlags::REMOVEDIR)?)
    }
}

/// Names in a directory, handed out one by one.
#[derive(Default)]
pub struct Entries {
    names: Vec<u8>,
    /// Where each name ends, and whether it is a directory, if that is known.
    ends: Vec<(usize, Option<bool>)>,
    next: usize,
}

impl Entries {
    /// Copies the next name to `name`. Returns whether it is a directory, if that is
    /// known without another look at the disk.
    pub fn next_into(&mut self, name: &mut Vec<u8>) -> Option<Option<bool>> {
        let &(end, is_dir) = self.ends.get(self.next)?;
        let start = match self.next {
            0 => 0,
            next => self.ends[next - 1].0,
        };
        self.next += 1;
        name.clear();
        name.extend_from_slice(&self.names[start..end]);
        Some(is_dir)
    }
}

/// Whether `path` is the root of a Linux pseudo filesystem such as /proc.
#[cfg(target_os = "linux")]
pub fn is_kernfs(path: &Path) -> bool {
    const MAGIC: [u64; 12] = [
        0x4249_4e4d, // binfmt_misc
        0xcafe_4a11, // bpf
        0x0027_e0eb, // cgroup
        0x6367_7270, // cgroup2
        0x6462_6720, // debugfs
        0x0000_1cd1, // devpts
        0x0000_9fa0, // proc
        0x6165_676c, // pstore
        0x7363_6673, // securityfs
        0xf97c_ff8c, // selinuxfs
        0x6265_6572, // sysfs
        0x7472_6163, // tracefs
    ];
    // f_type is signed on some targets, so compare the low 32 bits.
    rustix::fs::statfs(path).is_ok_and(|fs| MAGIC.contains(&(fs.f_type as u64 & 0xffff_ffff)))
}

#[cfg(not(target_os = "linux"))]
pub fn is_kernfs(_path: &Path) -> bool {
    false
}

/// Whether the kernel says that the filesystem of `path`, with the device number `dev`, is
/// on a disk that has to seek. Many virtual disks claim that as well.
#[cfg(target_os = "linux")]
pub fn is_hard_disk(path: &Path, dev: u64) -> bool {
    let rotational = |dev: u64| {
        let (major, minor) = (rustix::fs::major(dev), rustix::fs::minor(dev));
        let device = format!("/sys/dev/block/{major}:{minor}");
        // For a partition, the disk is one level up.
        ["queue", "../queue"].iter().find_map(|queue| {
            let file = std::fs::read_to_string(format!("{device}/{queue}/rotational"));
            file.ok().map(|text| text.trim() == "1")
        })
    };
    rotational(dev).unwrap_or_else(|| {
        // btrfs has device numbers of its own, so the disk is only known by its name.
        let mounts = std::fs::read("/proc/self/mountinfo").unwrap_or_default();
        let source = mount_source(&mounts, path);
        let stat = source.and_then(|source| rustix::fs::stat(source).ok());
        stat.and_then(|stat| rotational(stat.st_rdev)) == Some(true)
    })
}

#[cfg(not(target_os = "linux"))]
pub fn is_hard_disk(_path: &Path, _dev: u64) -> bool {
    false
}

/// Finds out what is mounted at `path` or above it.
#[cfg(target_os = "linux")]
fn mount_source<'a>(mountinfo: &'a [u8], path: &Path) -> Option<&'a OsStr> {
    let mounts = mountinfo.split(|&byte| byte == b'\n').filter_map(|line| {
        let mut fields = line.split(|&byte| byte == b' ');
        let target = unescape(fields.nth(4)?);
        // The number of fields before the dash varies.
        let source = fields.skip_while(|field| *field != b"-").nth(2)?;
        path.starts_with(OsStr::from_bytes(&target))
            .then_some((target.len(), source))
    });
    // The last one of several mounts in the same place hides the others.
    let (_, source) = mounts.max_by_key(|(len, _)| *len)?;
    Some(OsStr::from_bytes(source))
}

/// Paths in there have some characters replaced by a backslash and three octal digits.
#[cfg(target_os = "linux")]
fn unescape(field: &[u8]) -> Vec<u8> {
    let mut plain = Vec::with_capacity(field.len());
    let mut rest = field;
    while let Some((&byte, tail)) = rest.split_first() {
        let digits = tail.get(..3).filter(|_| byte == b'\\');
        let code = digits
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 8).ok());
        plain.push(code.unwrap_or(byte));
        rest = if code.is_some() { &tail[3..] } else { tail };
    }
    plain
}

/// Opens a directory without following a symlink in the last component. Paths
/// beyond the system limit are opened in several steps.
fn open_dir(path: &Path) -> io::Result<OwnedFd> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let mut rest = path.as_os_str().as_bytes();
    let mut base: Option<OwnedFd> = None;
    loop {
        let (chunk, tail) = split_path(rest);
        let flags = if tail.is_empty() {
            flags | OFlags::NOFOLLOW
        } else {
            flags
        };
        let chunk = OsStr::from_bytes(chunk);
        let fd = match &base {
            Some(base) => rustix::fs::openat(base, chunk, flags, Mode::empty())?,
            None => rustix::fs::openat(CWD, chunk, flags, Mode::empty())?,
        };
        if tail.is_empty() {
            return Ok(fd);
        }
        rest = tail;
        base = Some(fd);
    }
}

/// Splits after the last `/` that keeps the head within the limit. The tail never
/// starts with `/`, so it stays relative to the head.
fn split_path(path: &[u8]) -> (&[u8], &[u8]) {
    if path.len() <= MAX_PATH_CHUNK {
        return (path, b"");
    }
    match path[..MAX_PATH_CHUNK].iter().rposition(|&b| b == b'/') {
        Some(at) => (&path[..=at], &path[at + 1..]),
        None => (path, b""),
    }
}

fn to_meta(stat: &Stat) -> Meta {
    let kind = match FileType::from_raw_mode(stat.st_mode) {
        FileType::Directory => Kind::Dir,
        FileType::RegularFile => Kind::File,
        _ => Kind::Other,
    };
    // The integer types of these fields differ between targets.
    #[allow(clippy::unnecessary_cast)]
    Meta {
        disk: (stat.st_blocks as u64).saturating_mul(512),
        apparent: stat.st_size as u64,
        mtime: Some(stat.st_mtime as i64),
        ino: stat.st_ino as u64,
        dev: stat.st_dev as u64,
        nlink: u32::try_from(stat.st_nlink).unwrap_or(u32::MAX),
        ..Meta::new(kind)
    }
}

#[cfg(all(test, target_os = "linux"))]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_disk_below_a_path() {
        let mounts = b"43 1 0:37 /@ / rw,noatime shared:1 - btrfs /dev/one rw,ssd\n\
            44 43 8:1 / /mnt/my\\040disk rw - ext4 /dev/two rw\n\
            45 43 8:2 / /home rw shared:2 master:3 - ext4 /dev/hidden rw\n\
            46 43 8:3 / /home rw shared:2 - xfs /dev/three rw\n\
            broken line\n";
        for (path, source) in [
            ("/", "/dev/one"),
            ("/usr/lib", "/dev/one"),
            ("/homes", "/dev/one"),
            ("/home", "/dev/three"),
            ("/home/me", "/dev/three"),
            ("/mnt/my disk/a", "/dev/two"),
        ] {
            let found = mount_source(mounts, Path::new(path));
            assert_eq!(found, Some(OsStr::new(source)), "{path}");
        }
        assert_eq!(mount_source(b"", Path::new("/")), None);
        assert_eq!(unescape(b"a\\134b\\9\\"), b"a\\b\\9\\");
    }

    #[test]
    fn both_ways_to_find_mounts_agree() {
        let root = Dir::open(Path::new("/")).unwrap();
        for (name, expected) in [(&b"proc"[..], true), (b"usr", false)] {
            let dir = root.open_child(name).unwrap();
            assert_eq!(dir.is_mount(&root).unwrap(), expected);
            let by_id = dir.mount_id().unwrap() != root.mount_id().unwrap();
            assert_eq!(by_id, expected);
        }
    }
}
