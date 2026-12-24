//! The operations on this Mac itself, with real processes and connections.
//!
//! The emulator is a stand-in and so is the adb server, which only this test talks to. The
//! stand-in takes a console port that Android tools use, so the ports are ones that few
//! emulators get to, and never the odd ones that adb looks at by itself.
#![cfg(target_os = "macos")]

mod support;

use std::net::{Ipv4Addr, TcpListener};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Duration;

use adbuddy_lease::boot::Start;
use adbuddy_lease::engine::Engine;
use adbuddy_lease::store::Store;
use adbuddy_lease::world::Signal;
use adbuddy_lease::{Code, host};
use serde_json::json;
use support::stand_ins::*;
use support::*;

const LEASE: &str = "00aa00aa";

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
