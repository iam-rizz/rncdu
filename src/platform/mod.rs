//! Everything that differs between operating systems.

#[cfg(target_os = "linux")]
mod unix;
#[cfg(target_os = "linux")]
pub use unix::{
    Dir, DirBuffer, Entries, FileId, cpu_time, is_hard_disk, is_kernfs, name_to_os, path_to_bytes,
    read_dir, stat,
};

#[cfg(not(target_os = "linux"))]
compile_error!("rncdu currently builds on Linux only");
