//! Starts and stops a stand-in for the emulator, as on a computer without leases.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use adbuddy_core::adb::{Adb, Choice, Session};
use adbuddy_core::emulator::{self, Mode, Running, Start, Stopped, Which};
use adbuddy_core::host::Host;
use adbuddy_core::process::Cancel;
use adbuddy_core::{Code, Error, Result};

struct Fixture {
    folder: tempfile::TempDir,
    host: Host,
    adb: Adb,
    cancel: Cancel,
}

impl Fixture {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        for tool in ["adb", "emulator"] {
            let real = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
            symlink(real.join(tool), root.join(tool)).unwrap();
        }
        for name in ["Pixel", "Other"] {
            let avd = root.join("avd").join(format!("{name}.avd"));
            fs::create_dir_all(&avd).unwrap();
            fs::write(avd.join("config.ini"), "a=b").unwrap();
            let pointer = format!("path={}", avd.display());
            fs::write(root.join(format!("avd/{name}.ini")), pointer).unwrap();
        }
        fs::write(root.join("avd/Broken.ini"), "path=/none").unwrap();
        let mut host = Host::default();
        let home = root.join("avd").into_os_string();
        host.vars.insert("ANDROID_AVD_HOME".into(), home);
        let choice = Choice {
            adb: Some(root.join("adb")),
            ..Choice::default()
        };
        let adb = Adb::locate(&choice, &host).unwrap();
        Self {
            folder,
            host,
            adb,
            cancel: Cancel::new().unwrap(),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn set(&self, name: &str) {
        fs::write(self.path(name), "").unwrap();
    }

    fn runs(&self, avd: &str) {
        fs::write(self.path("running"), avd).unwrap();
    }

    fn lines(&self, name: &str) -> Vec<String> {
        let text = fs::read_to_string(self.path(name)).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }

    fn start_within(&self, request: &Start, seconds: u64) -> Result<Running> {
        let session = Session {
            deadline: Instant::now() + Duration::from_secs(seconds),
            cancel: &self.cancel,
        };
        let program = || Ok(self.path("emulator"));
        emulator::start(&self.adb, program, &self.host, request, session)
    }

    fn start(&self, request: &Start) -> Result<Running> {
        self.start_within(request, 60)
    }

    fn stop(&self, which: Which, seconds: u64) -> Result<Stopped> {
        let session = Session {
            deadline: Instant::now() + Duration::from_secs(seconds),
            cancel: &self.cancel,
        };
        emulator::stop(&self.adb, &self.host, &which, session)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // Ends the stand-in.
        let _ = fs::remove_file(self.path("running"));
    }
}

fn asked(avd: &str) -> Start {
    Start {
        avd: avd.into(),
        mode: Mode::Cold,
        headless: false,
        reuse: false,
        developer_options: false,
    }
}

fn pixel() -> Which {
    Which::Avd("Pixel".into())
}

#[track_caller]
fn fails<T: std::fmt::Debug>(result: Result<T>, code: Code) -> Error {
    let error = result.unwrap_err();
    assert_eq!(error.code, code, "{error:?}");
    error
}

#[test]
fn starts_an_emulator_that_goes_on_by_itself() {
    let it = Fixture::new();
    let request = Start {
        headless: true,
        developer_options: true,
        ..asked("Pixel")
    };
    let running = it.start(&request).unwrap();
    assert_eq!(
        (&*running.avd, &*running.serial),
        ("Pixel", "emulator-5554")
    );
    assert!(running.started);
    let options = "-avd Pixel -no-snapshot-load -no-boot-anim -crash-report-mode disabled \
                   -no-window -no-audio";
    assert_eq!(it.lines("launches"), [options]);
    assert!(it.lines("calls").last().unwrap().contains("adb_enabled 1"));
    assert_eq!(it.lines("changed"), ["Pixel"]);
    // Ctrl-C in the terminal that started it must not reach it.
    assert_eq!(it.lines("group"), it.lines("pid"));

    let log = running.log.unwrap();
    let home = it.path("avd");
    let said = fs::read_to_string(&log).unwrap();
    assert_eq!(said, format!("home={}\nproblem\n", home.display()));
    let mode = fs::metadata(&log).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    fs::remove_file(log).unwrap();
}

#[test]
fn starts_as_asked() {
    assert_eq!(Mode::Quick.options(false)[0], "-no-boot-anim");
    assert_eq!(Mode::Wipe.options(false)[0], "-wipe-data");
}

#[test]
fn uses_a_running_emulator_only_if_asked() {
    let it = Fixture::new();
    it.runs("Pixel");
    let refused = fails(it.start(&asked("Pixel")), Code::EmulatorAlreadyRunning);
    assert_eq!(refused.details["serial"], "emulator-5554");
    let reuse = Start {
        reuse: true,
        ..asked("Pixel")
    };
    let running = it.start(&reuse).unwrap();
    assert!(!running.started && running.log.is_none());
    assert_eq!(it.lines("launches"), [""; 0]);
    assert!(!it.lines("calls").iter().any(|it| it.contains("settings")));

    // One that is still starting is waited for, but not forever.
    fs::write(it.path("slow"), "Pixel").unwrap();
    let slow = fails(it.start_within(&reuse, 2), Code::EmulatorBootTimeout);
    assert_eq!(slow.details["serial"], "emulator-5554");
    assert!(!slow.details.contains_key("log"));

    // Whoever cancels that has left nothing of their own.
    fs::remove_file(it.path("calls")).unwrap();
    let canceled = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !it.lines("calls").iter().any(|it| it.contains("getprop")) {
                std::thread::sleep(Duration::from_millis(20));
            }
            it.cancel.request();
        });
        fails(it.start(&reuse), Code::Canceled)
    });
    assert!(canceled.details.is_empty(), "{canceled:?}");
}

#[test]
fn needs_an_avd_with_its_files() {
    let it = Fixture::new();
    fails(it.start(&asked("Missing")), Code::EmulatorNotFound);
    let broken = fails(it.start(&asked("Broken")), Code::EmulatorNotFound);
    assert_eq!(broken.details["problem"], "missingFolder");
    assert_eq!(it.lines("launches"), [""; 0]);
}

#[test]
fn says_where_to_find_out_why_an_emulator_ended() {
    let it = Fixture::new();
    it.set("refuses");
    let ended = fails(it.start(&asked("Pixel")), Code::EmulatorStartFailed);
    assert_eq!(ended.details["exited"], true);
    let log = ended.details["log"].as_str().unwrap();
    assert!(fs::read_to_string(log).unwrap().contains("problem"));
    fs::remove_file(log).unwrap();
}

#[test]
fn an_emulator_that_was_not_waited_for_is_named() {
    let it = Fixture::new();
    fs::write(it.path("slow"), "Pixel").unwrap();
    let slow = fails(
        it.start_within(&asked("Pixel"), 4),
        Code::EmulatorBootTimeout,
    );
    assert_eq!(slow.details["avd"], "Pixel");
    fs::remove_file(slow.details["log"].as_str().unwrap()).unwrap();
    assert!(it.path("running").exists(), "it is left as it is");

    let it = Fixture::new();
    fs::write(it.path("slow"), "Pixel").unwrap();
    let canceled = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !it.path("pid").exists() {
                std::thread::sleep(Duration::from_millis(20));
            }
            it.cancel.request();
        });
        fails(it.start(&asked("Pixel")), Code::Canceled)
    });
    assert_eq!(canceled.details["avd"], "Pixel");
    fs::remove_file(canceled.details["log"].as_str().unwrap()).unwrap();
    assert!(it.path("running").exists());
}

#[test]
fn an_emulator_without_the_settings_is_still_up() {
    let it = Fixture::new();
    it.runs("Pixel");
    it.set("locked");
    let request = Start {
        reuse: true,
        developer_options: true,
        ..asked("Pixel")
    };
    let failed = fails(it.start(&request), Code::EmulatorSetupFailed);
    assert_eq!(failed.details["serial"], "emulator-5554");
    assert_eq!(failed.details["started"], false);
}

#[test]
fn another_emulator_that_gets_the_serial_is_not_the_one() {
    let it = Fixture::new();
    it.runs("Pixel");
    fs::write(it.path("next"), "Other").unwrap();
    let request = Start {
        reuse: true,
        developer_options: true,
        ..asked("Pixel")
    };
    let failed = fails(it.start(&request), Code::EmulatorSetupFailed);
    assert_eq!(failed.details["avd"], "Pixel");
    assert_eq!(it.lines("changed"), [""; 0]);

    // While Android on the right one is still starting.
    it.runs("Pixel");
    fs::write(it.path("slow"), "Pixel").unwrap();
    fs::write(it.path("next"), "Other").unwrap();
    let slow = fails(it.start_within(&request, 3), Code::EmulatorBootTimeout);
    assert!(!slow.details.contains_key("serial"), "{slow:?}");
    assert_eq!(it.lines("changed"), [""; 0]);
}

#[test]
fn finds_the_emulator_again_after_adb_numbers_anew() {
    let it = Fixture::new();
    it.runs("Pixel");
    it.set("restarts");
    let request = Start {
        reuse: true,
        developer_options: true,
        ..asked("Pixel")
    };
    assert_eq!(it.start(&request).unwrap().serial, "emulator-5554");
    assert_eq!(it.lines("changed"), ["Pixel"]);
}

#[test]
fn stops_by_name_or_serial() {
    for which in [pixel(), Which::Serial("emulator-5554".into())] {
        let it = Fixture::new();
        it.runs("Pixel");
        let stopped = it.stop(which.clone(), 20).unwrap();
        let expected = ("Pixel", "emulator-5554", true);
        assert_eq!((&*stopped.avd, &*stopped.serial, stopped.stopped), expected);
        fails(it.stop(which, 20), Code::EmulatorNotRunning);
    }
}

#[test]
fn stops_nothing_else() {
    let it = Fixture::new();
    it.runs("Other");
    fails(it.stop(pixel(), 20), Code::EmulatorNotRunning);
    fails(
        it.stop(Which::Avd("Missing".into()), 20),
        Code::EmulatorNotFound,
    );
    fails(
        it.stop(Which::Serial("PHONE1".into()), 20),
        Code::EmulatorNotRunning,
    );
    // Such as one that Gradle manages.
    it.runs("Unlisted");
    let serial = Which::Serial("emulator-5554".into());
    fails(it.stop(serial, 20), Code::EmulatorUnknownAvd);
    assert!(!it.lines("calls").iter().any(|it| it.contains("kill")));
}

#[test]
fn says_if_an_emulator_does_not_go() {
    let it = Fixture::new();
    it.runs("Pixel");
    it.set("stuck");
    let stuck = fails(it.stop(pixel(), 3), Code::EmulatorStopFailed);
    assert_eq!(stuck.details["avd"], "Pixel");
}

#[test]
fn a_canceled_stop_says_whether_it_has_begun() {
    let it = Fixture::new();
    it.runs("Pixel");
    it.set("stuck");
    let canceled = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !it.lines("calls").iter().any(|it| it.contains("kill")) {
                std::thread::sleep(Duration::from_millis(20));
            }
            it.cancel.request();
        });
        fails(it.stop(pixel(), 20), Code::EmulatorStopFailed)
    });
    assert_eq!(canceled.details["avd"], "Pixel");
    assert_eq!(canceled.details["serial"], "emulator-5554");

    let it = Fixture::new();
    it.runs("Pixel");
    it.cancel.request();
    fails(it.stop(pixel(), 20), Code::Canceled);
    assert!(!it.lines("calls").iter().any(|it| it.contains("kill")));
}
