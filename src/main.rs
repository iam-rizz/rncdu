use clap::Parser;
use rncdu::cli::Cli;
use rncdu::exclude::Exclude;
use rncdu::format::{count, size};
use rncdu::platform::path_to_bytes;
use rncdu::scan::{self, ScanOptions, scan_to_tree};
use rncdu::tree::Tree;
use rncdu::ui::Ui;
use rncdu::ui::list::SizeKind;
use rncdu::{app, export};
use std::env;
use std::error::Error;
use std::fs::File;
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

fn main() -> ExitCode {
    app::exit_on_panic();
    match run(&Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("rncdu: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: &Cli) -> Result<(), Box<dyn Error>> {
    if cli.export.is_none() && is_interactive() {
        return browse(cli);
    }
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

/// Without a terminal, for example in a pipe, a summary is printed instead.
fn is_interactive() -> bool {
    io::stdout().is_terminal() && env::var_os("TERM").is_none_or(|term| term != "dumb")
}

fn browse(cli: &Cli) -> Result<(), Box<dyn Error>> {
    let look = app::look(cli.theme, cli.ascii, |name| env::var(name).ok());
    let size = if cli.apparent_size {
        SizeKind::Apparent
    } else {
        SizeKind::Disk
    };
    let (tree, scan) = match &cli.import {
        Some(path) => (import(path)?, None),
        None => {
            let scan = scan::start(&cli.path, options(cli)?)
                .map_err(|err| format!("{}: {err}", cli.path.display()))?;
            let tree = Tree::new(&path_to_bytes(&scan.root_path), &scan.root)?;
            (tree, Some(scan))
        }
    };
    let mut ui = Ui::new(&tree, look, size);
    if cli.read_only {
        ui.set_read_only();
    }
    if scan.is_some() {
        let home = env::var_os("HOME").and_then(|home| Path::new(&home).canonicalize().ok());
        ui.set_home(home.map(|home| path_to_bytes(&home).into_owned()));
    } else {
        ui.set_imported();
    }
    Ok(app::run(tree, scan, ui, !cli.no_mouse)?)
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

fn options(cli: &Cli) -> Result<ScanOptions, Box<dyn Error>> {
    let mut options = ScanOptions {
        one_file_system: cli.one_file_system,
        include_kernfs: cli.include_kernfs,
        exclude: Exclude::new(&cli.exclude)?,
        ..ScanOptions::default()
    };
    if let Some(threads) = cli.threads {
        options.threads = threads;
    }
    Ok(options)
}

fn scan(cli: &Cli) -> Result<Tree, Box<dyn Error>> {
    let show = io::stderr().is_terminal();
    let mut last = Instant::now();
    let result = scan_to_tree(&cli.path, options(cli)?, |tree| {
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
