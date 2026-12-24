#![allow(clippy::unwrap_used)]

use insta::assert_snapshot;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::style::{Color, Modifier};
use rncdu::tree::{Flags, Kind, Meta, NodeId, Tree};
use rncdu::ui::list::SizeKind;
use rncdu::ui::theme::{Theme, ThemeName};
use rncdu::ui::{Action, Look, Progress, Ui};

const GIB: u64 = 1 << 30;
const MIB: u64 = 1 << 20;
const NOW: i64 = 1_800_000_000;
const HOUR: i64 = 3600;

struct Screen {
    ui: Ui,
    tree: Tree,
    terminal: Terminal<TestBackend>,
}

impl Screen {
    fn new(tree: Tree, look: Look, width: u16, height: u16) -> Self {
        let ui = Ui::new(&tree, look, SizeKind::Disk);
        let terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let mut screen = Screen { ui, tree, terminal };
        screen.draw();
        screen
    }

    fn sized(width: u16, height: u16) -> Self {
        Self::new(demo(), look(ThemeName::Dark), width, height)
    }

    fn draw(&mut self) {
        let (ui, tree) = (&mut self.ui, &self.tree);
        self.terminal
            .draw(|frame| ui.draw(tree, NOW, frame))
            .unwrap();
    }

    fn event(&mut self, event: Event) -> Action {
        let action = self.ui.handle(&self.tree, &event);
        self.draw();
        action
    }

    fn press(&mut self, code: KeyCode) -> Action {
        self.event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
    }

    fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            self.press(KeyCode::Char(c));
        }
    }

    fn mouse(&mut self, kind: MouseEventKind, column: u16, row: u16) {
        self.event(Event::Mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }));
    }

    fn click(&mut self, column: u16, row: u16) {
        self.mouse(MouseEventKind::Down(MouseButton::Left), column, row);
    }

    fn lines(&self) -> Vec<String> {
        let buffer = self.terminal.backend().buffer();
        buffer
            .content
            .chunks(usize::from(buffer.area.width).max(1))
            .map(|row| {
                let mut line = String::new();
                let mut skip = 0;
                for cell in row {
                    if skip > 0 {
                        skip -= 1;
                        continue;
                    }
                    skip = rncdu::ui::text::width(cell.symbol()).saturating_sub(1);
                    line.push_str(cell.symbol());
                }
                line.trim_end().to_owned()
            })
            .collect()
    }

    fn text(&self) -> String {
        self.lines().join("\n")
    }

    /// The row with the marker.
    fn selected(&self) -> String {
        let lines = self.lines();
        let row = lines.iter().find(|line| line.starts_with(" > ")).unwrap();
        row.split_whitespace().nth(1).unwrap().to_owned()
    }
}

fn look(theme: ThemeName) -> Look {
    Look {
        theme: Theme::new(theme, true),
        ascii: false,
        ascii_names: false,
    }
}

fn meta(kind: Kind, disk: u64, age: i64) -> Meta {
    Meta {
        disk,
        apparent: disk + disk / 16,
        mtime: Some(NOW - age),
        ..Meta::new(kind)
    }
}

fn dir(age: i64) -> Meta {
    meta(Kind::Dir, 4096, age)
}

fn flagged(meta: Meta, flags: Flags) -> Meta {
    Meta { flags, ..meta }
}

fn child(tree: &Tree, name: &str) -> NodeId {
    tree.children(tree.root())
        .find(|&id| tree.item(id).name == name.as_bytes())
        .unwrap()
}

fn demo() -> Tree {
    let mut tree = Tree::new(b"/home/me/Documents", &dir(HOUR)).unwrap();
    let root = tree.root();
    let projects = tree.add(root, b"projects", &dir(2 * HOUR)).unwrap();
    for (name, size) in [
        ("rncdu", 18 * GIB + 205 * MIB),
        ("web", 12 * GIB + 410 * MIB),
        ("api", 9 * GIB + 921 * MIB),
        ("infra", 4 * GIB),
        ("mobile", 3 * GIB + 512 * MIB),
        ("tiny", MIB),
    ] {
        let id = tree.add(projects, name.as_bytes(), &dir(HOUR)).unwrap();
        tree.add(id, b"data", &meta(Kind::File, size, HOUR))
            .unwrap();
    }
    for (name, size) in [("videos", 31 * GIB + 700 * MIB), ("backup", 12 * GIB)] {
        let id = tree
            .add(root, name.as_bytes(), &dir(30 * 24 * HOUR))
            .unwrap();
        tree.add(id, b"data", &meta(Kind::File, size, HOUR))
            .unwrap();
    }
    let secret = tree.add(root, b"secret", &dir(HOUR)).unwrap();
    tree.mark_error(secret, Some(13));
    for (name, size) in [("notes.db", GIB + 100 * MIB), ("todo.md", 4096)] {
        tree.add(
            root,
            name.as_bytes(),
            &meta(Kind::File, size, 3 * 24 * HOUR),
        )
        .unwrap();
    }
    tree.add(root, b"node_modules", &flagged(dir(HOUR), Flags::EXCLUDED))
        .unwrap();
    tree
}

fn empty_tree() -> Tree {
    Tree::new(b"/tmp/empty", &dir(HOUR)).unwrap()
}

#[test]
fn wide() {
    assert_snapshot!(Screen::sized(120, 20).text());
}

#[test]
fn panel_starts_at_100_columns() {
    assert_snapshot!(Screen::sized(100, 14).text());
}

#[test]
fn standard() {
    assert_snapshot!(Screen::sized(80, 14).text());
}

#[test]
fn narrow() {
    assert_snapshot!(Screen::sized(50, 14).text());
}

#[test]
fn smallest() {
    assert_snapshot!(Screen::sized(40, 10).text());
}

#[test]
fn too_small() {
    for (width, height) in [(39, 20), (80, 9), (1, 1), (0, 0)] {
        let screen = Screen::sized(width, height);
        assert_eq!(
            screen.text().contains("Terminal too small"),
            width > 20,
            "{width}x{height}"
        );
    }
}

#[test]
fn every_size_draws_without_panic() {
    for width in 0..140 {
        for height in [0, 5, 10, 11, 25] {
            let mut screen = Screen::sized(width, height);
            screen.press(KeyCode::Char('i'));
            screen.press(KeyCode::Char('C'));
            screen.press(KeyCode::Char('?'));
        }
    }
}

#[test]
fn details_on_top_of_a_narrow_list() {
    let mut screen = Screen::sized(80, 24);
    screen.press(KeyCode::Char('i'));
    assert_snapshot!(screen.text());
    screen.press(KeyCode::Esc);
    assert!(!screen.text().contains("Details"));
}

#[test]
fn details_beside_the_list_can_be_hidden() {
    let mut screen = Screen::sized(120, 20);
    assert!(screen.text().contains("Largest inside"));
    screen.press(KeyCode::Char('i'));
    assert!(!screen.text().contains("Largest inside"));
}

#[test]
fn details_explain_problems() {
    let mut screen = Screen::sized(120, 20);
    screen.type_text("/secret");
    assert!(screen.text().contains("Not readable: Permission denied"));
    screen.press(KeyCode::Esc);
    screen.type_text("/node");
    assert!(screen.text().contains("Matches an exclude pattern"));
    assert!(!screen.text().contains("Apparent  "), "sizes are unknown");
}

#[test]
fn help() {
    let mut screen = Screen::sized(80, 24);
    screen.press(KeyCode::Char('?'));
    assert_snapshot!(screen.text());
    // Any key closes it, and does nothing else.
    assert_eq!(screen.press(KeyCode::Char('q')), Action::Continue);
    assert!(!screen.text().contains("Help"));
}

#[test]
fn ascii() {
    let look = Look {
        ascii: true,
        ..look(ThemeName::Dark)
    };
    let mut screen = Screen::new(demo(), look, 100, 14);
    screen.ui.set_progress(Some(Progress::default()));
    screen.draw();
    assert_snapshot!(screen.text());
    assert!(screen.text().is_ascii());
}

#[test]
fn scanning() {
    let mut screen = Screen::sized(80, 14);
    screen.ui.set_home(Some(b"/home/me".to_vec()));
    screen.ui.set_progress(Some(Progress {
        path: b"/home/me/Documents/projects/web/node_modules/a/very/long/path/to/some/directory"
            .to_vec(),
        frame: 3,
    }));
    screen.draw();
    assert_snapshot!(screen.text());
}

#[test]
fn filtering() {
    let mut screen = Screen::sized(80, 14);
    screen.type_text("/DB");
    assert_snapshot!(screen.text());
    screen.press(KeyCode::Enter);
    assert!(screen.lines()[12].contains("Filter: DB"), "stays active");
    screen.press(KeyCode::Esc);
    assert!(!screen.text().contains("Filter"));
    assert!(screen.text().contains("projects/"));
}

#[test]
fn filter_without_a_match() {
    let mut screen = Screen::sized(80, 14);
    screen.type_text("/xyz");
    assert_snapshot!(screen.text());
}

#[test]
fn filter_input_takes_letters_that_are_commands() {
    let mut screen = Screen::sized(80, 14);
    screen.type_text("/q");
    assert!(screen.text().contains("No match for 'q'"));
    screen.press(KeyCode::Backspace);
    assert!(screen.text().contains("projects/"));
    screen.press(KeyCode::Backspace);
    assert_eq!(screen.press(KeyCode::Char('q')), Action::Quit);
}

#[test]
fn empty_directories() {
    let screen = Screen::new(empty_tree(), look(ThemeName::Dark), 80, 12);
    assert_snapshot!(screen.text());

    let mut screen = Screen::sized(80, 14);
    screen.press(KeyCode::Char('n'));
    screen.type_text("/secret");
    screen.press(KeyCode::Enter);
    screen.press(KeyCode::Enter);
    assert!(screen.text().contains("Cannot read this directory"));
    assert!(screen.text().contains("← goes back up"));
}

#[test]
fn nothing_yet_while_scanning() {
    let mut screen = Screen::new(empty_tree(), look(ThemeName::Dark), 80, 12);
    screen.ui.set_progress(Some(Progress::default()));
    screen.draw();
    assert!(screen.text().contains("Nothing here yet"));
}

#[test]
fn hostile_names_stay_harmless() {
    let mut tree = empty_tree();
    let root = tree.root();
    for name in [
        &b"\x1b[2J\x1b[31mred"[..],
        b"two\nlines",
        "evil\u{202e}gpj.exe".as_bytes(),
        b"caf\xe9",
        "写真写真写真写真写真写真写真写真写真写真写真写真写真写真写真写真写真".as_bytes(),
        &[b'x'; 300],
    ] {
        tree.add(root, name, &meta(Kind::File, 1, HOUR)).unwrap();
    }
    assert_snapshot!(Screen::new(tree, look(ThemeName::Dark), 80, 12).text());
}

#[test]
fn sorting_shows_the_order_and_its_value() {
    let mut screen = Screen::sized(80, 14);
    screen.press(KeyCode::Char('M'));
    assert_snapshot!(screen.text());
    screen.press(KeyCode::Char('M'));
    assert!(screen.lines()[1].contains("oldest first"));
    screen.press(KeyCode::Char('C'));
    assert!(screen.lines()[1].contains("most items first"));
    screen.press(KeyCode::Char('n'));
    assert!(screen.lines()[1].contains("A to Z"));
    screen.press(KeyCode::Char('a'));
    assert!(screen.lines()[1].contains("Apparent size · A to Z"));
}

#[test]
fn walks_through_directories() {
    let mut screen = Screen::sized(80, 14);
    screen.press(KeyCode::Down);
    screen.press(KeyCode::Up);
    screen.press(KeyCode::Enter);
    assert!(screen.lines()[0].contains("/home/me/Documents/projects"));
    assert_eq!(screen.selected(), "rncdu/");
    screen.press(KeyCode::Char('j'));
    screen.press(KeyCode::Right);
    assert!(screen.lines()[0].contains("/projects/web"));
    // Files cannot be opened.
    screen.press(KeyCode::Enter);
    assert_eq!(screen.selected(), "data");

    screen.press(KeyCode::Backspace);
    assert_eq!(
        screen.selected(),
        "web/",
        "back on the directory it came from"
    );
    screen.press(KeyCode::Left);
    assert_eq!(screen.selected(), "projects/");
    screen.press(KeyCode::Left);
    assert!(
        screen.lines()[0].contains("/home/me/Documents "),
        "stops at the root"
    );
}

#[test]
fn excluded_directories_cannot_be_opened() {
    let mut screen = Screen::sized(80, 14);
    screen.type_text("/node");
    screen.press(KeyCode::Enter);
    screen.press(KeyCode::Enter);
    assert_eq!(screen.selected(), "node_modules/");
}

#[test]
fn mouse() {
    let mut screen = Screen::sized(80, 14);
    screen.click(10, 3);
    assert_eq!(screen.selected(), "videos/");
    screen.click(10, 3);
    assert!(screen.lines()[0].contains("/Documents/videos"));
    // Outside the list, and below its last row.
    screen.click(10, 1);
    screen.click(10, 9);
    assert_eq!(screen.selected(), "data");

    let mut screen = Screen::sized(80, 10);
    assert!(!screen.text().contains("node_modules"));
    screen.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert!(screen.text().contains("node_modules"));
    screen.mouse(MouseEventKind::ScrollUp, 10, 5);
    assert!(screen.text().contains("projects/"));
}

#[test]
fn clicks_do_not_reach_through_the_details() {
    let mut screen = Screen::sized(80, 14);
    screen.press(KeyCode::Char('i'));
    screen.click(70, 4);
    assert_eq!(screen.selected(), "projects/");
    screen.click(10, 4);
    assert_eq!(screen.selected(), "backup/");
}

#[test]
fn quits() {
    let mut screen = Screen::sized(80, 14);
    assert_eq!(screen.press(KeyCode::Char('q')), Action::Quit);
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    screen.press(KeyCode::Char('/'));
    assert_eq!(screen.event(Event::Key(ctrl_c)), Action::Quit);

    // Windows also reports when a key is released.
    let release = KeyEvent::new_with_kind(
        KeyCode::Char('q'),
        KeyModifiers::NONE,
        KeyEventKind::Release,
    );
    let mut screen = Screen::sized(80, 14);
    assert_eq!(screen.event(Event::Key(release)), Action::Continue);
}

#[test]
fn new_items_appear_after_a_refresh() {
    let mut screen = Screen::sized(120, 20);
    screen.press(KeyCode::Down);
    assert_eq!(screen.selected(), "videos/");
    let videos = child(&screen.tree, "videos");
    let big = meta(Kind::File, 50 * GIB, HOUR);
    screen.tree.add(videos, b"holiday.mkv", &big).unwrap();
    screen.ui.refresh(&screen.tree);
    screen.draw();
    assert_eq!(screen.selected(), "videos/");
    assert!(screen.lines()[2].contains("videos/"), "now the largest");
    assert!(screen.text().contains("holiday.mkv"), "in the details");
}

#[test]
fn messages_and_imports_are_visible() {
    let mut screen = Screen::sized(80, 14);
    screen.ui.set_message("out of memory".to_owned());
    screen.ui.set_imported();
    screen.draw();
    assert!(screen.lines()[12].contains("out of memory"));
    assert!(screen.lines()[0].contains("imported"));
}

#[test]
fn home_is_shortened() {
    for (home, expected) in [
        ("/home/me", " ~/Documents "),
        ("/home/me/Documents", " ~ "),
        ("/home/m", " /home/me/Documents "),
        ("/", " /home/me/Documents "),
    ] {
        let mut screen = Screen::sized(80, 14);
        screen.ui.set_home(Some(home.into()));
        screen.draw();
        assert!(screen.lines()[0].contains(expected), "{home}");
    }
}

#[test]
fn colors_follow_the_theme() {
    let style = |theme, truecolor, column, row| {
        let look = Look {
            theme: Theme::new(theme, truecolor),
            ..look(theme)
        };
        let screen = Screen::new(demo(), look, 80, 14);
        screen.terminal.backend().buffer()[(column, row)].style()
    };
    // The selected row is the first one, a directory. The second one is as well.
    let selected = style(ThemeName::Dark, true, 3, 2);
    assert_eq!(selected.fg, Some(Color::from_u32(0x7FB2E5)));
    assert_eq!(selected.bg, Some(Color::from_u32(0x2A3540)));
    let other = style(ThemeName::Light, true, 3, 3);
    assert_eq!(other.fg, Some(Color::from_u32(0x0A5CA8)));
    assert_eq!(
        other.bg,
        Some(Color::Reset),
        "the background is not touched"
    );

    assert_eq!(
        style(ThemeName::Dark, false, 3, 3).fg,
        Some(Color::LightBlue)
    );
    for theme in [ThemeName::Dark, ThemeName::Mono] {
        let selected = style(theme, false, 3, 2);
        assert!(selected.add_modifier.contains(Modifier::REVERSED));
        assert_eq!(selected.fg, Some(Color::Reset));
    }
}

#[test]
fn mono_uses_no_colors() {
    let mut screen = Screen::new(demo(), look(ThemeName::Mono), 120, 20);
    screen.press(KeyCode::Char('?'));
    for cell in &screen.terminal.backend().buffer().content {
        assert_eq!((cell.fg, cell.bg), (Color::Reset, Color::Reset));
    }
}

fn child_of(tree: &Tree, dir: NodeId, name: &str) -> NodeId {
    let mut children = tree.children(dir);
    children
        .find(|&id| tree.item(id).name == name.as_bytes())
        .unwrap()
}

/// Opens the question for the item whose name contains `name`.
fn ask(screen: &mut Screen, name: &str) {
    screen.type_text(&format!("/{name}"));
    screen.press(KeyCode::Enter);
    screen.press(KeyCode::Char('d'));
}

/// Where `text` is on the screen.
fn position(screen: &Screen, text: &str) -> (u16, u16) {
    let lines = screen.lines();
    let (y, line) = lines
        .iter()
        .enumerate()
        .find(|(_, l)| l.contains(text))
        .unwrap();
    let x = rncdu::ui::text::width(&line[..line.find(text).unwrap()]);
    (x as u16, y as u16)
}

#[test]
fn asks_before_deleting() {
    let mut screen = Screen::sized(80, 24);
    screen.ui.set_scanned(screen.tree.root(), NOW - 300);
    screen.press(KeyCode::Char('d'));
    assert_snapshot!(screen.text());

    // The answer is no, until something else is chosen.
    assert_eq!(screen.press(KeyCode::Enter), Action::Continue);
    assert!(!screen.text().contains("Delete permanently?"));
}

#[test]
fn asks_on_the_smallest_screen() {
    let mut screen = Screen::sized(40, 10);
    screen.ui.set_scanned(screen.tree.root(), NOW - 300);
    screen.press(KeyCode::Char('d'));
    assert_snapshot!(screen.text());
}

#[test]
fn ways_to_say_yes() {
    let projects = child(&demo(), "projects");
    for keys in [
        &[KeyCode::Char('y')][..],
        &[KeyCode::Right, KeyCode::Enter],
        &[KeyCode::Tab, KeyCode::Enter],
        &[KeyCode::Left, KeyCode::Char('l'), KeyCode::Enter],
    ] {
        let mut screen = Screen::sized(80, 24);
        screen.press(KeyCode::Char('d'));
        let (last, first) = keys.split_last().unwrap();
        for &key in first {
            assert_eq!(screen.press(key), Action::Continue);
        }
        assert_eq!(screen.press(*last), Action::Delete(projects), "{keys:?}");
    }
}

#[test]
fn ways_to_say_no() {
    for keys in [
        &[KeyCode::Enter][..],
        &[KeyCode::Esc],
        &[KeyCode::Char('n')],
        &[KeyCode::Char('q')],
        &[KeyCode::Right, KeyCode::Left, KeyCode::Enter],
        &[KeyCode::Tab, KeyCode::Tab, KeyCode::Enter],
        &[KeyCode::Right, KeyCode::Esc],
        // These do nothing at all here.
        &[
            KeyCode::Char('d'),
            KeyCode::Down,
            KeyCode::Char('Y'),
            KeyCode::Char(' '),
            KeyCode::Enter,
        ],
    ] {
        let mut screen = Screen::sized(80, 24);
        screen.press(KeyCode::Char('d'));
        for &key in keys {
            assert!(screen.text().contains("Delete permanently?"), "{keys:?}");
            assert_eq!(screen.press(key), Action::Continue, "{keys:?}");
        }
        assert!(!screen.text().contains("Delete permanently?"), "{keys:?}");
        assert_eq!(screen.selected(), "projects/", "still selected");
    }
}

#[test]
fn answers_can_be_clicked() {
    let projects = child(&demo(), "projects");
    let mut screen = Screen::sized(80, 24);
    screen.press(KeyCode::Char('d'));
    let (no, yes) = (position(&screen, "[ No ]"), position(&screen, "Yes"));
    for (x, y) in [(0, 0), (10, 5), (no.0 - 2, no.1), (yes.0, yes.1 - 1)] {
        screen.click(x, y);
        assert!(screen.text().contains("Delete permanently?"), "{x},{y}");
    }
    screen.click(no.0 + 2, no.1);
    assert!(!screen.text().contains("Delete permanently?"));

    screen.press(KeyCode::Char('d'));
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: yes.0,
        row: yes.1,
        modifiers: KeyModifiers::NONE,
    };
    assert_eq!(screen.event(Event::Mouse(click)), Action::Delete(projects));
}

/// Keys that were typed before the question was on the screen are no answer to it.
#[test]
fn nobody_answers_a_question_they_have_not_seen() {
    let key = |c| Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    let mut screen = Screen::sized(80, 24);
    for event in [key('d'), key('y')] {
        let action = screen.ui.handle(&screen.tree, &event);
        assert_eq!(action, Action::Continue);
    }
    screen.terminal.backend_mut().resize(30, 5);
    screen.draw();
    assert_eq!(screen.press(KeyCode::Char('y')), Action::Continue);
    screen.terminal.backend_mut().resize(80, 24);
    screen.draw();
    assert!(screen.text().contains("Delete permanently?"));

    let mut screen = Screen::sized(80, 24);
    assert_eq!(
        screen.event(Event::Paste("dy".to_owned())),
        Action::Continue
    );
    assert!(!screen.text().contains("Delete permanently?"));
}

#[test]
fn pasted_text_goes_into_the_filter() {
    let mut screen = Screen::sized(80, 14);
    screen.press(KeyCode::Char('/'));
    screen.event(Event::Paste("notes\nq".to_owned()));
    assert!(screen.text().contains("Filter: notes  1 of 7"));
}

#[test]
fn warns_about_what_was_not_scanned() {
    let mut tree = demo();
    let (root, backup) = (tree.root(), child(&tree, "backup"));
    tree.add(backup, b"skipped", &flagged(dir(HOUR), Flags::EXCLUDED))
        .unwrap();
    let videos = child(&tree, "videos");
    tree.add(
        videos,
        b"nas",
        &Meta {
            dev: 5,
            ..dir(HOUR)
        },
    )
    .unwrap();
    let link = Meta {
        nlink: 2,
        ino: 9,
        ..meta(Kind::File, 5000, HOUR)
    };
    tree.add(root, b"linked", &link).unwrap();
    let mut screen = Screen::new(tree, look(ThemeName::Dark), 80, 24);

    let excluded = "Some items inside were excluded or not readable";
    let elsewhere = "Something inside is on another filesystem";
    let unknown = "Not scanned, so the size is not known";
    let links = "Other hardlinks to this file keep its data";
    for (name, expected) in [
        ("backup", Some(excluded)),
        ("secret", Some(excluded)),
        ("videos", Some(elsewhere)),
        ("node_modules", Some(unknown)),
        ("linked", Some(links)),
        ("projects", None),
        ("todo", None),
    ] {
        ask(&mut screen, name);
        let text = screen.text();
        assert!(text.contains("Delete permanently?"), "{name}");
        for note in [excluded, elsewhere, unknown, links] {
            assert_eq!(
                text.contains(note),
                expected == Some(note),
                "{name}: {note}"
            );
        }
        screen.press(KeyCode::Esc);
        screen.press(KeyCode::Esc);
    }
}

#[test]
fn explains_why_something_cannot_be_deleted() {
    fn message(mut screen: Screen, key: char) -> String {
        assert_eq!(screen.press(KeyCode::Char(key)), Action::Continue);
        assert!(!screen.text().contains("Delete permanently?"));
        let line = screen.lines()[12].trim().to_owned();
        screen.press(KeyCode::Down);
        assert!(!screen.text().contains(&line), "gone with the next key");
        line
    }
    let screen = || Screen::sized(80, 14);

    let mut imported = screen();
    imported.ui.set_imported();
    assert_eq!(message(imported, 'd'), "Imported data cannot be deleted");
    let mut imported = screen();
    imported.ui.set_imported();
    assert_eq!(
        message(imported, 'r'),
        "Imported data cannot be scanned again"
    );

    let mut read_only = screen();
    read_only.ui.set_read_only();
    read_only.draw();
    assert!(!read_only.lines()[13].contains("delete"), "not advertised");
    assert_eq!(message(read_only, 'd'), "Deleting is turned off by -r");

    for key in ['d', 'r'] {
        let mut scanning = screen();
        scanning.ui.set_progress(Some(Progress::default()));
        assert_eq!(
            message(scanning, key),
            "Please wait until the scan is complete"
        );
    }

    for meta in [
        flagged(dir(HOUR), Flags::OTHER_FS),
        flagged(dir(HOUR), Flags::KERNFS),
        Meta {
            dev: 5,
            ..dir(HOUR)
        },
    ] {
        let mut tree = empty_tree();
        tree.add(tree.root(), b"mnt", &meta).unwrap();
        let screen = Screen::new(tree, look(ThemeName::Dark), 80, 14);
        assert!(message(screen, 'd').starts_with("This is on another filesystem"));
    }

    let mut empty = Screen::new(empty_tree(), look(ThemeName::Dark), 80, 14);
    assert_eq!(empty.press(KeyCode::Char('d')), Action::Continue);
    assert!(!empty.text().contains("Delete"));
}

#[test]
fn rescans_only_on_request() {
    let mut screen = Screen::sized(80, 14);
    assert_eq!(screen.press(KeyCode::Char('r')), Action::Rescan);
    screen.ui.set_read_only();
    assert_eq!(
        screen.press(KeyCode::Char('r')),
        Action::Rescan,
        "only reads"
    );
}

#[test]
fn deleting() {
    let mut screen = Screen::sized(80, 24);
    screen
        .ui
        .set_deleting(12_345, b"projects/web/node_modules/\x1b[31m".to_vec());
    screen.draw();
    assert_snapshot!(screen.text());
    for key in ['q', 'y', 'd', 'r'] {
        assert_eq!(screen.press(KeyCode::Char(key)), Action::Continue);
    }
    assert_eq!(screen.press(KeyCode::Esc), Action::Stop);
    assert!(screen.text().contains("Stopping after the current item"));
    screen.ui.set_deleting(12_346, b"projects/web".to_vec());
    screen.draw();
    assert!(screen.text().contains("Stopping"), "still stopping");
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(screen.event(Event::Key(ctrl_c)), Action::Quit);
    screen.ui.finish_deleting();
    screen.draw();
    assert!(!screen.text().contains("Deleting"));
}

#[test]
fn lists_what_could_not_be_deleted() {
    let failure = |n: usize| {
        let path = format!("projects/web/node_modules/package-{n}/\x1b]0;evil\x07/index.js");
        (path.into_bytes(), "Permission denied".to_owned())
    };
    let mut screen = Screen::sized(80, 14);
    let text = "2,000 items deleted, 140 could not be deleted.".to_owned();
    screen
        .ui
        .show_failures(text, (0..100).map(failure).collect(), 40);
    screen.draw();
    assert_snapshot!(screen.text());
    screen.press(KeyCode::Char('d'));
    assert!(
        !screen.text().contains("Not everything"),
        "any key closes it"
    );
    assert!(
        !screen.text().contains("Delete permanently?"),
        "and does nothing else"
    );
}

#[test]
fn the_next_item_is_selected_after_deleting() {
    let mut screen = Screen::sized(80, 14);
    for (name, next) in [("videos", "backup/"), ("node_modules", "todo.md")] {
        let id = child(&screen.tree, name);
        while screen.selected().trim_end_matches('/') != name {
            screen.press(KeyCode::Down);
        }
        screen.ui.forget(id);
        screen.tree.remove(id);
        screen.ui.refresh(&screen.tree);
        screen.draw();
        assert_eq!(screen.selected(), next);
    }
}

#[test]
fn the_selection_survives_a_rescan() {
    let mut screen = Screen::sized(80, 14);
    screen.press(KeyCode::Down);
    screen.press(KeyCode::Down);
    assert_eq!(screen.selected(), "backup/");
    let root = screen.tree.root();
    screen.ui.set_scanned(root, NOW - 60);
    screen.ui.expect_rescan(&screen.tree, root);
    screen.tree.clear(root, &dir(0));
    let moved = screen.tree.compact();
    screen.ui.relocate(&screen.tree, &moved);
    screen.draw();
    assert!(screen.text().contains("Empty directory"));

    for (name, size) in [
        ("projects", GIB),
        ("new", 2 * GIB),
        ("backup", MIB),
        ("z", 1),
    ] {
        let file = meta(Kind::File, size, HOUR);
        screen.tree.add(root, name.as_bytes(), &file).unwrap();
        screen.ui.refresh(&screen.tree);
    }
    screen.draw();
    assert_eq!(screen.selected(), "backup");
}

#[test]
fn going_back_and_forth_keeps_the_place() {
    let mut tree = demo();
    let videos = child(&tree, "videos");
    for n in 0..30 {
        let name = format!("clip-{n:02}");
        let clip = tree.add(videos, name.as_bytes(), &dir(HOUR)).unwrap();
        tree.add(clip, b"part", &meta(Kind::File, GIB - n * MIB, HOUR))
            .unwrap();
    }
    let mut screen = Screen::new(tree, look(ThemeName::Dark), 80, 14);
    screen.press(KeyCode::Char('/'));
    screen.type_text("videos");
    screen.press(KeyCode::Enter);
    screen.press(KeyCode::Enter);
    screen.press(KeyCode::PageDown);
    screen.press(KeyCode::PageDown);
    screen.press(KeyCode::Up);
    let (inside, clip) = (screen.text(), screen.selected());

    screen.press(KeyCode::Right);
    assert_eq!(screen.selected(), "part");
    screen.press(KeyCode::Left);
    assert_eq!(screen.text(), inside, "the very same rows");
    screen.press(KeyCode::Left);
    assert_eq!(screen.selected(), "videos/");
    screen.press(KeyCode::Down);
    screen.press(KeyCode::Up);
    screen.press(KeyCode::Right);
    assert_eq!(screen.text(), inside);

    // The place is kept for the item, not for the row.
    let videos = child(&screen.tree, "videos");
    let first = child_of(&screen.tree, videos, "clip-00");
    screen.press(KeyCode::Left);
    screen.tree.remove(first);
    let moved = screen.tree.compact();
    screen.ui.relocate(&screen.tree, &moved);
    screen.press(KeyCode::Right);
    assert_eq!(screen.selected(), clip);
}

#[test]
fn leaving_the_first_directory_takes_two_keys() {
    let hint = "The scan started here. Go up again to add /home/me";
    for key in [KeyCode::Left, KeyCode::Backspace, KeyCode::Char('h')] {
        let mut screen = Screen::sized(80, 14);
        assert_eq!(screen.press(key), Action::Continue);
        assert!(screen.text().contains(hint), "{}", screen.text());
        assert_eq!(screen.press(key), Action::ScanAbove);
    }

    // Only right after one another.
    let mut screen = Screen::sized(80, 14);
    screen.press(KeyCode::Left);
    screen.press(KeyCode::Down);
    assert_eq!(screen.press(KeyCode::Left), Action::Continue);
    screen.press(KeyCode::Down);
    screen.press(KeyCode::Up);
    screen.press(KeyCode::Right);
    assert_eq!(
        screen.press(KeyCode::Left),
        Action::Continue,
        "from projects"
    );
    assert!(!screen.text().contains(hint));
    assert_eq!(screen.press(KeyCode::Left), Action::Continue, "asks first");
    assert!(screen.text().contains(hint));

    let mut scanning = Screen::sized(80, 14);
    scanning.ui.set_progress(Some(Progress::default()));
    scanning.press(KeyCode::Left);
    assert_eq!(scanning.press(KeyCode::Left), Action::Continue);
    assert!(scanning.text().contains("wait until the scan"));

    let mut imported = Screen::sized(80, 14);
    imported.ui.set_imported();
    imported.press(KeyCode::Left);
    assert_eq!(imported.press(KeyCode::Left), Action::Continue);
    assert!(
        imported
            .text()
            .contains("nothing above this in the imported data")
    );
    assert!(!imported.lines()[13].contains("up"), "not advertised");

    let top = Tree::new(b"/", &dir(HOUR)).unwrap();
    let mut top = Screen::new(top, look(ThemeName::Dark), 80, 14);
    top.press(KeyCode::Left);
    assert_eq!(top.press(KeyCode::Left), Action::Continue);
    assert!(top.text().contains("There is nothing above this directory"));
    assert!(!top.lines()[13].contains("up"));
}

#[test]
fn the_view_grows_with_the_tree() {
    let mut screen = Screen::sized(80, 14);
    screen.ui.set_scanned(screen.tree.root(), NOW - 300);
    screen.press(KeyCode::Down);
    let before = screen.selected();
    let old = screen.tree.add_above(&dir(HOUR)).unwrap().unwrap();
    screen.ui.moved_below(&screen.tree, old);
    screen.draw();
    assert!(screen.lines()[0].starts_with(" rncdu  /home/me "));
    assert_eq!(screen.selected(), "Documents/");

    // Other items come in while the cursor stays.
    let root = screen.tree.root();
    let big = meta(Kind::File, 500 * GIB, HOUR);
    screen.tree.add(root, b"big", &big).unwrap();
    screen.ui.refresh(&screen.tree);
    screen.draw();
    assert_eq!(screen.selected(), "Documents/");

    // This was scanned at another time than the rest.
    screen.ui.set_scanned(root, NOW);
    screen.press(KeyCode::Char('d'));
    assert!(screen.text().contains("5 minutes ago"));
    screen.press(KeyCode::Esc);

    screen.press(KeyCode::Right);
    assert_eq!(screen.selected(), before);
}

#[test]
fn a_click_on_the_path_goes_up() {
    let mut screen = Screen::sized(80, 14);
    screen.press(KeyCode::Right);
    screen.click(20, 0);
    assert_eq!(screen.selected(), "projects/");
    let click = Event::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 20,
        row: 0,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(screen.event(click.clone()), Action::Continue);
    assert!(screen.text().contains("Go up again"));
    assert_eq!(screen.event(click), Action::ScanAbove);
}
