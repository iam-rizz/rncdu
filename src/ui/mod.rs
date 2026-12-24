//! The interactive interface. Knows nothing about the filesystem or the clock.

pub mod list;
mod render;
pub mod text;
pub mod theme;

use crate::tree::{Kind, NodeId, Tree};
use list::{List, SizeKind, SortKey};
use ratatui::Frame;
use ratatui::crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Position, Rect};
use std::cmp::Reverse;
use theme::Theme;

/// Directories with more items are expensive to sort on every frame.
const LARGE: usize = 10_000;
const LARGEST_INSIDE: usize = 5;
const WHEEL_ROWS: isize = 3;

/// How things are drawn.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    pub theme: Theme,
    /// Draw lines and bars with ASCII characters.
    pub ascii: bool,
    /// The terminal does not use UTF-8, so names must be ASCII as well.
    pub ascii_names: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Continue,
    Quit,
}

/// Shown while a scan is running.
#[derive(Clone, Debug, Default)]
pub struct Progress {
    /// The directory that was read last.
    pub path: Vec<u8>,
    /// Counts up to turn the spinner.
    pub frame: usize,
}

/// The largest items in the directory that the detail panel describes.
struct Largest {
    dir: NodeId,
    size: SizeKind,
    items: Vec<NodeId>,
    children: usize,
}

pub struct Ui {
    look: Look,
    list: List,
    /// Replaced with `~` in paths.
    home: Option<Vec<u8>>,
    imported: bool,
    progress: Option<Progress>,
    message: Option<String>,
    editing: bool,
    help: bool,
    /// Beside the list, on wide terminals.
    panel: bool,
    /// On top of the list, on narrow terminals.
    overlay: bool,
    wide: bool,
    largest: Option<Largest>,
    list_area: Rect,
    overlay_area: Rect,
}

impl Ui {
    pub fn new(tree: &Tree, look: Look, size: SizeKind) -> Self {
        let mut ui = Ui {
            look,
            list: List::new(tree.root(), size),
            home: None,
            imported: false,
            progress: None,
            message: None,
            editing: false,
            help: false,
            panel: true,
            overlay: false,
            wide: false,
            largest: None,
            list_area: Rect::ZERO,
            overlay_area: Rect::ZERO,
        };
        ui.refresh(tree);
        ui
    }

    /// Marks the data as loaded from a file.
    pub fn set_imported(&mut self) {
        self.imported = true;
    }

    pub fn set_home(&mut self, home: Option<Vec<u8>>) {
        self.home = home.filter(|home| home.len() > 1);
    }

    /// `None` once the scan is complete.
    pub fn set_progress(&mut self, progress: Option<Progress>) {
        self.progress = progress;
    }

    pub fn set_message(&mut self, message: String) {
        self.message = Some(message);
    }

    /// Call after the tree has changed.
    pub fn refresh(&mut self, tree: &Tree) {
        self.list.refresh(tree);
        self.largest = None;
        self.find_largest(tree);
    }

    /// Whether `refresh` is too expensive to run on every frame.
    pub fn is_large(&self) -> bool {
        self.list.total() > LARGE || self.largest.as_ref().is_some_and(|l| l.children > LARGE)
    }

    pub fn draw(&mut self, tree: &Tree, now: i64, frame: &mut Frame<'_>) {
        render::draw(self, tree, now, frame);
    }

    pub fn handle(&mut self, tree: &Tree, event: &Event) -> Action {
        let action = match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => self.key(tree, *key),
            Event::Mouse(mouse) => {
                self.mouse(tree, *mouse);
                Action::Continue
            }
            _ => Action::Continue,
        };
        self.find_largest(tree);
        action
    }

    fn key(&mut self, tree: &Tree, key: KeyEvent) -> Action {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return match key.code {
                KeyCode::Char('c') => Action::Quit,
                _ => Action::Continue,
            };
        }
        if self.help {
            self.help = false;
            return Action::Continue;
        }
        let page = isize::try_from(self.list.height().saturating_sub(1).max(1)).unwrap_or(1);
        match key.code {
            KeyCode::Up => self.list.move_by(-1),
            KeyCode::Down => self.list.move_by(1),
            KeyCode::PageUp => self.list.move_by(-page),
            KeyCode::PageDown => self.list.move_by(page),
            KeyCode::Home => self.list.move_by(isize::MIN),
            KeyCode::End => self.list.move_by(isize::MAX),
            _ if self.editing => self.edit(tree, key.code),
            KeyCode::Char('k') => self.list.move_by(-1),
            KeyCode::Char('j') => self.list.move_by(1),
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => self.enter(tree),
            KeyCode::Left | KeyCode::Backspace | KeyCode::Char('h') => self.leave(tree),
            KeyCode::Char('s') => self.sort(tree, SortKey::Size),
            KeyCode::Char('n') => self.sort(tree, SortKey::Name),
            KeyCode::Char('C') => self.sort(tree, SortKey::Items),
            KeyCode::Char('M') => self.sort(tree, SortKey::Modified),
            KeyCode::Char('a') => {
                self.list.toggle_size();
                self.list.refresh(tree);
            }
            KeyCode::Char('/') => self.editing = true,
            KeyCode::Char('i') if self.wide => self.panel = !self.panel,
            KeyCode::Char('i') => self.overlay = !self.overlay,
            KeyCode::Char('?') => self.help = true,
            KeyCode::Char('q') => return Action::Quit,
            KeyCode::Esc if self.overlay && !self.wide => self.overlay = false,
            KeyCode::Esc if !self.list.filter().is_empty() => self.filter(tree, ""),
            KeyCode::Esc => self.message = None,
            _ => {}
        }
        Action::Continue
    }

    /// Keys while the filter is being typed.
    fn edit(&mut self, tree: &Tree, code: KeyCode) {
        let mut filter = self.list.filter().to_owned();
        match code {
            KeyCode::Char(c) => filter.push(c),
            KeyCode::Backspace if filter.is_empty() => self.editing = false,
            KeyCode::Backspace => {
                filter.pop();
            }
            KeyCode::Enter => self.editing = false,
            KeyCode::Esc => {
                self.editing = false;
                filter.clear();
            }
            _ => return,
        }
        self.filter(tree, &filter);
    }

    fn filter(&mut self, tree: &Tree, filter: &str) {
        if filter != self.list.filter() {
            self.list.set_filter(filter);
            self.list.refresh(tree);
        }
    }

    fn sort(&mut self, tree: &Tree, key: SortKey) {
        self.list.sort_by(key);
        self.list.refresh(tree);
    }

    fn enter(&mut self, tree: &Tree) {
        let Some(id) = self.list.selected() else {
            return;
        };
        let item = tree.item(id);
        if item.kind == Kind::Dir && !item.flags.is_uncounted() {
            self.list.open(id, None);
            self.list.refresh(tree);
        }
    }

    fn leave(&mut self, tree: &Tree) {
        let dir = self.list.dir();
        if let Some(parent) = tree.parent(dir) {
            self.list.open(parent, Some(dir));
            self.list.refresh(tree);
        }
    }

    fn mouse(&mut self, tree: &Tree, mouse: MouseEvent) {
        let at = Position::new(mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::ScrollUp => self.list.scroll(-WHEEL_ROWS),
            MouseEventKind::ScrollDown => self.list.scroll(WHEEL_ROWS),
            MouseEventKind::Down(MouseButton::Left) if self.help => self.help = false,
            MouseEventKind::Down(MouseButton::Left)
                if self.list_area.contains(at) && !self.overlay_area.contains(at) =>
            {
                let row = self.list.offset() + usize::from(at.y - self.list_area.y);
                if row == self.list.cursor() {
                    self.enter(tree);
                } else {
                    self.list.move_to(row);
                }
            }
            _ => {}
        }
    }

    /// The item that the detail panel describes: the selected one, or the directory
    /// itself when it has no rows.
    fn subject(&self) -> NodeId {
        self.list.selected().unwrap_or(self.list.dir())
    }

    fn find_largest(&mut self, tree: &Tree) {
        let (dir, size) = (self.subject(), self.list.size());
        if self
            .largest
            .as_ref()
            .is_some_and(|l| l.dir == dir && l.size == size)
        {
            return;
        }
        let mut items: Vec<(u64, NodeId)> = Vec::with_capacity(LARGEST_INSIDE + 1);
        let mut children = 0;
        for id in tree.children(dir) {
            children += 1;
            let value = size.of(&tree.item(id));
            if value == 0
                || items
                    .last()
                    .is_some_and(|last| items.len() == LARGEST_INSIDE && last.0 >= value)
            {
                continue;
            }
            items.push((value, id));
            items.sort_by_key(|&(value, _)| Reverse(value));
            items.truncate(LARGEST_INSIDE);
        }
        self.largest = Some(Largest {
            dir,
            size,
            items: items.into_iter().map(|(_, id)| id).collect(),
            children,
        });
    }
}
