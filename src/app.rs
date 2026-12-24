//! The main loop: feeds the scan and the keyboard into the interface.

use crate::scan::{Ingest, Scan};
use crate::tree::{NodeId, Tree, TreeError};
use crate::ui::theme::{Theme, ThemeName};
use crate::ui::{Action, Look, Progress, Ui};
use crossbeam_channel::{Receiver, after, bounded, never, select_biased};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::cursor::Show;
use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use std::io::{self, BufWriter, Stdout, stdout};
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
pub fn run(tree: Tree, scan: Option<Scan>, ui: Ui, mouse: bool) -> io::Result<()> {
    let mut screen = Screen::open(mouse).inspect_err(|_| restore())?;
    let events = read_events()?;
    let mut app = App {
        scan: scan.map(|scan| Running {
            ingest: Ingest::new(tree.root()),
            scan,
            dir: tree.root(),
            frame: 0,
        }),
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
    /// The directory that was read last.
    dir: NodeId,
    frame: usize,
}

struct App {
    tree: Tree,
    ui: Ui,
    scan: Option<Running>,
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
                select_biased! {
                    recv(events) -> event => {
                        let Ok(event) = event else { return Ok(()) };
                        if self.ui.handle(&self.tree, &event?) == Action::Quit {
                            return Ok(());
                        }
                        // Whatever else was typed in the meantime.
                        for event in events.try_iter() {
                            if self.ui.handle(&self.tree, &event?) == Action::Quit {
                                return Ok(());
                            }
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
                            self.ui.set_message(format!("The scan stopped early: {err}"));
                        }
                        if !more.unwrap_or(false) {
                            self.scan = None;
                            self.changed = true;
                            self.resort_at = Instant::now();
                            break;
                        }
                    }
                }
            }
        }
    }

    /// Adds results of the scan for a short while. Returns false once it is complete.
    fn ingest(&mut self, mut listing: crate::scan::Listing) -> Result<bool, TreeError> {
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
        execute!(stdout(), EnterAlternateScreen)?;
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
        let _ = execute!(stdout(), DisableMouseCapture, LeaveAlternateScreen, Show);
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
