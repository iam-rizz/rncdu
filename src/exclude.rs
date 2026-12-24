//! Exclude patterns, as given with `--exclude`.
//!
//! - `*.tmp` (no slash) matches the name of an item.
//! - `/var/cache` (leading slash) matches the absolute path.
//! - `foo/bar` matches the end of the path, on component boundaries.
//! - A trailing slash limits a pattern to directories.
//!
//! `*` and `?` never match a slash.

use globset::{Candidate, GlobBuilder, GlobSet, GlobSetBuilder};
use std::path::Path;

#[derive(Default)]
pub struct Exclude {
    any: Matcher,
    dirs_only: Matcher,
}

#[derive(Default)]
struct Matcher {
    names: GlobSet,
    paths: GlobSet,
}

impl Exclude {
    pub fn new<S: AsRef<str>>(patterns: &[S]) -> Result<Self, globset::Error> {
        let mut builders = [(); 4].map(|()| GlobSetBuilder::new());
        for pattern in patterns {
            let pattern = pattern.as_ref();
            let (pattern, dirs_only) = match pattern.strip_suffix('/') {
                Some(rest) if !rest.is_empty() => (rest, true),
                _ => (pattern, false),
            };
            let by_path = pattern.contains('/');
            let glob = if by_path && !pattern.starts_with('/') {
                format!("**/{pattern}")
            } else {
                pattern.to_owned()
            };
            let glob = GlobBuilder::new(&glob).literal_separator(true).build()?;
            builders[usize::from(by_path) + 2 * usize::from(dirs_only)].add(glob);
        }
        let [names, paths, dir_names, dir_paths] = builders;
        Ok(Exclude {
            any: Matcher {
                names: names.build()?,
                paths: paths.build()?,
            },
            dirs_only: Matcher {
                names: dir_names.build()?,
                paths: dir_paths.build()?,
            },
        })
    }

    pub fn is_match(&self, parent: &Path, name: &Path, is_dir: bool) -> bool {
        self.any.is_match(parent, name) || (is_dir && self.dirs_only.is_match(parent, name))
    }
}

impl Matcher {
    fn is_match(&self, parent: &Path, name: &Path) -> bool {
        (!self.names.is_empty() && self.names.is_match_candidate(&Candidate::new(name)))
            || (!self.paths.is_empty() && self.paths.is_match(parent.join(name)))
    }
}
