//! The interactive interface. Knows nothing about the filesystem or the clock.

mod dialog;
pub mod list;
mod render;
pub mod text;
pub mod theme;

use crate::tree::{Kind, Moved, NodeId, Tree};
use dialog::Dialog;
use list::{List, Place, SizeKind, SortKey};
use ratatui::Frame;
use ratatui::crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Position, Rect};
use std::cmp::Reverse;
use std::collections::HashMap;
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
    /// Scan the current directory again.
    Rescan,
    /// Scan the directory above the root as well.
    ScanAbove,
    /// Delete an item. The user has confirmed it.
    Delete(NodeId),
    /// Stop deleting.
    Stop,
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
    read_only: bool,
    /// When each directory was scanned. Applies to everything inside, too.
    scans: HashMap<NodeId, i64>,
    /// Where the cursor was in the directories that were open before.
    places: HashMap<NodeId, Place>,
    /// The last key asked to leave the root. Once more, and the directory above is
    /// scanned.
    leaving: bool,
    progress: Option<Progress>,
    /// Shown until the next key.
    message: Option<String>,
    editing: bool,
    dialog: Option<Dialog>,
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
            read_only: false,
            scans: HashMap::new(),
            places: HashMap::new(),
            leaving: false,
            progress: None,
            message: None,
            editing: false,
            dialog: None,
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

    /// The directory whose contents are listed.
    pub fn dir(&self) -> NodeId {
        self.list.dir()
    }

    /// Marks the data as loaded from a file.
    pub fn set_imported(&mut self) {
        self.imported = true;
    }

    /// Turns deleting off.
    pub fn set_read_only(&mut self) {
        self.read_only = true;
    }

    /// Notes when the scan of `dir` was complete.
    pub fn set_scanned(&mut self, dir: NodeId, now: i64) {
        self.scans.insert(dir, now);
    }

    pub fn set_home(&mut self, home: Option<Vec<u8>>) {
        self.home = home.filter(|home| home.len() > 1);
    }

    /// `None` once the scan is complete.
    pub fn set_progress(&mut self, progress: Option<Progress>) {
        self.progress = progress;
    }

    /// Shows a line of text until the next key.
    pub fn set_message(&mut self, message: String) {
        self.message = Some(message);
    }

    /// Shows something that must not be missed, in a window.
    pub fn show_notice(&mut self, title: &'static str, text: String) {
        self.dialog = Some(Dialog::Notice {
            title,
            text,
            failures: Vec::new(),
            more: 0,
        });
    }

    /// Lists items that could not be deleted, with the reasons. There are `more` of them
    /// than the listed ones.
    pub fn show_failures(&mut self, text: String, failures: Vec<(Vec<u8>, String)>, more: u64) {
        self.dialog = Some(Dialog::Notice {
            title: "Not everything was deleted",
            text,
            failures,
            more,
        });
    }

    /// Shows how far a deletion is. Nothing else can be done until `finish_deleting`.
    pub fn set_deleting(&mut self, removed: u64, path: Vec<u8>) {
        let stopping = matches!(self.dialog, Some(Dialog::Deleting { stopping: true, .. }));
        self.dialog = Some(Dialog::Deleting {
            removed,
            path,
            stopping,
        });
    }

    pub fn finish_deleting(&mut self) {
        self.dialog = None;
    }

    /// Call before `dir` is cleared to be scanned again.
    pub fn expect_rescan(&mut self, tree: &Tree, dir: NodeId) {
        if dir == self.list.dir() {
            self.list.expect_rescan(tree);
        }
    }

    /// Call after `Tree::add_above`, with the new id of the old root.
    pub fn moved_below(&mut self, tree: &Tree, old: NodeId) {
        let root = tree.root();
        if let Some(time) = self.scans.remove(&root) {
            self.scans.insert(old, time);
        }
        if self.list.dir() == root {
            // Everything that was listed is in the old root now.
            self.remember();
            if let Some(place) = self.places.remove(&root) {
                self.places.insert(old, place);
            }
            self.show_above(tree, root, old);
        }
    }

    /// Call before `id` is removed from the tree.
    pub fn forget(&mut self, id: NodeId) {
        self.list.forget(id);
    }

    /// Call after the tree was compacted.
    pub fn relocate(&mut self, tree: &Tree, moved: &Moved) {
        self.list.relocate(moved, tree.root());
        let scans = self.scans.iter();
        self.scans = scans
            .filter_map(|(&dir, &time)| Some((moved.get(dir)?, time)))
            .collect();
        let places = self.places.iter();
        self.places = places
            .filter_map(|(&dir, &place)| {
                let selected = moved.get(place.selected)?;
                Some((moved.get(dir)?, Place { selected, ..place }))
            })
            .collect();
        self.refresh(tree);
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
            Event::Mouse(mouse) => self.mouse(tree, *mouse),
            // Pasted text is only ever text, never commands.
            Event::Paste(text) if self.editing && self.dialog.is_none() => {
                let line = text.lines().next().unwrap_or_default();
                let filter = format!("{}{line}", self.list.filter());
                self.filter(tree, &filter);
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
        self.message = None;
        let leaving = std::mem::take(&mut self.leaving);
        if self.dialog.is_some() {
            return self.dialog_key(key.code);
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
            KeyCode::Left | KeyCode::Backspace | KeyCode::Char('h') => {
                return self.leave(tree, leaving);
            }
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
            KeyCode::Char('r') => return self.rescan(),
            KeyCode::Char('d') => self.ask_to_delete(tree),
            KeyCode::Char('?') => self.dialog = Some(Dialog::Help),
            KeyCode::Char('q') => return Action::Quit,
            KeyCode::Esc if self.overlay && !self.wide => self.overlay = false,
            KeyCode::Esc if !self.list.filter().is_empty() => self.filter(tree, ""),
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
            // Coming back leads here, even if the cursor was never moved.
            if let Some(place) = self.list.place() {
                self.places.insert(self.list.dir(), place);
            }
            self.list.open(id, self.places.get(&id).copied());
            self.list.refresh(tree);
        }
    }

    /// Remembers the cursor of the current directory. As long as the user has not moved
    /// it, there is nothing to come back to but the first row.
    fn remember(&mut self) {
        let place = self.list.place().filter(|_| self.list.is_placed());
        match place {
            Some(place) => self.places.insert(self.list.dir(), place),
            None => self.places.remove(&self.list.dir()),
        };
    }

    /// Goes to the directory above. `again` means that the last key asked for that, too.
    fn leave(&mut self, tree: &Tree, again: bool) -> Action {
        let dir = self.list.dir();
        if let Some(parent) = tree.parent(dir) {
            self.remember();
            self.show_above(tree, parent, dir);
            return Action::Continue;
        }
        let message = if self.imported {
            "There is nothing above this in the imported data".to_owned()
        } else if let Some(above) = tree.path_above() {
            if self.progress.is_some() {
                "Please wait until the scan is complete".to_owned()
            } else if again {
                return Action::ScanAbove;
            } else {
                self.leaving = true;
                let above = text::clean(above, self.look.ascii_names);
                format!("The scan started here. Go up again to add {above}")
            }
        } else {
            "There is nothing above this directory".to_owned()
        };
        self.set_message(message);
        Action::Continue
    }

    /// Lists `parent` with the cursor on `child`.
    fn show_above(&mut self, tree: &Tree, parent: NodeId, child: NodeId) {
        let place = self.places.get(&parent).copied();
        let place = place.filter(|place| place.selected == child);
        let first = Place {
            selected: child,
            row: 0,
        };
        self.list.open(parent, Some(place.unwrap_or(first)));
        self.list.refresh(tree);
    }

    fn rescan(&mut self) -> Action {
        let problem = if self.imported {
            "Imported data cannot be scanned again"
        } else if self.progress.is_some() {
            "Please wait until the scan is complete"
        } else {
            return Action::Rescan;
        };
        self.set_message(problem.to_owned());
        Action::Continue
    }

    fn mouse(&mut self, tree: &Tree, mouse: MouseEvent) -> Action {
        let at = Position::new(mouse.column, mouse.row);
        if self.dialog.is_some() {
            return match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => self.dialog_click(at),
                _ => Action::Continue,
            };
        }
        match mouse.kind {
            // The line with the path.
            MouseEventKind::Down(MouseButton::Left) if at.y == 0 && self.list_area.y > 0 => {
                let again = std::mem::take(&mut self.leaving);
                self.message = None;
                return self.leave(tree, again);
            }
            MouseEventKind::ScrollUp => self.list.scroll(-WHEEL_ROWS),
            MouseEventKind::ScrollDown => self.list.scroll(WHEEL_ROWS),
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
        Action::Continue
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
