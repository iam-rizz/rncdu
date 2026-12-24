# rncdu

Disk usage analyzer for the terminal, inspired by [ncdu](https://dev.yorhel.nl/ncdu)
and written in Rust. Work in progress: scanning, export and import work on Linux.
The interactive interface, macOS and Windows support come next.

```
rncdu [OPTIONS] [PATH]

rncdu ~                       print the totals of your home directory
rncdu -x /                    stay on the root filesystem
rncdu -o usage.json ~         export, readable by ncdu -f
rncdu -f usage.json           read an export made by rncdu or ncdu
rncdu --exclude node_modules  leave items out (repeatable)
```

Sizes match `ncdu` and `du`: hardlinks are counted once per directory. Data shared
between files on btrfs, such as reflinks and snapshots, is counted for every file.

Unlike ncdu, `/proc`, `/sys` and similar filesystems are left out by default. Use
`--include-kernfs` to include them. On btrfs every subvolume counts as a filesystem
of its own, so `-x /` also leaves out subvolumes such as `/home`.

## Development

```
cargo test                         skips the comparison with ncdu if it is not installed
RNCDU_REQUIRE_NCDU=1 cargo test    fails instead of skipping
scripts/bench.py BINARY DIR        compares speed and memory with ncdu

Static binary:
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl
```
