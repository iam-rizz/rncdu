//! Reads and writes the JSON format of ncdu, major version 1.
//! See <https://dev.yorhel.nl/ncdu/jsonfmt>.

mod file;
mod json;
mod read;
mod write;

pub use file::write_file;
pub use json::JsonError;
pub use read::{ImportError, read};
pub use write::write;
