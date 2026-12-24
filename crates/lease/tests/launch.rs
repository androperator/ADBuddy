//! Launches from a separate process that is stopped or killed at each step.
#![cfg(target_os = "macos")]

mod support;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use adbuddy_core::process::spawn_lock;
use adbuddy_lease::Error;
use adbuddy_lease::launch::{Journal, Outcome, Program};
use adbuddy_lease::records::LaunchProcess;
use adbuddy_lease::store::Store;
use serde_json::{Value, json};
use support::*;

struct Setup {
    _folder: tempfile::TempDir,
    path: PathBuf,
    store: Store,
}

impl Setup {
    fn new() -> Self {
        let (folder, path) = folder();
        Self {
            store: Store::new(path.join("root")),
            _folder: folder,
            path,
        }
    }

    fn seen(&self) -> PathBuf {
        self.path.join("seen")
    }

    /// Launches a program that writes down what it was given.
    fn launch(&self, stop: &str) -> Running {
        let inspect = driver().get_program().to_owned();
        self.launch_program(
            stop,
            Path::new(&inspect),
            &["inspect", self.seen().to_str().unwrap()],
        )
    }

    fn launch_program(&self, stop: &str, program: &Path, args: &[&str]) -> Running {
        Running::start(
            driver()
                .arg("launch")
                .arg(self.store.root())
                .arg(self.path.join("log"))
                .arg(stop)
                .arg(program)
                .args(args),
        )
    }

    fn wait_for_program(&self) -> Value {
        wait_until("the program runs", || self.seen().exists());
        serde_json::from_str(&std::fs::read_to_string(self.seen()).unwrap()).unwrap()
    }
}

fn pid(process: &Value) -> u64 {
    process["pid"].as_u64().unwrap()
}

#[test]
fn the_program_gets_a_clean_start_and_the_recorded_identity() {
    let setup = Setup::new();
    let mut caller = setup.launch("");
    let process = caller.json();
    let _leftover = Leftover(pid(&process));
    let seen = setup.wait_for_program();
    let id = pid(&process);
    assert_eq!(
        seen,
        json!({
            "pid": id,
            "pgid": id,
            "sid": id,
            "fds": [0, 1, 2],
            "blocked": [],
            "ignored": [],
            "env": "from the launch",
        })
    );
    assert_eq!(process["pgid"], id);
    caller.expect("identified");
    caller.expect("granted");
    caller.expect("launched");
    let log = std::fs::read_to_string(setup.path.join("log")).unwrap();
    assert_eq!(log, "to the log\n");
    // It keeps that identity, and the lock is free while its caller lives on.
    let adbuddy_lease::host::Lookup::Running(now) = adbuddy_lease::host::look_up(id) else {
        panic!("it is not running");
    };
    assert_eq!(json!(now.identity.start_sec), process["startSec"]);
    assert_eq!(json!(now.identity.start_usec), process["startUsec"]);
    assert!(!is_locked(&setup.store));
}

#[test]
fn a_caller_killed_before_permission_ends_the_launch_and_frees_the_lock() {
    for stop in ["identified", "granted"] {
        let setup = Setup::new();
        let mut caller = setup.launch(stop);
        let child = Leftover(pid(&caller.json()));
        while caller.line() != stop {}
        assert!(is_locked(&setup.store), "{stop}");
        assert!(is_running(child.0), "{stop}");
        caller.kill();
        wait_until("the waiting child ends", || !is_running(child.0));
        wait_until_free(&setup.store);
        assert!(!setup.seen().exists(), "{stop}: the program ran");
    }
}

#[test]
fn the_child_alone_keeps_the_lock_until_it_becomes_the_program() {
    let setup = Setup::new();
    let mut caller = setup.launch("granted");
    let child = Leftover(pid(&caller.json()));
    caller.expect("identified");
    caller.expect("granted");
    // Permission arrives while the child cannot act on it.
    signal(child.0, libc::SIGSTOP);
    caller.go_on();
    std::thread::sleep(Duration::from_millis(300));
    caller.kill();
    assert!(is_locked(&setup.store));
    assert!(!setup.seen().exists());
    signal(child.0, libc::SIGCONT);
    assert_eq!(pid(&setup.wait_for_program()), child.0);
    assert!(!is_locked(&setup.store));
}

#[test]
fn a_program_outlives_its_caller() {
    let setup = Setup::new();
    let mut caller = setup.launch("");
    let program = Leftover(pid(&caller.json()));
    setup.wait_for_program();
    caller.kill();
    assert!(!is_locked(&setup.store));
    assert!(is_running(program.0));
}

#[test]
fn a_child_killed_after_permission_counts_as_possibly_launched() {
    let setup = Setup::new();
    let mut caller = setup.launch("granted");
    let child = pid(&caller.json());
    let _leftover = Leftover(child);
    caller.expect("identified");
    caller.expect("granted");
    signal(child, libc::SIGKILL);
    wait_until("the child ends", || !is_running(child));
    caller.go_on();
    caller.expect("launched");
    wait_until_free(&setup.store);
}

#[test]
fn a_record_that_cannot_be_saved_stops_the_launch() {
    let setup = Setup::new();
    let mut caller = setup.launch("refuse");
    let child = pid(&caller.json());
    let _leftover = Leftover(child);
    caller.expect("identified");
    caller.expect("failed: refused by the test");
    assert!(!is_running(child));
    assert!(!setup.seen().exists());
    assert!(!is_locked(&setup.store));
}

#[test]
fn a_program_that_cannot_run_is_reported() {
    let setup = Setup::new();
    let mut caller = setup.launch_program("", Path::new("/no/such/program"), &[]);
    let child = pid(&caller.json());
    let _leftover = Leftover(child);
    caller.expect("identified");
    caller.expect("granted");
    caller.expect(&format!("exec failed {:?}", Some(libc::ENOENT)));
    assert!(!is_running(child));

    let mut caller = setup.launch_program("", Path::new("sleep"), &["60"]);
    caller.expect("failed: sleep is not an absolute path.");
}

#[test]
fn an_ended_program_is_gone_even_before_its_caller_collects_it() {
    let setup = Setup::new();
    let mut caller = setup.launch("collect");
    let program = pid(&caller.json());
    let _leftover = Leftover(program);
    setup.wait_for_program();
    // Stopped, the caller cannot collect it.
    signal(caller.child.id().into(), libc::SIGSTOP);
    signal(program, libc::SIGKILL);
    wait_until("the program is gone", || !is_running(program));
    signal(caller.child.id().into(), libc::SIGCONT);
    for step in ["identified", "granted", "launched", "ended"] {
        caller.expect(step);
    }
    // SAFETY: signal 0 only checks that the process exists.
    let left = unsafe { libc::kill(program as i32, 0) } == 0;
    assert!(!left, "it was not collected");
}

/// A descendant that stays in the group still shows that the launch has something running.
#[test]
fn a_descendant_stays_in_the_recorded_group() {
    let setup = Setup::new();
    let file = setup.seen();
    let script = format!("sleep 600 & echo $! > {}.p; mv {0}.p {0}", file.display());
    let mut caller = setup.launch_program("", Path::new("/bin/sh"), &["-c", &script]);
    let group = pid(&caller.json());
    wait_until("the shell ends", || file.exists() && !is_running(group));
    let descendant: u64 = std::fs::read_to_string(&file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let _leftover = Leftover(descendant);
    let members: Vec<u64> = adbuddy_lease::host::processes(None)
        .unwrap()
        .into_iter()
        .filter(|process| process.pgid == group)
        .map(|process| process.pid)
        .collect();
    assert_eq!(members, [descendant]);
}

struct Notes<'a>(&'a dyn Fn());

impl Journal for Notes<'_> {
    fn identified(&mut self, _: LaunchProcess) -> Result<(), Error> {
        self.0();
        Ok(())
    }

    fn granted(&mut self) -> Result<(), Error> {
        Ok(())
    }
}

/// The same for a launch, which must also let others start once its child is ready.
#[test]
fn a_launch_takes_its_turn_and_gives_it_back() {
    let setup = Setup::new();
    let section = setup.store.lock(LONG, None).unwrap();
    let identified = AtomicBool::new(false);
    let starting = spawn_lock();
    std::thread::scope(|scope| {
        let launch = scope.spawn(|| {
            let program = Program {
                path: "/usr/bin/true".into(),
                args: Vec::new(),
                env: Vec::new(),
                log: setup.path.join("log"),
            };
            let note = || {
                identified.store(true, Ordering::SeqCst);
                // On a thread of its own, or a failure would wait for itself forever.
                let (sender, taken) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    drop(spawn_lock());
                    let _ = sender.send(());
                });
                assert!(taken.recv_timeout(LONG).is_ok(), "the launch kept its turn");
            };
            section.launch(&program, &mut Notes(&note)).unwrap()
        });
        std::thread::sleep(Duration::from_millis(300));
        assert!(!identified.load(Ordering::SeqCst));
        drop(starting);
        wait_until("the launch ends", || launch.is_finished());
        let Outcome::PossiblyLaunched(mut launched) = launch.join().unwrap() else {
            panic!("it did not start");
        };
        wait_until("the program ends", || launched.has_ended());
    });
}

/// While one program is being started, a pipe made for it could leak into another.
#[test]
fn only_one_program_starts_at_a_time() {
    let (_folder, path) = folder();
    let started = path.join("started");
    let starting = spawn_lock();
    let cancel = adbuddy_core::process::Cancel::new().unwrap();
    std::thread::scope(|scope| {
        let run = scope.spawn(|| {
            adbuddy_core::process::run(
                Command::new("/usr/bin/touch").arg(&started),
                adbuddy_core::process::Limits {
                    deadline: std::time::Instant::now() + LONG,
                    stdout: 0,
                    cancel: &cancel,
                },
            )
        });
        std::thread::sleep(Duration::from_millis(300));
        assert!(!started.exists());
        drop(starting);
        assert!(run.join().unwrap().unwrap().succeeded());
        assert!(started.exists());
    });
}
