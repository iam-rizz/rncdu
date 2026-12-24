use super::write;
use crate::tree::Tree;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::Path;

/// Exports to `path`. An existing file is replaced only once the export is complete.
pub fn write_file(tree: &Tree, path: &Path) -> io::Result<()> {
    // Replace the target of a symlink, not the symlink.
    let path = &path.canonicalize().unwrap_or_else(|_| path.to_owned());
    if fs::metadata(path).is_ok_and(|meta| !meta.is_file()) {
        // A device or pipe such as /dev/null cannot be replaced.
        return write(tree, &mut OpenOptions::new().write(true).open(path)?);
    }

    let mut temp_name = OsString::from(".");
    temp_name.push(path.file_name().ok_or(io::ErrorKind::InvalidInput)?);
    temp_name.push(format!(".{}.tmp", std::process::id()));
    let temp = path.with_file_name(temp_name);

    let result = File::create_new(&temp)
        .and_then(|mut file| write(tree, &mut file))
        .and_then(|()| fs::rename(&temp, path));
    if result.is_err() {
        // The write error matters more than a failed cleanup.
        let _ = fs::remove_file(&temp);
    }
    result
}
