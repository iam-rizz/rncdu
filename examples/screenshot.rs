//! Draws the interface with made-up data and prints it as an SVG image:
//! cargo run --example screenshot > assets/screenshot.svg

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::{Buffer, Cell};
use ratatui::style::{Color, Modifier};
use rncdu::tree::{Flags, Kind, Meta, NodeId, Tree};
use rncdu::ui::list::SizeKind;
use rncdu::ui::theme::{Theme, ThemeName};
use rncdu::ui::{Look, Ui};
use std::error::Error;

const COLUMNS: u16 = 100;
const ROWS: u16 = 17;
/// Size of one character, and the space around all of them.
const CELL: (f64, f64) = (8.4, 19.0);
const PADDING: f64 = 14.0;
const BACKGROUND: &str = "#14191f";
const NOW: i64 = 1_800_000_000;
const DAY: i64 = 86_400;

fn main() -> Result<(), Box<dyn Error>> {
    let tree = tree()?;
    let look = Look {
        theme: Theme::new(ThemeName::Dark, true),
        ascii: false,
        ascii_names: false,
    };
    let mut ui = Ui::new(&tree, look, SizeKind::Disk);
    ui.set_home(Some(b"/home/demo".to_vec()));
    let mut terminal = Terminal::new(TestBackend::new(COLUMNS, ROWS))?;
    terminal.draw(|frame| ui.draw(&tree, NOW, frame))?;
    println!("{}", svg(terminal.backend().buffer()));
    Ok(())
}

fn tree() -> Result<Tree, Box<dyn Error>> {
    let mut tree = Tree::new(b"/home/demo", &meta(Kind::Dir, 0, 0))?;
    let root = tree.root();
    let mut dir = |name: &str, days, items: &[(&str, u64)]| -> Result<NodeId, Box<dyn Error>> {
        let id = tree.add(root, name.as_bytes(), &meta(Kind::Dir, 0, days))?;
        for &(name, size) in items {
            let inner = tree.add(id, name.as_bytes(), &meta(Kind::Dir, 0, days))?;
            for part in 0..size.min(400) {
                let file = meta(Kind::File, size * 1024 * 1024 / size.min(400), days);
                tree.add(inner, format!("{part}").as_bytes(), &file)?;
            }
        }
        Ok(id)
    };
    dir(
        "Projects",
        0,
        &[
            ("webshop", 14_840),
            ("game-engine", 11_120),
            ("thesis", 4_410),
            ("dotfiles", 730),
            ("scripts", 96),
            ("notes", 12),
        ],
    )?;
    dir("Videos", 34, &[("Holiday 2026", 18_200), ("Talks", 6_300)])?;
    let cache = dir(".cache", 0, &[("browser", 5_900), ("packages", 5_100)])?;
    dir("Pictures", 3, &[("Camera", 6_700), ("Wallpapers", 820)])?;
    dir("Music", 210, &[("Albums", 4_950)])?;
    dir(".local", 1, &[("share", 2_730)])?;
    dir("Documents", 6, &[("Scans", 1_240)])?;
    dir(".config", 2, &[("editor", 310)])?;
    if let Some(inside) = tree.first_child(cache) {
        tree.mark_error(inside, None);
    }
    for (name, size, days) in [("debian-13.iso", 3_890, 61), ("backup.tar.zst", 2_210, 12)] {
        let file = meta(Kind::File, size * 1024 * 1024, days);
        tree.add(root, name.as_bytes(), &file)?;
    }
    let excluded = Meta {
        flags: Flags::EXCLUDED,
        ..meta(Kind::Dir, 0, 90)
    };
    tree.add(root, b"nas", &excluded)?;
    Ok(tree)
}

fn meta(kind: Kind, disk: u64, days: i64) -> Meta {
    Meta {
        disk,
        apparent: disk - disk / 40,
        mtime: Some(NOW - days * DAY - 7200),
        ..Meta::new(kind)
    }
}

fn svg(buffer: &Buffer) -> String {
    let (width, height) = CELL;
    let full = (
        f64::from(COLUMNS) * width + 2.0 * PADDING,
        f64::from(ROWS) * height + 2.0 * PADDING,
    );
    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {:.0} {:.0}\" role=\"img\" \
         aria-label=\"rncdu showing the largest directories of a home directory\">\n\
         <rect width=\"100%\" height=\"100%\" rx=\"8\" fill=\"{BACKGROUND}\"/>\n\
         <g font-family=\"ui-monospace,SFMono-Regular,Menlo,Consolas,'DejaVu Sans Mono',monospace\" \
         font-size=\"14\" xml:space=\"preserve\">\n",
        full.0, full.1
    );
    for (y, row) in buffer.content.chunks(COLUMNS.into()).enumerate() {
        let top = PADDING + y as f64 * height;
        let mut start = 0;
        for run in
            row.chunk_by(|a, b| a.style() == b.style() && shape(a).is_none() && shape(b).is_none())
        {
            let left = PADDING + start as f64 * width;
            start += run.len();
            draw(&mut out, run, left, top);
        }
    }
    out + "</g>\n</svg>"
}

/// Draws cells that have the same style.
fn draw(out: &mut String, run: &[Cell], left: f64, top: f64) {
    let (width, height) = CELL;
    let columns = run.len() as f64 * width;
    let cell = &run[0];
    if cell.bg != Color::Reset {
        // A little wider, so that no gap shows between two backgrounds.
        *out += &rect((left, top), (columns + 0.3, height), &hex(cell.bg));
    }
    let color = hex(cell.fg);
    if let Some((x, y, w, h)) = shape(cell) {
        let at = (left + x * width, top + y * height);
        *out += &rect(at, (w * width, h * height), &color);
        if matches!(cell.symbol(), "┬" | "┴") {
            let y = if cell.symbol() == "┬" { 0.5 } else { 0.0 };
            *out += &rect(
                (left + 0.44 * width, top + y * height),
                (0.12 * width, 0.5 * height),
                &color,
            );
        }
        return;
    }
    let text: String = run.iter().map(Cell::symbol).collect();
    let trimmed = text.trim_start();
    if trimmed.trim_end().is_empty() {
        return;
    }
    let skipped = text.len() - trimmed.len();
    let trimmed = trimmed.trim_end();
    let bold = if cell.modifier.contains(Modifier::BOLD) {
        " font-weight=\"bold\""
    } else {
        ""
    };
    let escaped = trimmed.replace('&', "&amp;").replace('<', "&lt;");
    *out += &format!(
        "<text x=\"{:.1}\" y=\"{:.1}\" textLength=\"{:.1}\" fill=\"{color}\"{bold}>{escaped}</text>\n",
        left + skipped as f64 * width,
        top + 0.72 * height,
        trimmed.chars().count() as f64 * width,
    );
}

/// Lines and bars as x, y, width and height relative to the cell. Fonts draw them with
/// gaps in between.
fn shape(cell: &Cell) -> Option<(f64, f64, f64, f64)> {
    let part = "▏▎▍▌▋▊▉█"
        .chars()
        .position(|c| cell.symbol().starts_with(c));
    match cell.symbol() {
        "─" | "┬" | "┴" => Some((0.0, 0.48, 1.03, 0.05)),
        "│" => Some((0.44, 0.0, 0.12, 1.0)),
        _ => part.map(|part| (0.0, 0.18, (part + 1) as f64 / 8.0 + 0.02, 0.64)),
    }
}

fn rect((x, y): (f64, f64), (width, height): (f64, f64), color: &str) -> String {
    format!(
        "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{width:.1}\" height=\"{height:.1}\" fill=\"{color}\"/>\n"
    )
}

fn hex(color: Color) -> String {
    match color {
        Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
        _ => "#d8dee4".to_owned(),
    }
}
