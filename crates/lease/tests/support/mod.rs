#![allow(dead_code, reason = "each test file uses part of this")]

#[cfg(target_os = "macos")]
pub mod stand_ins;

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use adbuddy_lease::Error;
use adbuddy_lease::host::{Lookup, look_up};
use adbuddy_lease::store::Store;
use serde_json::Value;

/// Far longer than anything here takes, even on a busy Mac.
pub const LONG: Duration = Duration::from_secs(60);

pub fn driver() -> Command {
    let tests = std::env::current_exe().unwrap();
    let program = tests.parent().unwrap().with_file_name("examples/driver");
    assert!(program.exists(), "run: cargo build --examples");
    Command::new(program)
}

/// A program under test. It is killed when the test is done with it.
pub struct Running {
    pub child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
}

impl Running {
    pub fn start(command: &mut Command) -> Self {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (sender, lines) = channel();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        std::thread::spawn(move || {
            for line in stdout.lines().map_while(Result::ok) {
                let _ = sender.send(line);
            }
        });
        Self {
            stdin: child.stdin.take(),
            lines,
            child,
        }
    }

    pub fn line(&mut self) -> String {
        self.lines
            .recv_timeout(LONG)
            .expect("the program ended early or is stuck")
    }

    /// Gives it time to answer, and is sure that it does not. On a slow Mac it may not have
    /// come that far yet, which proves less but fails nothing.
    pub fn waits(&mut self) {
        let answer = self.lines.recv_timeout(Duration::from_secs(2));
        assert_eq!(answer, Err(RecvTimeoutError::Timeout));
    }

    pub fn expect(&mut self, line: &str) {
        assert_eq!(self.line(), line);
    }

    pub fn json(&mut self) -> Value {
        serde_json::from_str(&self.line()).unwrap()
    }

    /// Lets it go on from where it waits.
    pub fn go_on(&mut self) {
        self.stdin = None;
    }

    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Kills a program that a launch left running.
pub struct Leftover(pub u64);

impl Drop for Leftover {
    fn drop(&mut self) {
        if is_running(self.0) {
            signal(self.0, libc::SIGKILL);
        }
    }
}

pub fn signal(pid: u64, signal: i32) {
    // SAFETY: `kill` takes no pointers, and the tests signal only what they started.
    unsafe { libc::kill(pid as i32, signal) };
}

pub fn is_running(pid: u64) -> bool {
    matches!(look_up(pid), Lookup::Running(_))
}

pub fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let give_up = Instant::now() + LONG;
    while !done() {
        assert!(Instant::now() < give_up, "never happened: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub fn is_locked(store: &Store) -> bool {
    match store.lock(Duration::ZERO, None) {
        Ok(_) => false,
        Err(Error::LockTimeout { .. }) => true,
        Err(error) => panic!("{error}"),
    }
}

/// A process leaves the process table slightly before it lets go of its files.
pub fn wait_until_free(store: &Store) {
    wait_until("the lock is free", || !is_locked(store));
}

pub fn folder() -> (tempfile::TempDir, PathBuf) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().canonicalize().unwrap();
    (folder, path)
}
