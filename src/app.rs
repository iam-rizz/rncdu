//! The main loop: feeds the scan and the keyboard into the interface, and does what the
//! user asks for.

use crate::delete::{self, Deletion, Outcome, Reason, Target, Update};
use crate::format::{count, items, reason, size};
use crate::platform::name_to_os;
use crate::scan::{self, Ingest, Listing, Scan, Settings};
use crate::tree::{NodeId, Tree, TreeError};
use crate::ui::theme::{Theme, ThemeName};
use crate::ui::{Action, Look, Progress, Ui};
use crossbeam_channel::{Receiver, after, bounded, never, select_biased};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::cursor::Show;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event, MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use std::io::{self, BufWriter, ErrorKind, Stdout, stdout};
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{panic, process, thread};

/// How long the scan may keep the loop from looking at the keyboard.
const SCAN_BUDGET: Duration = Duration::from_millis(8);
/// Time between frames while scanning. Input is always drawn right away.
const FRAME: Duration = Duration::from_millis(50);
/// Large directories are sorted again at most this often while scanning,
const RESORT: Duration = Duration::from_millis(500);
/// and never use more than one part in this many of the time.
const RESORT_SHARE: u32 = 10;
/// Enough for a full screen, so that a frame reaches the terminal in one piece.
const OUTPUT_BUFFER: usize = 64 * 1024;

/// Chooses colors and characters. `env` looks up environment variables.
pub fn look(theme: ThemeName, ascii: bool, env: impl Fn(&str) -> Option<String>) -> Look {
    let var = |name| env(name).filter(|value| !value.is_empty());
    let truecolor = var("COLORTERM").is_some_and(|v| v == "truecolor" || v == "24bit");
    let theme = if var("NO_COLOR").is_some() {
        ThemeName::Mono
    } else {
        theme
    };
    let locale = ["LC_ALL", "LC_CTYPE", "LANG"].into_iter().find_map(var);
    let utf8 = cfg!(windows)
        || locale.is_some_and(|locale| {
            let locale = locale.to_ascii_lowercase();
            locale.contains("utf-8") || locale.contains("utf8")
        });
    Look {
        theme: Theme::new(theme, truecolor),
        ascii: ascii || !utf8,
        ascii_names: !utf8,
    }
}

/// Shows `tree` until the user quits. While `scan` is running, its results are added.
/// Without a scan, the data can only be looked at.
pub fn run(tree: Tree, scan: Option<Scan>, ui: Ui, mouse: bool) -> io::Result<()> {
    let mut screen = Screen::open(mouse).inspect_err(|_| restore())?;
    let events = read_events()?;
    let mut app = App {
        settings: scan.as_ref().map(|scan| scan.settings().clone()),
        scan: scan.map(|scan| Running::new(scan, tree.root())),
        deletion: None,
        tree,
        ui,
        changed: false,
        resort_at: Instant::now(),
    };
    app.run(&events, &mut screen.terminal)
}

struct Running {
    scan: Scan,
    ingest: Ingest,
    /// The directory that is scanned.
    target: NodeId,
    /// The directory that was read last.
    dir: NodeId,
    frame: usize,
}

impl Running {
    fn new(scan: Scan, target: NodeId) -> Self {
        Running {
            scan,
            ingest: Ingest::new(target),
            target,
            dir: target,
            frame: 0,
        }
    }
}

struct Deleting {
    deletion: Deletion,
    target: NodeId,
}

/// A scan and a deletion never run at the same time.
struct App {
    tree: Tree,
    ui: Ui,
    /// `None` for imported data.
    settings: Option<Settings>,
    scan: Option<Running>,
    deletion: Option<Deleting>,
    /// The tree has items that the interface has not seen.
    changed: bool,
    resort_at: Instant,
}

impl App {
    fn run(
        &mut self,
        events: &Receiver<io::Result<Event>>,
        terminal: &mut Output,
    ) -> io::Result<()> {
        loop {
            self.update();
            terminal.draw(|frame| self.ui.draw(&self.tree, unix_time(), frame))?;
            let next_frame = Instant::now() + FRAME;

            // Ends as soon as there is something to draw.
            loop {
                let (listings, tick) = match &self.scan {
                    Some(running) => (
                        running.scan.listings.clone(),
                        after(next_frame.saturating_duration_since(Instant::now())),
                    ),
                    None => (never(), never()),
                };
                let updates = match &self.deletion {
                    Some(deleting) => deleting.deletion.updates.clone(),
                    None => never(),
                };
                select_biased! {
                    recv(events) -> event => {
                        let Ok(event) = event else { return Ok(()) };
                        if self.handle(&event?).is_break() {
                            return Ok(());
                        }
                        // Whatever else was typed in the meantime.
                        for event in events.try_iter() {
                            if self.handle(&event?).is_break() {
                                return Ok(());
                            }
                        }
                        break;
                    }
                    recv(updates) -> update => {
                        match update {
                            Ok(Update::Progress { removed, path }) => {
                                self.ui.set_deleting(removed, path);
                            }
                            Ok(Update::Done(outcome)) => self.deleted(outcome),
                            // The thread always sends `Done` before it ends.
                            Err(_) => self.deletion = None,
                        }
                        break;
                    }
                    recv(tick) -> _ => break,
                    recv(listings) -> listing => {
                        let more = match listing {
                            Ok(listing) => self.ingest(listing),
                            Err(_) => Ok(false),
                        };
                        if let Err(err) = &more {
                            self.ui.show_notice("The scan stopped early", err.to_string());
                        }
                        if !more.unwrap_or(false) {
                            self.scanned();
                            break;
                        }
                    }
                }
            }
        }
    }

    /// Breaks when the user quits.
    fn handle(&mut self, event: &Event) -> ControlFlow<()> {
        match self.ui.handle(&self.tree, event) {
            Action::Continue => {}
            Action::Quit => return ControlFlow::Break(()),
            Action::Rescan => {
                let dir = self.ui.dir();
                if let Err(err) = self.rescan(dir) {
                    let hint = if err.kind() == ErrorKind::NotFound && dir != self.tree.root() {
                        ". Go up and scan again there."
                    } else {
                        ""
                    };
                    self.ui
                        .set_message(format!("Cannot scan again: {}{hint}", reason(&err)));
                }
            }
            Action::ScanAbove => {
                if let Err(err) = self.scan_above() {
                    self.ui.set_message(format!("Cannot go up: {err}"));
                }
            }
            Action::Delete(id) => self.delete(id),
            Action::Stop => {
                if let Some(deleting) = &self.deletion {
                    deleting.deletion.stop();
                }
            }
        }
        ControlFlow::Continue(())
    }

    /// Adds results of the scan for a short while. Returns false once it is complete.
    fn ingest(&mut self, mut listing: Listing) -> Result<bool, TreeError> {
        let Some(running) = &mut self.scan else {
            return Ok(false);
        };
        let start = Instant::now();
        loop {
            running.dir = running.ingest.apply(&mut self.tree, &listing)?;
            running.scan.recycle(listing);
            self.changed = true;
            if start.elapsed() >= SCAN_BUDGET {
                return Ok(true);
            }
            listing = match running.scan.listings.try_recv() {
                Ok(next) => next,
                Err(err) => return Ok(err.is_empty()),
            };
        }
    }

    /// Ends the scan.
    fn scanned(&mut self) {
        if let Some(running) = self.scan.take() {
            self.ui.set_scanned(running.target, unix_time());
        }
        self.changed = true;
        self.resort_at = Instant::now();
    }

    /// Starts to scan a directory again. Nothing changes if that is not possible.
    fn rescan(&mut self, dir: NodeId) -> io::Result<()> {
        let Some(settings) = self.settings.as_ref().filter(|_| self.is_idle()) else {
            return Ok(());
        };
        let path = self.tree.path(dir);
        let scan = scan::rescan(Path::new(&name_to_os(&path)), settings)?;
        self.ui.expect_rescan(&self.tree, dir);
        self.tree.clear(dir, &scan.root);
        let dir = self.tidy(dir);
        self.scan = Some(Running::new(scan, dir));
        Ok(())
    }

    /// Adds the directory above the root. What is known already stays as it is, only the
    /// rest is scanned.
    fn scan_above(&mut self) -> Result<(), String> {
        let Some(settings) = self.settings.as_ref().filter(|_| self.is_idle()) else {
            return Ok(());
        };
        let root = self.tree.root();
        let path = self.tree.path(root);
        let scan = scan::scan_above(Path::new(&name_to_os(&path)), settings)
            .map_err(|err| reason(&err))?;
        let old = self.tree.add_above(&scan.root);
        if let Some(old) = old.map_err(|err| err.to_string())? {
            self.ui.moved_below(&self.tree, old);
            self.scan = Some(Running::new(scan, root));
        }
        Ok(())
    }

    fn is_idle(&self) -> bool {
        self.scan.is_none() && self.deletion.is_none()
    }

    fn delete(&mut self, id: NodeId) {
        let Some(target) = Target::new(&self.tree, id).filter(|_| self.is_idle()) else {
            return;
        };
        match delete::start(target) {
            Ok(deletion) => {
                self.ui.set_deleting(0, self.tree.item(id).name.to_vec());
                self.deletion = Some(Deleting {
                    deletion,
                    target: id,
                });
            }
            Err(err) => self
                .ui
                .set_message(format!("Cannot delete: {}", reason(&err))),
        }
    }

    /// Brings the tree in line with what a deletion has done.
    fn deleted(&mut self, outcome: Outcome) {
        let Some(Deleting { target, .. }) = self.deletion.take() else {
            return;
        };
        self.ui.finish_deleting();
        let removed = items(outcome.removed);
        if outcome.complete {
            let before = self.tree.item(self.tree.root()).disk;
            self.remove(target);
            let freed = before - self.tree.item(self.tree.root()).disk;
            self.ui
                .set_message(format!("Deleted {removed}, {}", size(freed)));
            return;
        }

        if outcome.failed == 0 {
            self.ui.set_message(format!("Stopped after {removed}"));
        } else {
            let outdated = outcome.removed == 0
                && outcome.failures.iter().any(|f| match &f.reason {
                    Reason::Changed | Reason::NotScanned => true,
                    Reason::Io(err) => err.kind() == ErrorKind::NotFound,
                    _ => false,
                });
            let text = match outcome.removed {
                0 if outdated => "Nothing was deleted. Press r to scan the directory again.",
                0 => "Nothing was deleted.",
                _ => &format!(
                    "{removed} deleted, {} could not be deleted.",
                    count(outcome.failed)
                ),
            };
            let more = outcome.failed - outcome.failures.len() as u64;
            let failures = outcome.failures.into_iter();
            let failures = failures.map(|f| (f.path, f.reason.to_string())).collect();
            self.ui.show_failures(text.to_owned(), failures, more);
        }
        // Some of it is gone. Only a look at the disk can tell what is left.
        if outcome.removed > 0
            && let Err(err) = self.rescan(target)
        {
            if err.kind() == ErrorKind::NotFound {
                self.remove(target);
            } else {
                self.tree.mark_error(target, err.raw_os_error());
                self.ui.refresh(&self.tree);
            }
        }
    }

    fn remove(&mut self, id: NodeId) {
        self.ui.forget(id);
        self.tree.remove(id);
        self.tidy(self.tree.root());
    }

    /// Call after items were removed. Returns the current id of `id`.
    fn tidy(&mut self, id: NodeId) -> NodeId {
        if !self.tree.is_sparse() {
            self.ui.refresh(&self.tree);
            return id;
        }
        let moved = self.tree.compact();
        self.ui.relocate(&self.tree, &moved);
        moved.get(id).unwrap_or(self.tree.root())
    }

    /// Brings the interface up to date before a frame.
    fn update(&mut self) {
        let progress = self.scan.as_mut().map(|running| {
            running.frame += 1;
            Progress {
                path: self.tree.path(running.dir),
                // The spinner turns at half the frame rate, which is easier on the eye.
                frame: running.frame / 2,
            }
        });
        self.ui.set_progress(progress);

        let start = Instant::now();
        if self.changed && start >= self.resort_at {
            self.changed = false;
            self.ui.refresh(&self.tree);
            if self.ui.is_large() {
                let end = Instant::now();
                self.resort_at = end + RESORT.max((end - start) * RESORT_SHARE);
            }
        }
    }
}

/// Whether there is something for `restore` to do.
static FULL_SCREEN: AtomicBool = AtomicBool::new(false);

type Output = Terminal<CrosstermBackend<BufWriter<Stdout>>>;

/// The terminal in full screen mode. Goes back to normal when dropped.
struct Screen {
    terminal: Output,
}

impl Screen {
    fn open(mouse: bool) -> io::Result<Self> {
        FULL_SCREEN.store(true, Ordering::Relaxed);
        enable_raw_mode()?;
        let output = BufWriter::with_capacity(OUTPUT_BUFFER, stdout());
        let screen = Screen {
            terminal: Terminal::new(CrosstermBackend::new(output))?,
        };
        execute!(stdout(), EnterAlternateScreen, EnableBracketedPaste)?;
        if mouse {
            execute!(stdout(), EnableMouseCapture)?;
        }
        Ok(screen)
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        restore();
    }
}

/// Does as much as possible: after an error there is nothing better to do.
fn restore() {
    if FULL_SCREEN.swap(false, Ordering::Relaxed) {
        let _ = execute!(
            stdout(),
            DisableMouseCapture,
            DisableBracketedPaste,
            LeaveAlternateScreen,
            Show
        );
        let _ = disable_raw_mode();
    }
}

/// Makes every panic end the program, with a message that stays visible. Without this, a
/// scan that lost a thread would show incomplete totals as if nothing had happened.
pub fn exit_on_panic() {
    let report = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        restore();
        report(info);
        // The main thread ends the program by itself, and cleans up on the way.
        if thread::current().name() != Some("main") {
            process::exit(101);
        }
    }));
}

/// Reads the keyboard and mouse on a thread of its own, because waiting for them cannot
/// be combined with waiting for the scan. The thread ends with the process.
fn read_events() -> io::Result<Receiver<io::Result<Event>>> {
    let (tx, events) = bounded(64);
    thread::Builder::new()
        .name("rncdu-input".to_owned())
        .spawn(move || {
            loop {
                let event = event::read();
                if matches!(&event, Ok(Event::Mouse(mouse)) if !is_used(mouse.kind)) {
                    continue;
                }
                let failed = event.is_err();
                if tx.send(event).is_err() || failed {
                    return;
                }
            }
        })?;
    Ok(events)
}

/// Terminals report every movement of the mouse. Those would only cause useless frames.
fn is_used(kind: MouseEventKind) -> bool {
    use MouseEventKind::{Down, ScrollDown, ScrollUp};
    matches!(kind, Down(_) | ScrollUp | ScrollDown)
}

fn unix_time() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| i64::try_from(time.as_secs()).unwrap_or(i64::MAX))
}
