//! Windows on top of everything else. While one is open, it gets all the input.

use super::{Action, Ui};
use crate::tree::{Flags, Kind, NodeId, Tree};
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::{Position, Rect};

pub(super) enum Dialog {
    Help,
    Confirm(Confirm),
    Deleting {
        removed: u64,
        path: Vec<u8>,
        stopping: bool,
    },
    Notice {
        title: &'static str,
        text: String,
        /// Paths of items and what is wrong with them.
        failures: Vec<(Vec<u8>, String)>,
        more: u64,
    },
}

/// Asks before something is deleted.
pub(super) struct Confirm {
    pub(super) id: NodeId,
    pub(super) yes: bool,
    /// Something inside was not scanned, but is deleted as well.
    pub(super) unscanned: bool,
    /// Something inside is on another filesystem and will stay.
    pub(super) mounted: bool,
    /// Whether the user can have seen the question. Until then, keys that were typed in
    /// advance must not answer it.
    pub(super) drawn: bool,
    /// Where the answers are on the screen: no and yes.
    pub(super) buttons: [Rect; 2],
}

impl Ui {
    pub(super) fn ask_to_delete(&mut self, tree: &Tree) {
        let Some(id) = self.list.selected() else {
            return;
        };
        let elsewhere = |id: NodeId| {
            let flags = tree.item(id).flags;
            let dev = |id| tree.dir(id).map(|dir| dir.dev);
            let parent = tree.parent(id).and_then(dev);
            flags.contains(Flags::OTHER_FS)
                || flags.contains(Flags::KERNFS)
                || dev(id).is_some_and(|dev| Some(dev) != parent)
        };
        let problem = if self.imported {
            "Imported data cannot be deleted"
        } else if self.read_only {
            "Deleting is turned off by -r"
        } else if self.progress.is_some() {
            "Please wait until the scan is complete"
        } else if elsewhere(id) {
            "This is on another filesystem and cannot be deleted here"
        } else {
            let (mut unscanned, mut mounted) = (false, false);
            let mut stack = vec![id];
            while let Some(cur) = stack.pop() {
                let flags = tree.item(cur).flags;
                if cur != id && elsewhere(cur) {
                    mounted = true;
                    continue;
                }
                unscanned |= flags.contains(Flags::READ_ERROR)
                    || (cur != id && flags.contains(Flags::EXCLUDED));
                stack.extend(tree.children(cur));
            }
            self.dialog = Some(Dialog::Confirm(Confirm {
                id,
                yes: false,
                // For a file there is nothing inside.
                unscanned: unscanned && tree.item(id).kind == Kind::Dir,
                mounted,
                drawn: false,
                buttons: [Rect::ZERO; 2],
            }));
            return;
        };
        self.set_message(problem.to_owned());
    }

    pub(super) fn dialog_key(&mut self, code: KeyCode) -> Action {
        match &mut self.dialog {
            Some(Dialog::Confirm(confirm)) => match code {
                KeyCode::Esc | KeyCode::Char('n' | 'q') => self.dialog = None,
                _ if !confirm.drawn => {}
                KeyCode::Char('y') => return self.answer(true),
                KeyCode::Enter => {
                    let yes = confirm.yes;
                    return self.answer(yes);
                }
                KeyCode::Left | KeyCode::Char('h') => confirm.yes = false,
                KeyCode::Right | KeyCode::Char('l') => confirm.yes = true,
                KeyCode::Tab | KeyCode::BackTab => confirm.yes = !confirm.yes,
                _ => {}
            },
            Some(Dialog::Deleting { stopping, .. }) => {
                if code == KeyCode::Esc {
                    *stopping = true;
                    return Action::Stop;
                }
            }
            _ => self.dialog = None,
        }
        Action::Continue
    }

    pub(super) fn dialog_click(&mut self, at: Position) -> Action {
        match &self.dialog {
            Some(Dialog::Confirm(confirm)) => {
                let [no, yes] = confirm.buttons;
                if no.contains(at) || yes.contains(at) {
                    return self.answer(yes.contains(at));
                }
            }
            Some(Dialog::Deleting { .. }) => {}
            _ => self.dialog = None,
        }
        Action::Continue
    }

    fn answer(&mut self, yes: bool) -> Action {
        match self.dialog.take() {
            Some(Dialog::Confirm(confirm)) if yes => Action::Delete(confirm.id),
            _ => Action::Continue,
        }
    }

    /// When the item was scanned: with the closest directory that has a time.
    pub(super) fn scanned(&self, tree: &Tree, id: NodeId) -> Option<i64> {
        std::iter::successors(Some(id), |&id| tree.parent(id))
            .find_map(|dir| self.scans.get(&dir).copied())
    }
}
