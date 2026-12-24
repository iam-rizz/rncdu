//! Reads and writes the JSON format of ncdu, major version 1.
//! See <https://dev.yorhel.nl/ncdu/jsonfmt>.

mod json;
mod read;
mod write;

pub use json::JsonError;
pub use read::{ImportError, read};
pub use write::write;
