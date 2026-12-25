# rncdu

[![CI](https://github.com/iam-rizz/rncdu/actions/workflows/ci.yml/badge.svg)](https://github.com/iam-rizz/rncdu/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/rncdu.svg)](https://crates.io/crates/rncdu)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Find out what is filling your disk, from the terminal. rncdu is a disk usage analyzer
written in Rust. It is inspired by [ncdu](https://dev.yorhel.nl/ncdu) and reads and
writes the same export files.

![A home directory in rncdu: the largest directories with bars on the left, details of the selected one on the right](assets/screenshot.svg)

> [!NOTE]
> rncdu is in early development and runs on Linux. macOS and Windows are on the
> [roadmap](#roadmap).

## Features

- **No waiting.** Browse, sort and filter while the scan is still running.
- **Details at a glance.** On wide terminals, a panel shows the largest items inside the
  selected directory without opening it.
- **Careful when deleting.** It asks first, and the answer is no until you choose yes.
  Links are never followed, and other filesystems and mount points stay untouched.
- **Start anywhere.** Go above the directory you started in, and only what is new gets
  scanned.
- **Fast by default.** One worker per CPU reads directories. Half a million files take
  less than 0.1 seconds once the disk cache is warm. Hard disks get fewer workers, so
  that they seek less.
- **Totals you can trust.** The test suite checks the results against `du` and `ncdu`.
  Hardlinks count once per directory.
- **Works with ncdu.** Scan on a server with either tool, then open the result with the
  other one.
- **Handles awkward files.** Names that are not valid UTF-8, sparse files, symlink loops
  and paths beyond `PATH_MAX` are all covered by tests. Names cannot send commands to
  your terminal.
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

Scan a server and browse the result locally:

```sh
ssh server rncdu -x -o - / > server.json
rncdu -f server.json
```

When the output is not a terminal, rncdu prints a summary instead of opening the
interface:

```console
$ rncdu /usr | cat
Disk usage:    18.3 GiB
Apparent size: 17.1 GiB
Items:         507,640
```

### Keys

| Key | Action |
|---|---|
| `↑` `↓` or `k` `j`, `PgUp` `PgDn`, `Home` `End` | Move |
| `Enter`, `→` or `l` | Open the directory, with the cursor where you left it |
| `←`, `Backspace` or `h` | Go back up; twice in the first directory to scan the one above |
| `s` `n` `C` `M` | Sort by size, name, item count or time; again to reverse |
| `a` | Switch between disk usage and apparent size |
| `/` | Filter by name; `Esc` shows everything again |
| `i` | Show or hide the details |
| `d` | Delete the selected item permanently, after a question |
| `r` | Scan the directory again |
| `?` | Help, including the meaning of the marks beside the sizes |
| `q` | Quit |

With the mouse, click an item to select it and click it again to open it. A click on the
path at the top goes back up. The wheel scrolls.

### Deleting

There is no trash: what you delete is gone. `d` opens a question with the full path, the
size and the number of items. `y` deletes, `Enter` follows the highlighted answer, which is
"No" at first. A directory goes with everything inside, including items that were excluded
or added after the scan.

Before it starts, rncdu checks by inode number that the item is still the one from the
scan. If it is not, nothing is deleted.

`Esc` stops a deletion. If something cannot be deleted, rncdu continues with the rest, lists
what is left and why, and scans that directory again. Start it with `-r` to turn deleting
off.

### Options

| Option | Description |
|---|---|
| `-r`, `--read-only` | Turn deleting off |
| `-x`, `--one-file-system` | Stay on the filesystem of the scanned directory |
| `--exclude <PATTERN>` | Leave out matching items; can be repeated |
| `--include-kernfs` | Include `/proc`, `/sys` and other kernel filesystems |
| `-t`, `--threads <N>` | Number of scan threads, by default one per CPU, and fewer on hard disks |
| `-o <FILE>` | Export to a file, or to standard output with `-` |
| `-f <FILE>` | Import a file, or standard input with `-` |
| `--apparent-size` | Start with apparent sizes instead of disk usage |
| `--theme <THEME>` | `dark` (default), `light` or `mono`; `NO_COLOR` also selects `mono` |
| `--ascii` | Draw lines and bars with ASCII characters |
| `--no-mouse` | Leave the mouse to the terminal, for example to select text |

### Exclude patterns

| Pattern | Matches |
|---|---|
| `*.tmp` | Any item with that name |
| `build/` | Directories with that name, but not files |
| `/var/cache` | Exactly that path |
| `web/dist` | Any path that ends in `web/dist` |

`*` and `?` never match a slash.

## Compared with ncdu

ncdu is mature and runs on more systems. It can also open a shell, which rncdu cannot do.
In what both can do, these are the differences:

- rncdu shows results while it scans. ncdu shows them when the scan is complete.
- rncdu can go above the directory it started in. ncdu stays inside.
- rncdu scans with one thread per CPU. ncdu uses a single thread unless you pass `-t`.
- rncdu leaves out kernel filesystems by default. ncdu includes them.
- rncdu needs almost twice the memory per item.

Time from the start until the complete list is on the screen:

| Directory | Items | rncdu | ncdu 2.9.2 | `ncdu -t 12` |
|---|---:|---:|---:|---:|
| `/usr` | 507,640 | 67 ms | 500 ms | 74 ms |
| `/home` | 1,020,713 | 169 ms | 1,199 ms | 194 ms |

<sub>Median of 7 runs with a warm cache, on an Intel Core i5-11500 (12 threads) with
btrfs on an NVMe drive. rncdu is the static musl build. `scripts/bench.py` compares scan
and export with the same number of threads.</sub>

The first scan after a restart has to read from the disk and takes much longer, with
either program. Run both twice before you compare them, or the one that starts first
looks slow.

## Limitations

- Reflinks, snapshots and bind mounts can be counted more than once.
- btrfs reports sizes before compression, so compressed files take up less space than
  shown. `du` and `ncdu` have the same limitation; `compsize` shows the real numbers.
- Every btrfs subvolume is a filesystem of its own, so `-x /` also skips subvolumes such
  as `/home`.

## Roadmap

- [x] Parallel scan, totals, export and import on Linux
- [x] Signed package repositories for apt, dnf and pacman
- [x] Interactive interface: browse while scanning, detail panel, sorting, filtering,
      themes and mouse support
- [x] Deleting files and rescanning directories
- [ ] macOS and Windows support

See the [changelog](CHANGELOG.md) for what has changed so far.

## Development

```sh
cargo test                                   # run all tests
cargo clippy --all-targets -- -D warnings    # lint
cargo fmt                                    # format
scripts/bench.py target/release/rncdu /usr   # compare with ncdu
```

Tests that compare with ncdu are skipped when it is not installed, and tests with mount
points when user namespaces are not available. Set `RNCDU_REQUIRE_NCDU=1` and
`RNCDU_REQUIRE_NAMESPACES=1` to make them fail instead.

Bug reports and pull requests are welcome in the
[issue tracker](https://github.com/iam-rizz/rncdu/issues).

## License

rncdu is available under the [MIT license](LICENSE). It is an independent project and
contains no code from ncdu, which is written by Yorhel.
