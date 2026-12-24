# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Signed package repositories for apt, dnf and pacman at
  <https://iam-rizz.github.io/rncdu>.
- rncdu is on [crates.io](https://crates.io/crates/rncdu): `cargo install --locked rncdu`.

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

[Unreleased]: https://github.com/iam-rizz/rncdu/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/iam-rizz/rncdu/releases/tag/v0.1.0
