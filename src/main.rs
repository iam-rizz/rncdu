use clap::Parser;
use rncdu::cli::Cli;
use rncdu::exclude::Exclude;
use rncdu::export;
use rncdu::format::{count, size};
use rncdu::scan::{ScanOptions, scan_to_tree};
use rncdu::tree::Tree;
use std::error::Error;
use std::fs::File;
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

fn main() -> ExitCode {
    match run(&Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("rncdu: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: &Cli) -> Result<(), Box<dyn Error>> {
    let tree = match &cli.import {
        Some(path) => import(path)?,
        None => scan(cli)?,
    };
    if tree.error_count() > 0 {
        eprintln!(
            "rncdu: items that could not be read: {}",
            count(tree.error_count())
        );
    }
    match &cli.export {
        Some(path) if path.as_os_str() == "-" => {
            export::write(&tree, &mut io::stdout().lock())?;
        }
        Some(path) => {
            export::write_file(&tree, path).map_err(|err| format!("{}: {err}", path.display()))?;
        }
        None => summary(&tree)?,
    }
    Ok(())
}

fn import(path: &Path) -> Result<Tree, String> {
    let result = if path.as_os_str() == "-" {
        export::read(io::stdin().lock())
    } else {
        let file = File::open(path).map_err(|err| format!("{}: {err}", path.display()))?;
        export::read(file)
    };
    result.map_err(|err| format!("{}: {err}", path.display()))
}

fn scan(cli: &Cli) -> Result<Tree, Box<dyn Error>> {
    let mut options = ScanOptions {
        one_file_system: cli.one_file_system,
        include_kernfs: cli.include_kernfs,
        exclude: Exclude::new(&cli.exclude)?,
        ..ScanOptions::default()
    };
    if let Some(threads) = cli.threads {
        options.threads = threads;
    }

    let show = io::stderr().is_terminal();
    let mut last = Instant::now();
    let result = scan_to_tree(&cli.path, options, |tree| {
        if show && last.elapsed() >= PROGRESS_INTERVAL {
            last = Instant::now();
            let total = size(tree.item(tree.root()).disk);
            eprint!(
                "\r\x1b[KScanning: {} items, {total}",
                count(tree.len() as u64)
            );
        }
    });
    if show {
        eprint!("\r\x1b[K");
    }
    result.map_err(|err| format!("{}: {err}", cli.path.display()).into())
}

fn summary(tree: &Tree) -> io::Result<()> {
    let root = tree.item(tree.root());
    let items = tree.dir(tree.root()).map_or(0, |dir| dir.items);
    let mut out = io::stdout().lock();
    writeln!(out, "Disk usage:    {}", size(root.disk))?;
    writeln!(out, "Apparent size: {}", size(root.apparent))?;
    writeln!(out, "Items:         {}", count(items))
}
