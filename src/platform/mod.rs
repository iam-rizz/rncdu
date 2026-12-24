//! Everything that differs between operating systems.

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::{is_kernfs, name_to_os, path_to_bytes, read_dir, stat};

#[cfg(not(unix))]
compile_error!("rncdu currently builds on Unix only; Windows support is stage 4 of the plan");
