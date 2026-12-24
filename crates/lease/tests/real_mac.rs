//! The operations on this Mac itself, with real processes and connections.
//!
//! The emulator is a stand-in and so is the adb server, which only this test talks to. The
//! stand-in takes a console port that Android tools use, so the ports are ones that few
//! emulators get to, and never the odd ones that adb looks at by itself.
#![cfg(target_os = "macos")]

mod support;

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use adbuddy_core::adb::{Adb, AdbSource};
use adbuddy_core::host::Host;
use adbuddy_core::process::Cancel;
use adbuddy_lease::acquire::{Acquired, Request, Wanted};
use adbuddy_lease::boot::Start;
use adbuddy_lease::engine::Engine;
use adbuddy_lease::records::Owner;
use adbuddy_lease::store::Store;
use adbuddy_lease::world::Signal;
use adbuddy_lease::{Code, Error, Mac, host};
use serde_json::json;
use support::*;

const LEASE: &str = "00aa00aa";

fn read_request(stream: &mut TcpStream) -> Option<String> {
    let mut length = [0; 4];
    stream.read_exact(&mut length).ok()?;
    let length = usize::from_str_radix(std::str::from_utf8(&length).ok()?, 16).ok()?;
    let mut text = vec![0; length];
    stream.read_exact(&mut text).ok()?;
    String::from_utf8(text).ok()
}

/// The part of adb and Android that leases need, for the one emulator that `running` names.
struct Android {
    running: PathBuf,
    is_booted: AtomicBool,
    /// Which process it was written for: a new emulator starts without one.
    marker: Mutex<(u64, String)>,
}

impl Android {
    /// Starts an adb server that only this test talks to.
    fn serve(root: &Path) -> (Arc<Self>, u16) {
        let android = Arc::new(Self {
            running: root.join("running"),
            is_booted: true.into(),
            marker: Mutex::default(),
        });
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = android.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                server.answer(stream.unwrap());
            }
        });
        (android, port)
    }

    /// The console port, the process and the adb server's port that it was started with.
    fn emulator(&self) -> Option<(u64, u64, u64)> {
        let text = std::fs::read_to_string(&self.running).ok()?;
        let numbers: Vec<u64> = text.split(' ').map(|part| part.parse().unwrap()).collect();
        is_running(numbers[1]).then(|| (numbers[0], numbers[1], numbers[2]))
    }

    fn boot_id(pid: u64) -> String {
        format!("0b2f7a52-8a1c-4e9e-9a53-{pid:012x}")
    }

    fn answer(&self, mut stream: TcpStream) {
        let Some(request) = read_request(&mut stream) else {
            return;
        };
        let emulator = self.emulator();
        if request == "host:devices" {
            let list = emulator.map_or(String::new(), |(port, ..)| {
                format!("emulator-{port}\tdevice\n")
            });
            let _ = write!(stream, "OKAY{:04x}{list}", list.len());
            return;
        }
        let Some((port, pid, _)) = emulator else {
            let _ = stream.write_all(b"FAIL0004gone");
            return;
        };
        assert_eq!(request, format!("host:transport:emulator-{port}"));
        stream.write_all(b"OKAY").unwrap();
        let command = read_request(&mut stream).unwrap();
        let mut marker = self.marker.lock().unwrap();
        if marker.0 != pid {
            *marker = (pid, String::new());
        }
        let output = if command.contains("; echo ==; ") {
            format!("{}\n==\n{}", marker.1, Self::boot_id(pid))
        } else if command.ends_with("boot_id") {
            Self::boot_id(pid)
        } else if command.ends_with("getprop sys.boot_completed") {
            let is_booted = self.is_booted.load(Ordering::SeqCst);
            if is_booted { "1" } else { "" }.into()
        } else {
            if command.contains("rm -f") {
                assert!(command.contains(&marker.1));
                marker.1.clear();
            } else if let Some((_, rest)) = command.split_once("echo ") {
                marker.1 = rest.split(' ').next().unwrap().into();
            }
            marker.1.clone()
        };
        let output = output + "\n";
        let length = (output.len() as u32).to_le_bytes();
        let reply = [
            b"OKAY\x01",
            &length[..],
            output.as_bytes(),
            b"\x03\x01\0\0\0\0",
        ];
        stream.write_all(&reply.concat()).unwrap();
    }
}

/// Emulators on this Mac share these ports, so only one test at a time looks for one.
static PORTS: Mutex<()> = Mutex::new(());

fn free_port() -> u16 {
    let is_free = |port: &u16| TcpListener::bind((Ipv4Addr::LOCALHOST, *port)).is_ok();
    [5578, 5580, 5582, 5584]
        .into_iter()
        .find(is_free)
        .expect("emulators use every port this test could take")
}

fn mac(adb: &Path, emulator: &Path, adb_port: u16, avd_home: &Path) -> Mac {
    let vars = [
        ("ANDROID_AVD_HOME", avd_home.as_os_str().to_owned()),
        ("ANDROID_ADB_SERVER_PORT", adb_port.to_string().into()),
    ];
    let host = Host {
        vars: vars.map(|(name, value)| (name.to_owned(), value)).into(),
        ..Host::default()
    };
    let adb = Adb {
        path: adb.into(),
        source: AdbSource::AdbOption,
    };
    let token = avd_home.with_file_name("console-token");
    std::fs::write(&token, "secret").unwrap();
    Mac::new(Ok(adb), Ok(emulator.into()), &host)
        .unwrap()
        .with_console_token(token)
}

fn create_avd(root: &Path, name: &str) -> PathBuf {
    let content = root.join("avd").join(format!("{name}.avd"));
    std::fs::create_dir_all(&content).unwrap();
    std::fs::write(content.join("config.ini"), "a=b").unwrap();
    std::fs::write(root.join("avd").join(format!("{name}.ini")), "a=b").unwrap();
    content
}

#[test]
fn a_lease_is_checked_and_released_on_a_running_emulator() {
    let (_folder, root) = folder();
    let avd = format!("adbuddy-test-{}", std::process::id());
    let content = create_avd(&root, &avd);
    let (android, adb_port) = Android::serve(&root);

    let _turn = PORTS.lock().unwrap_or_else(|error| error.into_inner());
    let port = free_port();
    let mut emulator = Running::start(
        driver()
            .args(["-avd", &avd, "-port", &port.to_string()])
            .env("ANDROID_AVD_HOME", root.join("avd"))
            .env("ANDROID_ADB_SERVER_PORT", adb_port.to_string()),
    );
    emulator.expect("ready");
    let pid = u64::from(emulator.child.id());
    let host::Lookup::Running(process) = host::look_up(pid) else {
        panic!("it runs");
    };
    *android.marker.lock().unwrap() = (pid, LEASE.into());
    let serial = format!("emulator-{port}");
    let none = Path::new("/none");
    let world = mac(none, none, adb_port, &root.join("avd"));

    let store = Store::new(root.join("devices"));
    drop(store.lock(LONG, None).unwrap());
    let record = json!({
        "schema": 2, "kind": "lease", "id": LEASE, "avd": avd, "path": content,
        "serial": serial, "port": port, "endpoint": format!("tcp:127.0.0.1:{adb_port}"),
        "note": null, "createdAt": "2026-01-01T00:00:00.000Z",
        "updatedAt": "2026-01-01T00:00:00.000Z", "launch": null, "purpose": "test",
        "owner": { "label": null, "worktree": null, "host": null },
        "acquiredAt": "2026-01-01T00:00:00.000Z", "expiresAt": "2026-01-01T01:00:00.000Z",
        "pinned": false, "replaces": null, "state": "ready",
        "session": { "bootId": Android::boot_id(pid), "process": {
            "pid": pid, "startSec": process.identity.start_sec,
            "startUsec": process.identity.start_usec,
        } },
    });
    let file = root.join("devices/leases").join(format!("{avd}.json"));
    std::fs::write(&file, record.to_string()).unwrap();

    let engine = Engine {
        world: &world,
        store: store.clone(),
        cancel: None,
    };
    let expired = engine.check(LEASE, None, &[]).unwrap_err();
    assert_eq!(expired.code(), Code::LeaseExpired);
    engine.renew(LEASE, LONG).unwrap();
    let checked = engine.check(LEASE, Some(&serial), &[&avd]).unwrap();
    assert_eq!(checked.boot_id, Android::boot_id(pid));

    let released = engine.release(LEASE, true).unwrap();
    assert!(released.stopped);
    // It ended itself, as asked over its console.
    assert_eq!(emulator.child.wait().unwrap().code(), Some(0));
    assert_eq!(android.marker.lock().unwrap().1, "");
    assert!(!file.exists());
}

#[test]
fn starts_the_adb_server_if_none_answers() {
    let (_folder, root) = folder();
    let adb = root.join("adb");
    let asked = root.join("asked");
    let script = format!("#!/bin/sh\necho \"$@\" >> '{}'\n", asked.display());
    std::fs::write(&adb, script).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&adb, mode).unwrap();
    // Nothing answers here: it was free a moment ago.
    let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    let world = mac(&adb, Path::new("/none"), port, &root.join("avd"));
    let engine = Engine {
        world: &world,
        store: Store::new(root.join("devices")),
        cancel: None,
    };
    let error = engine.release(LEASE, true).unwrap_err();
    assert_eq!(error.code(), Code::LeaseNotFound);
    let asked = std::fs::read_to_string(asked).unwrap();
    assert_eq!(asked, format!("-P {port} start-server\n"));
}

/// An SDK with a stand-in for the emulator, and one AVD to run on it.
struct Sdk {
    android: Arc<Android>,
    adb_port: u16,
    world: Mac,
    store: Store,
    avd: String,
    port: u16,
    cancel: Cancel,
    root: PathBuf,
    _folder: tempfile::TempDir,
    _turn: MutexGuard<'static, ()>,
}

/// The emulator's launcher becomes the program that is the emulator.
const BECOMES: &str = r#"exec "$emulator" "$@""#;

impl Sdk {
    fn new(launcher: &str) -> Self {
        let turn = PORTS.lock().unwrap_or_else(|error| error.into_inner());
        let (folder, root) = folder();
        let avd = format!("adbuddy-test-{}", root.file_name().unwrap().display());
        let avd = avd.replace("-.", "-");
        create_avd(&root, &avd);
        let programs = root.join("emulator/qemu/darwin-aarch64");
        std::fs::create_dir_all(&programs).unwrap();
        let emulator = programs.join("qemu-system-aarch64-headless");
        std::fs::copy(driver().get_program(), &emulator).unwrap();
        let start = root.join("emulator/emulator");
        let script = format!("#!/bin/sh\nemulator='{}'\n{launcher}\n", emulator.display());
        std::fs::write(&start, script).unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(&start, mode).unwrap();
        let (android, adb_port) = Android::serve(&root);
        Self {
            android,
            adb_port,
            world: mac(Path::new("/none"), &start, adb_port, &root.join("avd")),
            store: Store::new(root.join("devices")),
            avd,
            port: free_port(),
            cancel: Cancel::new().unwrap(),
            root,
            _folder: folder,
            _turn: turn,
        }
    }

    fn engine(&self) -> Engine<'_> {
        Engine {
            world: &self.world,
            store: self.store.clone(),
            cancel: Some(&self.cancel),
        }
    }

    fn acquire(&self, time: Duration, boot_limit: Duration) -> Result<Acquired, Error> {
        self.engine().acquire(&Request {
            wanted: Wanted::Avd {
                name: self.avd.clone(),
                take_running: false,
                reclaim: false,
            },
            port: Some(self.port),
            purpose: "test".into(),
            owner: Owner {
                label: None,
                worktree: None,
                host: None,
            },
            time,
            wait: Duration::ZERO,
            start: Start {
                boot_limit,
                ..Start::default()
            },
        })
    }

    fn record(&self) -> Option<serde_json::Value> {
        let file = self.root.join(format!("devices/leases/{}.json", self.avd));
        serde_json::from_slice(&std::fs::read(file).ok()?).ok()
    }

    fn log(&self) -> String {
        let logs = std::fs::read_dir(self.root.join("devices/logs")).unwrap();
        logs.map(|log| std::fs::read_to_string(log.unwrap().path()).unwrap())
            .collect()
    }
}

impl Drop for Sdk {
    fn drop(&mut self) {
        if let Some((_, pid, _)) = self.android.emulator() {
            signal(pid, libc::SIGKILL);
        }
    }
}

const HOUR: Duration = Duration::from_secs(3600);

#[test]
fn an_emulator_is_started_restarted_and_stopped() {
    let sdk = Sdk::new(BECOMES);
    let acquired = sdk.acquire(HOUR, LONG).unwrap();
    let ready = &acquired.ready;
    let first = ready.launch.as_ref().unwrap();
    let (port, pid, adb_port) = sdk.android.emulator().unwrap();
    assert_eq!(first.pid, pid);
    assert_eq!(ready.serial, format!("emulator-{}", sdk.port));
    assert_eq!((port, adb_port), (sdk.port.into(), sdk.adb_port.into()));
    assert_eq!(std::fs::read_to_string(&first.log).unwrap(), "ready\n");
    let checked = sdk.engine().check(&ready.lease, Some(&ready.serial), &[]);
    assert_eq!(checked.unwrap().boot_id, Android::boot_id(pid));
    let held = sdk.acquire(HOUR, LONG).unwrap_err();
    assert_eq!(held.code(), Code::LeaseHeld);

    // Without the program nothing could be started again, so nothing is stopped.
    let program = sdk
        .root
        .join("emulator/qemu/darwin-aarch64/qemu-system-aarch64-headless");
    let aside = program.with_extension("aside");
    std::fs::rename(&program, &aside).unwrap();
    let missing = sdk.engine().restart(&ready.lease, &Start::default());
    assert_eq!(missing.unwrap_err().code(), Code::AndroidSdkToolMissing);
    assert_eq!(sdk.android.emulator().unwrap().1, pid);
    std::fs::rename(&aside, &program).unwrap();

    let again = sdk
        .engine()
        .restart(&ready.lease, &Start::default())
        .unwrap();
    let second = again.launch.unwrap();
    assert_eq!((&again.lease, &again.serial), (&ready.lease, &ready.serial));
    assert!(!is_running(pid));
    assert_eq!(sdk.android.emulator().unwrap().1, second.pid);

    assert!(sdk.engine().release(&ready.lease, true).unwrap().stopped);
    assert!(!is_running(second.pid));
    assert_eq!(sdk.record(), None);
}

#[test]
fn an_emulator_that_its_launcher_waits_for_is_known_by_their_group() {
    let sdk = Sdk::new(r#""$emulator" "$@"; exit $?"#);
    let acquired = sdk.acquire(HOUR, LONG).unwrap();
    let launcher = acquired.ready.launch.unwrap().pid;
    let pid = sdk.android.emulator().unwrap().1;
    assert_ne!(launcher, pid);
    let released = sdk.engine().release(&acquired.ready.lease, true).unwrap();
    assert!(released.stopped);
    assert!(!is_running(launcher) && !is_running(pid));
}

#[test]
fn an_emulator_that_does_not_come_up_can_be_cleared() {
    let sdk = Sdk::new("echo 'no license'; exit 1");
    let error = sdk.acquire(HOUR, LONG).unwrap_err();
    assert_eq!(error.code(), Code::EmulatorStartFailed);
    assert_eq!(sdk.log(), "no license\n");
    // This emulator is on no list of those that leave nothing outside their group.
    assert_eq!(sdk.record().unwrap()["state"], "failed");
    sdk.engine().recover(&sdk.avd).unwrap();
    assert_eq!(sdk.record(), None);
    drop(sdk);

    let sdk = Sdk::new(BECOMES);
    sdk.android.is_booted.store(false, Ordering::SeqCst);
    let error = sdk.acquire(HOUR, Duration::from_secs(10)).unwrap_err();
    assert_eq!(error.code(), Code::EmulatorBootTimeout);
    assert_eq!(sdk.log(), "ready\n", "it had started");
    assert_eq!(sdk.android.emulator(), None);
    assert_eq!(sdk.record(), None);
}

#[test]
fn a_boot_that_is_canceled_can_be_released() {
    let sdk = Sdk::new(BECOMES);
    sdk.android.is_booted.store(false, Ordering::SeqCst);
    let error = std::thread::scope(|scope| {
        let sdk = &sdk;
        scope.spawn(|| {
            wait_until("it runs", || sdk.android.emulator().is_some());
            sdk.cancel.request();
        });
        sdk.acquire(HOUR, LONG).unwrap_err()
    });
    assert_eq!(error.code(), Code::Canceled);
    let record = sdk.record().unwrap();
    assert_eq!(record["state"], "failed");
    let pid = sdk.android.emulator().expect("it goes on").1;

    let engine = Engine {
        cancel: None,
        ..sdk.engine()
    };
    let released = engine.release(record["id"].as_str().unwrap(), true);
    assert!(released.unwrap().stopped);
    assert!(!is_running(pid));
}

#[test]
fn an_emulator_that_does_not_stop_is_ended_by_a_signal() {
    let sdk = Sdk::new(&format!("export DRIVER_STUBBORN=1; {BECOMES}"));
    let acquired = sdk.acquire(Duration::from_secs(60), LONG).unwrap();
    let pid = acquired.ready.launch.unwrap().pid;
    // As if a minute had passed.
    let file = sdk.root.join(format!("devices/leases/{}.json", sdk.avd));
    let mut record = sdk.record().unwrap();
    record["expiresAt"] = record["acquiredAt"].clone();
    std::fs::write(file, record.to_string()).unwrap();

    let recovered = sdk.engine().recover(&sdk.avd).unwrap();
    assert_eq!(recovered[0].signaled, [Signal::Terminate]);
    assert!(!is_running(pid));
    assert_eq!(sdk.record(), None);
}
