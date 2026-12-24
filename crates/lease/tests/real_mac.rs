//! The operations on this Mac itself, with real processes and connections.
//!
//! The emulator is a stand-in and so is the adb server, which only this test talks to. The
//! stand-in takes a console port that Android tools use, so the ports are ones that few
//! emulators get to, and never the odd ones that adb looks at by itself.
#![cfg(target_os = "macos")]

mod support;

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex};

use adbuddy_core::adb::{Adb, AdbSource};
use adbuddy_core::host::Host;
use adbuddy_lease::engine::Engine;
use adbuddy_lease::store::Store;
use adbuddy_lease::{Code, Mac, host};
use serde_json::json;
use support::*;

const LEASE: &str = "00aa00aa";
const BOOT: &str = "0b2f7a52-8a1c-4e9e-9a53-0a3c5f1d2e4b";

fn read_request(stream: &mut TcpStream) -> Option<String> {
    let mut length = [0; 4];
    stream.read_exact(&mut length).ok()?;
    let length = usize::from_str_radix(std::str::from_utf8(&length).ok()?, 16).ok()?;
    let mut text = vec![0; length];
    stream.read_exact(&mut text).ok()?;
    String::from_utf8(text).ok()
}

/// Lists the emulator while its process runs, and answers for Android on it.
fn adb_server(serial: String, emulator: u64, marker: Arc<Mutex<String>>) -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let Some(request) = read_request(&mut stream) else {
                continue;
            };
            if request == "host:devices" {
                let list = if is_running(emulator) {
                    format!("{serial}\tdevice\n")
                } else {
                    String::new()
                };
                let _ = write!(stream, "OKAY{:04x}{list}", list.len());
                continue;
            }
            assert_eq!(request, format!("host:transport:{serial}"));
            stream.write_all(b"OKAY").unwrap();
            let command = read_request(&mut stream).unwrap();
            let mut marker = marker.lock().unwrap();
            let output = if command.ends_with("boot_id") {
                format!("{BOOT}\n")
            } else if command.contains("rm -f") {
                assert!(command.contains(LEASE));
                marker.clear();
                String::new()
            } else {
                format!("{marker}\n")
            };
            let length = (output.len() as u32).to_le_bytes();
            let reply = [
                b"OKAY\x01",
                &length[..],
                output.as_bytes(),
                b"\x03\x01\0\0\0\0",
            ];
            stream.write_all(&reply.concat()).unwrap();
        }
    });
    port
}

fn stand_in(avd: &str) -> (Running, u16) {
    for port in [5578, 5580, 5582, 5584] {
        if TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok() {
            let mut emulator =
                Running::start(driver().args(["-avd", avd, "-port", &port.to_string()]));
            emulator.expect("ready");
            return (emulator, port);
        }
    }
    panic!("emulators use every port this test could take");
}

fn mac(adb: &Path, adb_port: u16, avd_home: &Path) -> Mac {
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
    Mac::new(adb, &host).unwrap().with_console_token(token)
}

#[test]
fn a_lease_is_checked_and_released_on_a_running_emulator() {
    let (_folder, root) = folder();
    let avd = format!("adbuddy-test-{}", std::process::id());
    let content = root.join("avd").join(format!("{avd}.avd"));
    std::fs::create_dir_all(&content).unwrap();
    std::fs::write(content.join("config.ini"), "a=b").unwrap();
    std::fs::write(root.join("avd").join(format!("{avd}.ini")), "a=b").unwrap();

    let (mut emulator, port) = stand_in(&avd);
    let pid = u64::from(emulator.child.id());
    let host::Lookup::Running(process) = host::look_up(pid) else {
        panic!("it runs");
    };
    let marker = Arc::new(Mutex::new(LEASE.to_owned()));
    let serial = format!("emulator-{port}");
    let adb_port = adb_server(serial.clone(), pid, marker.clone());
    let world = mac(Path::new("/none"), adb_port, &root.join("avd"));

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
        "session": { "bootId": BOOT, "process": {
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
    assert_eq!(checked.boot_id, BOOT);

    let released = engine.release(LEASE, true).unwrap();
    assert!(released.stopped);
    // It ended itself, as asked over its console.
    assert_eq!(emulator.child.wait().unwrap().code(), Some(0));
    assert_eq!(*marker.lock().unwrap(), "");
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
    let world = mac(&adb, port, &root.join("avd"));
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
