# rncdu

[![CI](https://github.com/iam-rizz/rncdu/actions/workflows/ci.yml/badge.svg)](https://github.com/iam-rizz/rncdu/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/rncdu.svg)](https://crates.io/crates/rncdu)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Find out what is filling your disk, from the terminal. rncdu is a disk usage analyzer
written in Rust. It is inspired by [ncdu](https://dev.yorhel.nl/ncdu) and reads and
writes the same export files.

```console
$ rncdu /usr
Disk usage:    18.3 GiB
Apparent size: 17.1 GiB
Items:         507,640
```

> [!NOTE]
> rncdu is in early development. Scanning, exporting and importing work on Linux today.
> The interactive interface, macOS and Windows are on the [roadmap](#roadmap).

## Features

- **Parallel by default.** One worker per CPU reads directories. Half a million files
  take about 0.12 seconds once the disk cache is warm.
- **Totals you can trust.** The test suite checks the results against `du` and `ncdu`.
  Hardlinks count once per directory.
- **Works with ncdu.** Scan on a server with either tool, then open the result with the
  other one.
- **Handles awkward files.** Names that are not valid UTF-8, sparse files, symlink loops
  and paths beyond `PATH_MAX` are all covered by tests.
- **One static binary.** The release builds have no runtime dependencies.

## Installation

The package repositories have signed packages for x86-64 and ARM64. Updates arrive with
the other updates of your system.

### Debian and Ubuntu

```sh
sudo curl -fsSLo /etc/apt/keyrings/rncdu.asc https://iam-rizz.github.io/rncdu/rncdu.asc
echo "deb [signed-by=/etc/apt/keyrings/rncdu.asc] https://iam-rizz.github.io/rncdu/deb stable main" |
    sudo tee /etc/apt/sources.list.d/rncdu.list
sudo apt update
sudo apt install rncdu
```

### Fedora and RHEL

```sh
sudo curl -fsSLo /etc/yum.repos.d/rncdu.repo https://iam-rizz.github.io/rncdu/rpm/rncdu.repo
sudo dnf install rncdu
```

### Arch Linux

```sh
curl -fsSL https://iam-rizz.github.io/rncdu/rncdu.asc | sudo pacman-key --add -
sudo pacman-key --lsign-key 2DBD1B323E6472281FB61553BFB96C3ED2B2B63A
printf '\n[rncdu]\nServer = https://iam-rizz.github.io/rncdu/arch/$arch\n' | sudo tee -a /etc/pacman.conf
sudo pacman -Syu rncdu
```

### Any Linux

Download the static binary for your processor from the
[latest release](https://github.com/iam-rizz/rncdu/releases/latest), unpack it and copy
`rncdu` to a directory in your `PATH`. `SHA256SUMS` lets you verify the download:

```sh
sha256sum --check --ignore-missing SHA256SUMS
```

The release also has the packages themselves. Those files are not signed; only the ones in
the repositories are.

### From source

You need [Rust](https://rustup.rs) 1.88 or newer.

```sh
cargo install --locked rncdu
```

To build a static binary instead:

```sh
git clone https://github.com/iam-rizz/rncdu
cd rncdu
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl
```

The binary ends up in `target/x86_64-unknown-linux-musl/release/rncdu`.

## Usage

```sh
rncdu                                    # the current directory
rncdu -x /                               # the root filesystem, without other mounts
rncdu --exclude node_modules ~/projects  # leave items out
rncdu -o usage.json ~                    # save a scan
rncdu -f usage.json                      # load a scan made by rncdu or ncdu
```

Scan a server and browse the result locally with ncdu:

```sh
ssh server rncdu -x -o - / > server.json
ncdu -f server.json
```

### Options

| Option | Description |
|---|---|
| `-x`, `--one-file-system` | Stay on the filesystem of the scanned directory |
| `--exclude <PATTERN>` | Leave out matching items; can be repeated |
| `--include-kernfs` | Include `/proc`, `/sys` and other kernel filesystems |
| `-t`, `--threads <N>` | Number of scan threads, one per CPU by default |
| `-o <FILE>` | Export to a file, or to standard output with `-` |
| `-f <FILE>` | Import a file, or standard input with `-` |

### Exclude patterns

| Pattern | Matches |
|---|---|
| `*.tmp` | Any item with that name |
| `build/` | Directories with that name, but not files |
| `/var/cache` | Exactly that path |
| `web/dist` | Any path that ends in `web/dist` |

`*` and `?` never match a slash.

## Compared with ncdu

ncdu is mature and does far more than rncdu does today. If you need an interactive tool
right now, use ncdu. These are the differences in what both can do:

- rncdu scans with one thread per CPU. ncdu uses a single thread unless you pass `-t`.
- rncdu leaves out kernel filesystems by default. ncdu includes them.
- rncdu needs almost twice the memory per item.

With the same number of threads, ncdu is slightly faster:

| Directory | Items | rncdu | ncdu 2.9.2 | rncdu memory | ncdu memory |
|---|---:|---:|---:|---:|---:|
| `/usr` | 507,640 | 124 ms | 117 ms | 50.5 MiB | 26.0 MiB |
| `/home` | 988,196 | 360 ms | 321 ms | 93.8 MiB | 54.1 MiB |

<sub>Median of 20 runs of scan and export with 12 threads and a warm cache, on an Intel
Core i5-11500 with btrfs. rncdu is the static musl build. Reproduce it with
`scripts/bench.py`.</sub>

## Limitations

- Reflinks, snapshots and bind mounts can be counted more than once.
- btrfs reports sizes before compression, so compressed files take up less space than
  shown. `du` and `ncdu` have the same limitation; `compsize` shows the real numbers.
- Every btrfs subvolume is a filesystem of its own, so `-x /` also skips subvolumes such
  as `/home`.

## Roadmap

- [x] Parallel scan, totals, export and import on Linux
- [x] Signed package repositories for apt, dnf and pacman
- [ ] Interactive interface: browse while scanning, detail panel, sorting, filtering,
      themes and mouse support
- [ ] Deleting files and rescanning directories
- [ ] macOS and Windows support

See the [changelog](CHANGELOG.md) for what has changed so far.

## Development

```sh
cargo test                                   # run all tests
cargo clippy --all-targets -- -D warnings    # lint
cargo fmt                                    # format
scripts/bench.py target/release/rncdu /usr   # compare with ncdu
```

Tests that compare with ncdu are skipped when it is not installed. Set
`RNCDU_REQUIRE_NCDU=1` to make them fail instead.

Bug reports and pull requests are welcome in the
[issue tracker](https://github.com/iam-rizz/rncdu/issues).

## License

rncdu is available under the [MIT license](LICENSE). It is an independent project and
contains no code from ncdu, which is written by Yorhel.
