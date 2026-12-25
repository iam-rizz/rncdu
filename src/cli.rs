use crate::ui::theme::ThemeName;
use clap::Parser;
use std::num::NonZeroUsize;
use std::path::PathBuf;

/// Interactive disk usage analyzer for the terminal.
#[derive(Debug, Parser)]
#[command(version)]
pub struct Cli {
    /// Directory to scan
    #[arg(default_value = ".", conflicts_with = "import")]
    pub path: PathBuf,

    /// Stay on the filesystem of the scanned directory
    #[arg(short = 'x', long)]
    pub one_file_system: bool,

    /// Exclude items that match PATTERN (repeatable)
    #[arg(long, value_name = "PATTERN")]
    pub exclude: Vec<String>,

    /// Include Linux pseudo filesystems such as /proc and /sys
    #[arg(long)]
    pub include_kernfs: bool,

    /// Number of scan threads [default: one per CPU, fewer on hard disks]
    #[arg(short, long, value_name = "N")]
    pub threads: Option<NonZeroUsize>,

    /// Export to FILE in ncdu's JSON format, "-" for standard output
    #[arg(short = 'o', value_name = "FILE")]
    pub export: Option<PathBuf>,

    /// Import FILE instead of scanning, "-" for standard input
    #[arg(short = 'f', value_name = "FILE")]
    pub import: Option<PathBuf>,

    /// Turn deleting off
    #[arg(short = 'r', long, overrides_with = "read_only")]
    pub read_only: bool,

    /// Start with apparent sizes instead of disk usage
    #[arg(long)]
    pub apparent_size: bool,

    /// Colors of the interface
    #[arg(long, value_enum, default_value_t = ThemeName::Dark)]
    pub theme: ThemeName,

    /// Draw lines and bars with ASCII characters
    #[arg(long)]
    pub ascii: bool,

    /// Leave the mouse to the terminal, for example to select text
    #[arg(long)]
    pub no_mouse: bool,
}
