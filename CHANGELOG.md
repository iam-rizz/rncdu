# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.3.1] - 2026-12-25

### Changed

- Scans are faster. With a warm cache, the complete list appears about 20% sooner than in
  0.3.0.
- Directories are read in the order of their inode numbers. Without a cache, a scan of an
  ext4 filesystem needs about a third of the disk reads it needed before.
- On hard disks, a scan starts with four threads instead of one per CPU, so that the disk
  seeks less. The other threads join in if the data is cached or the disk turns out to be
  fast. `--threads` still sets a fixed number.

## [0.3.0] - 2026-12-25

rncdu can now delete files, and go above the directory it was started in.

### Added

- `d` deletes the selected item permanently, after a question whose answer is "No" until
  something else is chosen.
  - An item whose inode number has changed since the scan is refused. Links are deleted,
    not followed, and nothing on other filesystems, btrfs subvolumes or mount points is
    touched.
  - `Esc` stops a deletion. What cannot be deleted is listed with the reasons.
- `r` scans the current directory again.
- Going up twice in the first directory scans the one above it. Everything that is known
  already stays available in the meantime.
- Directories open with the cursor where it was before.
- A click on the path goes back up.
- `--read-only` (`-r`) turns deleting off.

### Changed

- Pasted text is only used while typing a filter, and never as keys.

## [0.2.0] - 2026-12-25

The interactive interface is here. Deleting files is not possible yet.

### Added

- Interactive interface. It opens when the output is a terminal, and results can be
  browsed while the scan is still running.
  - Sort by size, name, item count or time, and filter by name.
  - A panel with details and the largest items inside the selected directory.
  - Mouse support, which `--no-mouse` turns off.
  - `--theme` for dark, light and colorless terminals, and `--ascii` for terminals
    without line drawing characters. `NO_COLOR` is respected.
  - `--apparent-size` to start with apparent sizes.
- Signed package repositories for apt, dnf and pacman at
  <https://iam-rizz.github.io/rncdu>.
- rncdu is on [crates.io](https://crates.io/crates/rncdu): `cargo install --locked rncdu`.

### Changed

- `rncdu` in a terminal opens the interface instead of printing a summary. The summary
  is still printed when the output goes to a pipe or a file.

### Fixed

- If a scan thread fails unexpectedly, rncdu ends with an error instead of showing
  incomplete totals.

## [0.1.0] - 2026-12-25

The first release: a scanner that agrees with `du` and `ncdu` on Linux. There is
no interactive interface yet.

### Added

- Parallel directory scan, with one worker per CPU by default (`-t` to change).
- Summary of disk usage, apparent size and item count.
- Hardlinks are counted once per directory, like in ncdu.
- Export to ncdu's JSON format with `-o`, and import with `-f`. Both accept `-` for
  pipes. An existing export is only replaced once the new one is complete.
- `-x` to stay on one filesystem.
- `--exclude` for names, absolute paths and path endings. A trailing slash limits a
  pattern to directories.
- `/proc`, `/sys` and other kernel filesystems are left out by default. Pass
  `--include-kernfs` to include them.
- File names that are not valid UTF-8, paths longer than `PATH_MAX` and very deep
  directory trees are handled.
- Packages for apt, dnf and pacman, and static binaries, for x86-64 and ARM64.
- Benchmark script that compares speed and memory use with ncdu.

[Unreleased]: https://github.com/iam-rizz/rncdu/compare/v0.3.1...HEAD
[0.3.1]: https://github.com/iam-rizz/rncdu/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/iam-rizz/rncdu/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/iam-rizz/rncdu/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/iam-rizz/rncdu/releases/tag/v0.1.0
