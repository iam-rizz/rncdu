//! Runs the program in a real pseudo terminal.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{LocalModes, Winsize, tcgetattr, tcsetwinsize};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(20);

struct Session {
    child: Child,
    keyboard: File,
    /// The side of the terminal that the program uses.
    terminal: File,
    output: Arc<Mutex<Vec<u8>>>,
}

impl Session {
    fn start(args: &[&str], dir: &Path) -> Self {
        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        grantpt(&master).unwrap();
        unlockpt(&master).unwrap();
        let name = ptsname(&master, Vec::new()).unwrap();
        let terminal = OpenOptions::new()
            .read(true)
            .write(true)
            .open(name.to_str().unwrap())
            .unwrap();
        let size = Winsize {
            ws_row: 24,
            ws_col: 80,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        tcsetwinsize(&terminal, size).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_rncdu"))
            .args(args)
            .current_dir(dir)
            .env("TERM", "xterm-256color")
            .env("LC_ALL", "C.UTF-8")
            .stdin(terminal.try_clone().unwrap())
            .stdout(terminal.try_clone().unwrap())
            .stderr(terminal.try_clone().unwrap())
            .spawn()
            .unwrap();

        let keyboard = File::from(master);
        let mut screen = keyboard.try_clone().unwrap();
        let output = Arc::new(Mutex::new(Vec::new()));
        let shared = Arc::clone(&output);
        thread::spawn(move || {
            let mut buffer = [0; 4096];
            while let Ok(read @ 1..) = screen.read(&mut buffer) {
                shared.lock().unwrap().extend_from_slice(&buffer[..read]);
            }
        });
        Session {
            child,
            keyboard,
            terminal,
            output,
        }
    }

    fn output(&self) -> String {
        String::from_utf8_lossy(&self.output.lock().unwrap()).into_owned()
    }

    /// Waits for the end of a scan: only then it asks whether to delete something.
    fn wait_until_idle(&mut self) {
        self.clear();
        while !self.output().contains("permanently?") {
            self.press("d");
            thread::sleep(Duration::from_millis(5));
        }
        self.press("n?");
        self.wait_for("Help");
        self.clear();
        self.press(" ");
    }

    /// Forgets what was printed so far.
    fn clear(&self) {
        self.output.lock().unwrap().clear();
    }

    fn wait_for(&self, text: &str) {
        let start = Instant::now();
        while !self.output().contains(text) {
            assert!(
                start.elapsed() < TIMEOUT,
                "no {text:?} in {:?}",
                self.output()
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn press(&mut self, keys: &str) {
        self.keyboard.write_all(keys.as_bytes()).unwrap();
    }

    fn exit(&mut self) -> ExitStatus {
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            if start.elapsed() > TIMEOUT {
                self.child.kill().unwrap();
                panic!("still running: {:?}", self.output());
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn is_normal(&self) -> bool {
        let modes = tcgetattr(&self.terminal).unwrap().local_modes;
        modes.contains(LocalModes::ICANON | LocalModes::ECHO)
    }
}

fn fixture() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir_all(tmp.path().join("data/aaaa")).unwrap();
    fs::write(tmp.path().join("data/aaaa/movie.mkv"), vec![1; 50_000]).unwrap();
    tmp
}

#[test]
fn browses_and_restores_the_terminal() {
    let tmp = fixture();
    let mut session = Session::start(&["data"], tmp.path());
    session.wait_for("aaaa/");
    assert!(!session.is_normal(), "keys must arrive one by one");
    session.press("\r");
    // Only characters that change are sent, so the names must not have any in common.
    session.wait_for("movie.mkv");
    session.press("q");
    assert!(session.exit().success());
    assert!(session.is_normal());
    for (on, off) in [
        ("\x1b[?1049h", "\x1b[?1049l"),
        ("\x1b[?1000h", "\x1b[?1000l"),
    ] {
        session.wait_for(off);
        assert!(session.output().find(on) < session.output().rfind(off));
    }
    session.wait_for("\x1b[?25h");
}

#[test]
fn quits_during_a_scan() {
    let mut session = Session::start(&["-t", "1", "/"], Path::new("/"));
    session.wait_for("Scanning");
    session.press("\x03");
    assert!(session.exit().success());
    assert!(session.is_normal());
}

#[test]
fn leaves_the_mouse_alone_if_asked() {
    let tmp = fixture();
    let mut session = Session::start(&["--no-mouse", "data"], tmp.path());
    session.wait_for("aaaa/");
    assert!(!session.output().contains("\x1b[?1000h"));
    session.press("q");
    assert!(session.exit().success());
}

#[test]
fn an_unreadable_root_never_opens_the_interface() {
    let tmp = fixture();
    let mut session = Session::start(&["missing"], tmp.path());
    assert_eq!(session.exit().code(), Some(1));
    session.wait_for("rncdu: missing: No such file or directory");
    assert!(!session.output().contains("\x1b[?1049h"));
}

#[test]
fn deletes_only_after_a_yes() {
    let tmp = fixture();
    fs::write(tmp.path().join("data/zzz.txt"), "x").unwrap();
    let inner = tmp.path().join("data/aaaa");
    let mut session = Session::start(&["data"], tmp.path());
    session.wait_for("aaaa/");
    session.press("d");
    session.wait_for("permanently?");
    session.press("\r");
    // Not Esc: followed by another key at once, that would be Alt and the key.
    for key in ["d", "n", "j", "k", "a"] {
        session.press(key);
    }
    // The window is closed. Otherwise the next one would not print anything new.
    session.wait_for("Apparent");
    assert!(inner.exists());

    session.clear();
    session.press("d");
    session.wait_for("permanently?");
    session.press("y");
    session.wait_for("Deleted");
    assert!(!inner.exists());
    assert!(tmp.path().join("data/zzz.txt").exists());

    // The next item took its place.
    session.clear();
    session.press("d");
    session.wait_for("permanently?");
    session.press("\t\r");
    session.wait_for("Empty");
    assert!(!tmp.path().join("data/zzz.txt").exists());
    session.press("q");
    assert!(session.exit().success());
    assert!(tmp.path().join("data").exists());
}

#[test]
fn read_only_deletes_nothing() {
    let tmp = fixture();
    let mut session = Session::start(&["-r", "data"], tmp.path());
    session.wait_for("aaaa/");
    session.press("d");
    session.wait_for("turned");
    session.press("y\r");
    session.press("q");
    assert!(session.exit().success());
    assert!(tmp.path().join("data/aaaa/movie.mkv").exists());
}

#[test]
fn refuses_what_changed_and_finds_it_again() {
    let tmp = fixture();
    let inner = tmp.path().join("data/aaaa");
    let mut session = Session::start(&["data"], tmp.path());
    session.wait_for("aaaa/");
    fs::rename(&inner, tmp.path().join("old")).unwrap();
    fs::create_dir(&inner).unwrap();
    fs::write(inner.join("document"), "x").unwrap();

    session.press("d");
    session.wait_for("permanently?");
    session.press("y");
    session.wait_for("Changed");
    assert!(inner.join("document").exists());

    session.press(" ");
    session.clear();
    session.press("r");
    session.wait_for("aaaa/");
    session.press("\r");
    session.wait_for("document");
    session.press("q");
    assert!(session.exit().success());
}

#[test]
fn shows_what_is_left_after_a_failure() {
    let tmp = fixture();
    let locked = tmp.path().join("data/aaaa/locked");
    fs::create_dir(&locked).unwrap();
    fs::write(locked.join("kept"), "x").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
    if fs::write(locked.join("test"), "x").is_ok() {
        // Permissions do not apply to root.
        return;
    }
    let mut session = Session::start(&["data"], tmp.path());
    session.wait_for("aaaa/");
    session.press("d");
    session.wait_for("permanently?");
    session.press("y");
    session.wait_for("denied");
    assert!(!tmp.path().join("data/aaaa/movie.mkv").exists());
    assert!(locked.join("kept").exists());

    session.press(" ");
    session.clear();
    session.press("\r");
    session.wait_for("locked");
    assert!(
        !session.output().contains("movie"),
        "the directory was scanned again"
    );
    session.press("q");
    assert!(session.exit().success());
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
}

/// A paste is not a series of key presses.
#[test]
fn pasting_deletes_nothing() {
    let tmp = fixture();
    let mut session = Session::start(&["data"], tmp.path());
    session.wait_for("aaaa/");
    assert!(session.output().contains("\x1b[?2004h"));
    session.press("\x1b[200~dyd\ry\x1b[201~");
    session.press("\r");
    session.wait_for("movie.mkv");
    session.press("q");
    assert!(session.exit().success());
    session.wait_for("\x1b[?2004l");
    assert!(tmp.path().join("data/aaaa/movie.mkv").exists());
}

#[test]
fn quitting_stops_a_deletion() {
    let tmp = fixture();
    let many = tmp.path().join("data/many");
    for dir in 0..200 {
        let dir = many.join(dir.to_string());
        fs::create_dir_all(&dir).unwrap();
        for file in 0..200 {
            fs::write(dir.join(file.to_string()), "").unwrap();
        }
    }
    let mut session = Session::start(&["-t", "2", "data"], tmp.path());
    session.wait_for("many/");
    session.press("/many\r");
    session.wait_for("1 of 2");
    session.wait_until_idle();
    session.press("d");
    session.wait_for("permanently?");
    session.press("y");
    session.press("\x03");
    assert!(session.exit().success());
    assert!(session.is_normal());
    let left = fs::read_dir(&many).map_or(0, |dir| dir.count());
    thread::sleep(Duration::from_millis(50));
    assert_eq!(fs::read_dir(&many).map_or(0, |dir| dir.count()), left);
}

#[test]
fn goes_above_the_first_directory_and_back() {
    let tmp = fixture();
    fs::write(tmp.path().join("beside.txt"), vec![1; 9000]).unwrap();
    let mut session = Session::start(&["data/aaaa"], tmp.path());
    session.wait_for("movie.mkv");
    session.press("h");
    session.wait_for("again");
    session.clear();
    session.press("h");
    session.wait_for("aaaa/");
    assert!(!session.output().contains("beside"));

    session.wait_until_idle();
    session.press("h");
    session.wait_for("again");
    session.press("h");
    session.wait_for("beside.txt");
    session.clear();
    session.press("\r\r");
    session.wait_for("movie.mkv");
    session.press("q");
    assert!(session.exit().success());
}
