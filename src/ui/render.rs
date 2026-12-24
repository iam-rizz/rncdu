//! Draws the interface.

use super::Ui;
use super::list::{SizeKind, SortKey};
use super::text::{bar, clean, fit, width, wrap};
use crate::format::{ago, count, size};
use crate::tree::{Flags, Item, Kind, NodeId, Tree};
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;
use ratatui::symbols::border;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Widget};

const MIN_WIDTH: u16 = 40;
const MIN_HEIGHT: u16 = 10;
const PANEL_WIDTH: u16 = 34;
/// Terminals at least this wide show the detail panel beside the list.
const PANEL_FROM: u16 = 100;
/// Terminals at least this wide show bars.
const BAR_FROM: usize = 60;
/// Header, footer and the two lines that separate them from the list.
const CHROME: u16 = 4;

struct Symbols {
    horizontal: &'static str,
    vertical: &'static str,
    down: &'static str,
    up: &'static str,
    border: border::Set<'static>,
    ellipsis: &'static str,
    dot: &'static str,
    enter: &'static str,
    left: &'static str,
    spinner: &'static [&'static str],
}

const UNICODE: Symbols = Symbols {
    horizontal: "─",
    vertical: "│",
    down: "┬",
    up: "┴",
    border: border::PLAIN,
    ellipsis: "…",
    dot: "·",
    enter: "↵",
    left: "←",
    spinner: &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"],
};

const ASCII: Symbols = Symbols {
    horizontal: "-",
    vertical: "|",
    down: "+",
    up: "+",
    border: border::Set {
        top_left: "+",
        top_right: "+",
        bottom_left: "+",
        bottom_right: "+",
        vertical_left: "|",
        vertical_right: "|",
        horizontal_top: "-",
        horizontal_bottom: "-",
    },
    ellipsis: "~",
    dot: "-",
    enter: "Enter",
    left: "Left",
    spinner: &["|", "/", "-", "\\"],
};

pub(super) fn draw(ui: &mut Ui, tree: &Tree, now: i64, frame: &mut Frame<'_>) {
    let area = frame.area();
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        let hint = format!("rncdu needs {MIN_WIDTH}x{MIN_HEIGHT}");
        center(frame.buffer_mut(), area, &["Terminal too small", &hint]);
        ui.list_area = Rect::ZERO;
        return;
    }

    let mut view = View::new(ui, tree, now);
    let (status, cursor) = view.status(area.width.into());
    // At least 4 rows, because there are never more than 2 status lines.
    let height = area.height - CHROME - status.len() as u16;
    let bottom = 2 + height;

    ui.wide = area.width >= PANEL_FROM;
    let panel = ui.wide && ui.panel;
    let list_width = if panel {
        area.width - PANEL_WIDTH - 1
    } else {
        area.width
    };
    ui.list_area = Rect::new(0, 2, list_width, height);
    ui.list.set_height(height.into());
    let overlay_width = PANEL_WIDTH + 2;
    ui.overlay_area = if ui.overlay && !ui.wide {
        Rect::new(area.width - overlay_width, 1, overlay_width, height + 2)
    } else {
        Rect::ZERO
    };

    view = View::new(ui, tree, now);
    let buf = frame.buffer_mut();
    let full = usize::from(area.width);
    line(buf, 0, 0, &view.header(full));
    view.rules(buf, area.width, bottom, panel.then_some(list_width));
    view.rows(buf, ui.list_area);
    if panel {
        let inner = Rect::new(list_width + 2, 2, PANEL_WIDTH - 2, height);
        view.details(buf, inner);
    }
    for (at, text) in status.iter().enumerate() {
        line(buf, 0, bottom + 1 + at as u16, text);
    }
    line(buf, 0, area.height - 1, &view.footer(full));

    if !ui.overlay_area.is_empty() {
        let inner = view.window(buf, ui.overlay_area, "Details");
        view.details(buf, inner);
    }
    if ui.help {
        view.help(buf, area);
    } else if let Some(column) = cursor {
        let row = bottom + status.len() as u16;
        frame.set_cursor_position(Position::new(column.min(area.width - 1), row));
    }
}

/// Which columns fit beside the name.
struct Columns {
    name: usize,
    size: bool,
    /// The value that the list is sorted by, when it is not the size or the name.
    extra: Option<SortKey>,
    percent: bool,
    bar: usize,
}

impl Columns {
    const SIZE: usize = 10;
    const EXTRA: usize = 14;
    const PERCENT: usize = 4;

    fn new(width: usize, sort: SortKey) -> Self {
        let extra = matches!(sort, SortKey::Items | SortKey::Modified).then_some(sort);
        let (size, percent, bar) = match (width, extra) {
            (..BAR_FROM, None) => (true, true, 0),
            (..BAR_FROM, Some(_)) => (false, false, 0),
            (..80, None) => (true, true, 10),
            (..80, Some(_)) => (true, false, 0),
            (..110, _) => (true, true, 14),
            _ => (true, true, 20),
        };
        // Marker, flag and the spaces around them, and one space at the end.
        let mut used = 3 + 3 + 1;
        for (shown, columns) in [
            (size, Self::SIZE),
            (extra.is_some() && !size, Self::EXTRA),
            (extra.is_some() && size, Self::EXTRA + 2),
            (percent, Self::PERCENT + 2),
            (bar > 0, bar + 1),
        ] {
            used += if shown { columns } else { 0 };
        }
        Columns {
            name: width.saturating_sub(used),
            size,
            extra,
            percent,
            bar,
        }
    }
}

struct View<'a> {
    ui: &'a Ui,
    tree: &'a Tree,
    now: i64,
    symbols: &'static Symbols,
}

impl<'a> View<'a> {
    fn new(ui: &'a Ui, tree: &'a Tree, now: i64) -> Self {
        let symbols = if ui.look.ascii { &ASCII } else { &UNICODE };
        View {
            ui,
            tree,
            now,
            symbols,
        }
    }

    fn text(&self, name: &[u8]) -> String {
        clean(name, self.ui.look.ascii_names)
    }

    fn fit(&self, text: &str, max: usize) -> String {
        fit(text, max, self.symbols.ellipsis)
    }

    fn name(&self, item: &Item<'_>) -> String {
        let mut name = self.text(item.name);
        if item.kind == Kind::Dir && !name.ends_with('/') {
            name.push('/');
        }
        name
    }

    fn path(&self, path: &[u8]) -> String {
        match &self.ui.home {
            Some(home) => match path.strip_prefix(home.as_slice()) {
                Some(rest) if rest.is_empty() || rest.starts_with(b"/") => {
                    format!("~{}", self.text(rest))
                }
                _ => self.text(path),
            },
            None => self.text(path),
        }
    }

    fn header(&self, full: usize) -> Line<'static> {
        let theme = &self.ui.look.theme;
        let dir = self.ui.list.dir();
        let item = self.tree.item(dir);
        let items = self.tree.dir(dir).map_or(0, |dir| dir.items);
        let total = size(self.ui.list.size().of(&item));
        let items = format!("  {} items ", count(items));

        let title = if full < BAR_FROM { " " } else { " rncdu  " };
        let imported = if self.ui.imported { "  imported" } else { "" };
        let used = width(title) + width(imported) + 2 + width(&total) + width(&items);
        let path = self.fit(&self.path(&self.tree.path(dir)), full.saturating_sub(used));
        let gap = full.saturating_sub(used + width(&path)) + 2;
        Line::from(vec![
            Span::styled(title, theme.accent),
            Span::styled(path, theme.text),
            Span::styled(imported, theme.muted),
            Span::raw(" ".repeat(gap)),
            Span::styled(total, theme.text),
            Span::styled(items, theme.muted),
        ])
    }

    /// The lines above and below the list. The upper one names the order.
    fn rules(&self, buf: &mut Buffer, full: u16, bottom: u16, panel: Option<u16>) {
        let theme = &self.ui.look.theme;
        let rule = self.symbols.horizontal.repeat(full.into());
        for y in [1, bottom] {
            buf.set_string(0, y, &rule, theme.muted);
        }
        if let Some(x) = panel {
            buf.set_string(x, 1, self.symbols.down, theme.muted);
            buf.set_string(x, bottom, self.symbols.up, theme.muted);
            for y in 2..bottom {
                buf.set_string(x, y, self.symbols.vertical, theme.muted);
            }
        }

        let list = &self.ui.list;
        let kind = match list.size() {
            SizeKind::Disk => "Disk usage",
            SizeKind::Apparent => "Apparent size",
        };
        let order = match (list.sort(), list.is_reversed()) {
            (SortKey::Size, false) => "largest first",
            (SortKey::Size, true) => "smallest first",
            (SortKey::Name, false) => "A to Z",
            (SortKey::Name, true) => "Z to A",
            (SortKey::Items, false) => "most items first",
            (SortKey::Items, true) => "fewest items first",
            (SortKey::Modified, false) => "newest first",
            (SortKey::Modified, true) => "oldest first",
        };
        let label = format!(" {kind} {} {order} ", self.symbols.dot);
        buf.set_string(1, 1, &label, theme.muted);

        let errors = self.tree.error_count();
        if errors > 0 {
            let plural = if errors == 1 { "" } else { "s" };
            let text = format!(" {} item{plural} not readable ", count(errors));
            let end = usize::from(panel.unwrap_or(full)) - 1;
            if width(&label) + width(&text) + 2 <= end {
                buf.set_string((end - width(&text)) as u16, 1, &text, theme.warn);
            }
        }
    }

    fn rows(&self, buf: &mut Buffer, area: Rect) {
        let list = &self.ui.list;
        if list.rows().is_empty() {
            let lines = self.empty();
            let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
            center(buf, area, &lines);
            return;
        }
        let columns = Columns::new(area.width.into(), list.sort());
        let visible = list.rows().iter().enumerate().skip(list.offset());
        for (y, (at, &id)) in (area.y..area.bottom()).zip(visible) {
            line(buf, 0, y, &self.row(id, at == list.cursor(), &columns));
            if at == list.cursor() {
                let row = Rect::new(0, y, area.width, 1);
                buf.set_style(row, self.ui.look.theme.selection);
            }
        }
    }

    fn row(&self, id: NodeId, selected: bool, columns: &Columns) -> Line<'static> {
        let theme = &self.ui.look.theme;
        let item = self.tree.item(id);
        let counted = !item.flags.is_uncounted();
        let text = if counted { theme.text } else { theme.muted };
        let name_style = if counted && item.kind == Kind::Dir {
            theme.dir
        } else {
            text
        };
        let (flag, flag_style) = self.flag(&item);
        let value = self.ui.list.size().of(&item);

        let name = self.fit(&self.name(&item), columns.name);
        let gap = columns.name.saturating_sub(width(&name));
        let mut spans = vec![
            Span::styled(if selected { " > " } else { "   " }, theme.accent),
            Span::styled(name, name_style),
            Span::raw(" ".repeat(gap + 1)),
            Span::styled(flag, flag_style),
            Span::raw(" "),
        ];
        let mut cell = |text: String, columns: usize, style: Style| {
            spans.push(Span::styled(format!("{text:>columns$}"), style));
        };
        // A size of 0 would be wrong for an item that was not counted.
        let or_dash = |text: String| if counted { text } else { "-".to_owned() };
        if columns.size {
            cell(or_dash(size(value)), Columns::SIZE, text);
        }
        if let Some(key) = columns.extra {
            let value = match key {
                SortKey::Modified => item.mtime.map(|then| ago(self.now, then)),
                _ => self.tree.dir(id).map(|dir| count(dir.items)),
            };
            let columns = Columns::EXTRA + if columns.size { 2 } else { 0 };
            cell(value.unwrap_or_default(), columns, theme.muted);
        }
        if columns.percent {
            let whole = self.ui.list.size().of(&self.tree.item(self.ui.list.dir()));
            let text = if counted {
                percent(value, whole)
            } else {
                String::new()
            };
            cell(text, Columns::PERCENT + 2, theme.muted);
        }
        if columns.bar > 0 {
            let ascii = self.ui.look.ascii;
            let bar = bar(value, self.ui.list.largest(), columns.bar, ascii);
            spans.push(Span::styled(format!(" {bar}"), theme.accent));
        }
        Line::from(spans)
    }

    /// One character that says what is special about an item. The same as in ncdu.
    fn flag(&self, item: &Item<'_>) -> (&'static str, Style) {
        let theme = &self.ui.look.theme;
        let has = |flag| item.flags.contains(flag);
        if has(Flags::READ_ERROR) {
            ("!", theme.warn)
        } else if has(Flags::SUB_ERROR) {
            (".", theme.warn)
        } else if has(Flags::EXCLUDED) {
            ("<", theme.muted)
        } else if has(Flags::OTHER_FS) {
            (">", theme.muted)
        } else if has(Flags::KERNFS) {
            ("^", theme.muted)
        } else if has(Flags::HARDLINK) {
            ("H", theme.muted)
        } else if item.kind == Kind::Other {
            ("@", theme.muted)
        } else {
            (" ", theme.muted)
        }
    }

    /// Why there are no rows, and what to do about it.
    fn empty(&self) -> Vec<String> {
        let list = &self.ui.list;
        let dir = self.tree.item(list.dir());
        if list.total() > 0 {
            let room = usize::from(MIN_WIDTH) - 16;
            let filter = self.fit(&self.text(list.filter().as_bytes()), room);
            return vec![
                format!("No match for '{filter}'"),
                "Esc clears the filter".to_owned(),
            ];
        }
        let reason = if dir.flags.contains(Flags::READ_ERROR) {
            "Cannot read this directory"
        } else if self.ui.progress.is_some() {
            "Nothing here yet"
        } else {
            "Empty directory"
        };
        let mut lines = vec![reason.to_owned()];
        if self.tree.parent(list.dir()).is_some() {
            lines.push(format!("{} goes back up", self.symbols.left));
        }
        lines
    }

    fn details(&self, buf: &mut Buffer, area: Rect) {
        let theme = &self.ui.look.theme;
        let id = self.ui.subject();
        let item = self.tree.item(id);
        let columns = usize::from(area.width);
        let counted = !item.flags.is_uncounted();
        let mut lines = Vec::new();

        let name = self.fit(&self.name(&item), columns * 3);
        let style = if item.kind == Kind::Dir {
            theme.dir
        } else {
            theme.text
        };
        for part in wrap(&name, columns) {
            lines.push(Line::styled(part, style));
        }

        let mut pair = |label: &'static str, value: String| {
            let gap = columns.saturating_sub(width(label) + width(&value));
            lines.push(Line::from(vec![
                Span::styled(label, theme.muted),
                Span::raw(" ".repeat(gap)),
                Span::styled(value, theme.text),
            ]));
        };
        if counted {
            pair("Disk", size(item.disk));
            pair("Apparent", size(item.apparent));
            if let Some(dir) = self.tree.dir(id) {
                pair("Items", count(dir.items));
            }
        }
        if let Some(then) = item.mtime {
            pair("Modified", ago(self.now, then));
        }
        if item.flags.contains(Flags::HARDLINK) {
            pair("Links", count(self.tree.nlink(id).into()));
        }
        if item.kind == Kind::Other {
            pair("Type", "link or special file".to_owned());
        }

        for note in self.notes(id, &item) {
            lines.push(Line::default());
            for part in wrap(&note, columns) {
                lines.push(Line::styled(part, theme.warn));
            }
        }

        if let Some(largest) = self.ui.largest.as_ref().filter(|l| !l.items.is_empty()) {
            lines.push(Line::default());
            lines.push(Line::styled("Largest inside", theme.muted));
            for &id in &largest.items {
                let item = self.tree.item(id);
                let value = size(self.ui.list.size().of(&item));
                let room = columns.saturating_sub(width(&value) + 2);
                let name = self.fit(&self.name(&item), room);
                let gap = columns.saturating_sub(1 + width(&name) + width(&value));
                let style = if item.kind == Kind::Dir {
                    theme.dir
                } else {
                    theme.text
                };
                lines.push(Line::from(vec![
                    Span::raw(" "),
                    Span::styled(name, style),
                    Span::raw(" ".repeat(gap)),
                    Span::styled(value, theme.text),
                ]));
            }
        }
        for (y, text) in (area.y..area.bottom()).zip(&lines) {
            buf.set_line(area.x, y, text, area.width);
        }
    }

    /// Explains the flags of an item.
    fn notes(&self, id: NodeId, item: &Item<'_>) -> Vec<String> {
        let mut notes = Vec::new();
        if item.flags.contains(Flags::READ_ERROR) {
            notes.push(match self.tree.error_code(id) {
                Some(code) => {
                    let reason = std::io::Error::from_raw_os_error(code).to_string();
                    let reason = reason.split(" (os error").next().unwrap_or_default();
                    format!("Not readable: {reason}")
                }
                None => "Not readable".to_owned(),
            });
        }
        for (flag, note) in [
            (
                Flags::SUB_ERROR,
                "Some items inside could not be read, so the size may be too small",
            ),
            (Flags::EXCLUDED, "Matches an exclude pattern, not counted"),
            (Flags::OTHER_FS, "On another filesystem, not counted"),
            (Flags::KERNFS, "Kernel filesystem, not counted"),
        ] {
            if item.flags.contains(flag) {
                notes.push(note.to_owned());
            }
        }
        notes
    }

    /// The lines between list and footer, and the column of the text cursor, which
    /// belongs to the last of them.
    fn status(&self, full: usize) -> (Vec<Line<'static>>, Option<u16>) {
        let theme = &self.ui.look.theme;
        let mut lines = Vec::new();
        if let Some(progress) = &self.ui.progress {
            let root = self.tree.root();
            let items = self.tree.dir(root).map_or(0, |dir| dir.items);
            let total = size(self.ui.list.size().of(&self.tree.item(root)));
            let spinner = self.symbols.spinner[progress.frame % self.symbols.spinner.len()];
            let text = format!(" Scanning  {} items  {total}  ", count(items));
            let used = 1 + width(spinner) + width(&text) + 1;
            let path = self.fit(&self.path(&progress.path), full.saturating_sub(used));
            lines.push(Line::from(vec![
                Span::styled(format!(" {spinner}"), theme.accent),
                Span::styled(text, theme.text),
                Span::styled(path, theme.muted),
            ]));
        } else if let Some(message) = &self.ui.message {
            let text = self.fit(message, full.saturating_sub(2));
            lines.push(Line::styled(format!(" {text}"), theme.warn));
        }

        let list = &self.ui.list;
        let mut cursor = None;
        if self.ui.editing || !list.filter().is_empty() {
            let label = " Filter: ";
            let found = format!(
                "  {} of {}",
                count(list.rows().len() as u64),
                count(list.total() as u64)
            );
            let room = full.saturating_sub(width(label) + width(&found) + 1);
            let filter = self.fit(&self.text(list.filter().as_bytes()), room);
            if self.ui.editing {
                cursor = Some((width(label) + width(&filter)) as u16);
            }
            lines.push(Line::from(vec![
                Span::styled(label, theme.accent),
                Span::styled(filter, theme.text),
                Span::styled(found, theme.muted),
            ]));
        }
        (lines, cursor)
    }

    fn footer(&self, full: usize) -> Line<'static> {
        let theme = &self.ui.look.theme;
        let (enter, left) = (self.symbols.enter, self.symbols.left);
        // The number is the order in which hints are given up when space runs out.
        let hints: &[(u8, &'static str, &'static str)] = if self.ui.editing {
            &[(0, enter, "keep"), (0, "Esc", "clear")]
        } else {
            &[
                (0, enter, "open"),
                (0, left, "up"),
                (1, "/", "filter"),
                (2, "s n C M", "sort"),
                (4, "a", "size type"),
                (3, "i", "details"),
                (0, "?", "help"),
                (0, "q", "quit"),
            ]
        };
        let shown = |level: u8| hints.iter().filter(move |hint| hint.0 <= level);
        let needed = |level: u8| -> usize {
            shown(level)
                .map(|(_, key, label)| width(key) + width(label) + 3)
                .sum()
        };
        let level = (0..=4).rev().find(|&l| needed(l) <= full).unwrap_or(0);
        let mut spans = Vec::new();
        for (_, key, label) in shown(level) {
            spans.push(Span::styled(format!(" {key}"), theme.text));
            spans.push(Span::styled(format!(" {label} "), theme.muted));
        }
        Line::from(spans)
    }

    fn help(&self, buf: &mut Buffer, area: Rect) {
        let theme = &self.ui.look.theme;
        let (enter, left) = (self.symbols.enter, self.symbols.left);
        let open = format!("{enter} l");
        let up = format!("{left} h");
        let keys: [(&str, &str); 11] = [
            (&open, "open the directory"),
            (&up, "go back up"),
            ("j k", "move, also with arrows and PgUp PgDn"),
            ("s n", "sort by size or name"),
            ("C M", "sort by item count or time"),
            ("", "the same key again reverses the order"),
            ("a", "disk usage or apparent size"),
            ("/", "filter by name, Esc shows all again"),
            ("i", "show or hide the details"),
            ("?", "this help"),
            ("q", "quit"),
        ];
        let flags: [(&str, &str); 7] = [
            ("!", "could not be read"),
            (".", "something inside could not be read"),
            ("<", "matches an exclude pattern"),
            (">", "on another filesystem"),
            ("^", "kernel filesystem"),
            ("H", "hardlink, counted once per directory"),
            ("@", "link or special file"),
        ];

        let entry = |key: &str, text: &str| {
            Line::from(vec![
                Span::styled(format!("{key:<8}"), theme.accent),
                Span::styled(text.to_owned(), theme.text),
            ])
        };
        let mut lines: Vec<_> = keys.iter().map(|(key, text)| entry(key, text)).collect();
        lines.push(Line::default());
        lines.extend(flags.iter().map(|(flag, text)| entry(flag, text)));

        let columns = area.width.min(50);
        let rows = area.height.min(lines.len() as u16 + 2);
        let window = Rect::new(
            (area.width - columns) / 2,
            (area.height - rows) / 2,
            columns,
            rows,
        );
        let inner = self.window(buf, window, "Help");
        for (y, text) in (inner.y..inner.bottom()).zip(&lines) {
            buf.set_line(inner.x, y, text, inner.width);
        }
    }

    /// Draws an empty window and returns the area inside it.
    fn window(&self, buf: &mut Buffer, area: Rect, title: &'static str) -> Rect {
        let theme = &self.ui.look.theme;
        Clear.render(area, buf);
        Block::bordered()
            .border_set(self.symbols.border)
            .border_style(theme.muted)
            .title(Span::styled(format!(" {title} "), theme.accent))
            .render(area, buf);
        Rect::new(area.x + 2, area.y + 1, area.width - 4, area.height - 2)
    }
}

fn line(buf: &mut Buffer, x: u16, y: u16, text: &Line<'_>) {
    buf.set_line(x, y, text, buf.area.width - x);
}

fn center(buf: &mut Buffer, area: Rect, lines: &[&str]) {
    let top = area.y + area.height.saturating_sub(lines.len() as u16) / 2;
    for (y, text) in (top..area.bottom()).zip(lines) {
        let x = area.x + area.width.saturating_sub(width(text) as u16) / 2;
        buf.set_stringn(x, y, text, area.width.into(), Style::new());
    }
}

fn percent(value: u64, whole: u64) -> String {
    if whole == 0 || value == 0 {
        return "0%".to_owned();
    }
    let share = value as f64 / whole as f64 * 100.0;
    if share < 1.0 {
        "<1%".to_owned()
    } else {
        format!("{share:.0}%")
    }
}
