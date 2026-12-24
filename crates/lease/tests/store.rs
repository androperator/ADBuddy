#![cfg(target_os = "macos")]

mod support;

use std::net::{Ipv4Addr, Ipv6Addr, TcpListener};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use adbuddy_core::process::Cancel;
use adbuddy_lease::records::{Owner, PhoneKind, PhoneRecord, Record};
use adbuddy_lease::store::{LOCK_WAIT, Store};
use adbuddy_lease::time::Time;
use adbuddy_lease::{Code, Error, host};
use serde_json::json;
use support::*;

fn record(avd: &str) -> Record {
    let text = json!({
        "schema": 2, "id": "res-89abcdef", "avd": avd, "path": "/avds/a.avd",
        "endpoint": "tcp:127.0.0.1:5037", "note": null,
        "createdAt": "2026-12-24T01:02:03.004Z", "updatedAt": "2026-12-24T01:02:03.004Z",
        "kind": "sdk", "state": "writing", "operation": "create", "name": avd,
        "helper": { "pid": 1, "startSec": 1, "startUsec": 1 },
        "child": null, "pgid": 1, "hostBoot": "A-BOOT",
    });
    Record::parse(text.to_string().as_bytes(), avd).unwrap()
}

fn phone(serial: &str) -> PhoneRecord {
    PhoneRecord {
        phone: serial.into(),
        model: None,
        kind: PhoneKind::Lease {
            id: "0123abcd".into(),
            owner: Owner::default(),
            purpose: "a test".into(),
            acquired_at: Time::now(),
            expires_at: Time::now().after(LONG),
        },
    }
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn only_this_account_can_read_the_folder() {
    let (_folder, path) = folder();
    let root = path.join("a/root");
    // As left by something careless.
    std::fs::create_dir_all(root.join("leases")).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
    let store = Store::new(&root);
    let section = store.lock(LOCK_WAIT, None).unwrap();
    let file = section.write(&record("Pixel_9")).unwrap();
    section.set_maintenance(true).unwrap();
    for folder in ["", "leases", "phones", "logs"] {
        assert_eq!(mode(&root.join(folder)), 0o700, "{folder}");
    }
    for file in [&file, &root.join("fleet.lock"), &root.join("maintenance")] {
        assert_eq!(mode(file), 0o600, "{}", file.display());
    }
}

#[test]
fn records_are_written_read_and_removed() {
    let (_folder, path) = folder();
    let store = Store::new(path);
    assert!(store.read().unwrap().valid.is_empty());
    assert!(store.read_phones().unwrap().valid.is_empty());
    let section = store.lock(LOCK_WAIT, None).unwrap();
    section.write(&record("Pixel_9")).unwrap();
    section.write_phone(&phone("R5CTEST1")).unwrap();
    let mut changed = record("Pixel_9");
    changed.note = Some("changed".into());
    section.write(&changed).unwrap();

    let read = store.read().unwrap();
    assert_eq!(read.valid.len(), 1);
    assert_eq!(read.valid[0].record, changed);
    let phones = store.read_phones().unwrap();
    assert_eq!(phones.valid.len(), 1);
    assert_eq!(names(&store.root().join("leases")), ["Pixel_9.json"]);

    for _ in 0..2 {
        section.remove(&read.valid[0]).unwrap();
        section.remove(&phones.valid[0]).unwrap();
    }
    assert!(store.read().unwrap().valid.is_empty());
    assert!(store.read_phones().unwrap().valid.is_empty());
}

#[test]
fn names_that_differ_in_letter_case_are_one_avd_but_never_one_phone() {
    let (_folder, path) = folder();
    let store = Store::new(path);
    let section = store.lock(LOCK_WAIT, None).unwrap();
    section.write(&record("Pixel_9")).unwrap();
    let file = section.write(&record("pixel_9")).unwrap();
    assert_eq!(file.file_name().unwrap(), "Pixel_9.json");
    let read = store.read().unwrap();
    assert_eq!(read.valid.len(), 1);
    assert_eq!(read.valid[0].record.avd, "pixel_9");

    section.write_phone(&phone("R5CTEST1")).unwrap();
    let error = section.write_phone(&phone("r5ctest1")).unwrap_err();
    assert_eq!(error.code(), Code::PhoneUnidentified);
    assert_eq!(
        store.read_phones().unwrap().valid[0].record.phone,
        "R5CTEST1"
    );
}

#[test]
fn a_record_that_would_be_corrupt_is_never_written() {
    let (_folder, path) = folder();
    let store = Store::new(path);
    let section = store.lock(LOCK_WAIT, None).unwrap();
    section.write(&record("Pixel_9")).unwrap();
    let mut empty_note = record("Pixel_9");
    empty_note.note = Some(String::new());
    let mut relative = record("Pixel_9");
    relative.path = "avds/a.avd".into();
    for bad in [empty_note, relative] {
        assert!(matches!(section.write(&bad), Err(Error::Store { .. })));
    }
    for name in ["", "../escape", ".hidden", "with space"] {
        let mut bad = record("Pixel_9");
        bad.avd = name.into();
        assert!(
            matches!(section.write(&bad), Err(Error::Store { .. })),
            "{name}"
        );
        assert!(
            matches!(section.write_phone(&phone(name)), Err(Error::Store { .. })),
            "{name}"
        );
    }
    assert_eq!(store.read().unwrap().valid[0].record, record("Pixel_9"));
    assert_eq!(names(&store.root().join("leases")), ["Pixel_9.json"]);
}

#[test]
fn corrupt_files_are_reported_and_unfinished_ones_ignored() {
    let (_folder, path) = folder();
    let store = Store::new(path);
    let section = store.lock(LOCK_WAIT, None).unwrap();
    let leases = store.root().join("leases");
    section.write(&record("Good")).unwrap();
    std::fs::write(leases.join("Torn.json"), "{").unwrap();
    std::fs::write(leases.join("bad name.json"), "{}").unwrap();
    std::fs::copy(leases.join("Good.json"), leases.join("Other.json")).unwrap();
    std::fs::write(leases.join(".Good.0123abcd.tmp"), "{").unwrap();
    std::fs::write(leases.join(".Hidden.json"), "{").unwrap();
    let read = store.read().unwrap();
    let corrupt: Vec<&str> = read.corrupt.iter().map(|file| file.name.as_str()).collect();
    assert_eq!(corrupt, ["Other", "Torn", "bad name"]);
    assert_eq!(read.valid.len(), 1);
}

#[test]
fn a_folder_that_cannot_be_read_is_never_taken_for_empty() {
    let (_folder, path) = folder();
    let store = Store::new(path);
    drop(store.lock(LOCK_WAIT, None).unwrap());
    let leases = store.root().join("leases");
    std::fs::set_permissions(&leases, std::fs::Permissions::from_mode(0o000)).unwrap();
    let read = store.read();
    std::fs::set_permissions(&leases, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(matches!(read, Err(Error::Store { .. })), "{read:?}");
}

#[test]
fn maintenance_is_a_switch() {
    let (_folder, path) = folder();
    let store = Store::new(path);
    let section = store.lock(LOCK_WAIT, None).unwrap();
    for on in [false, true, true, false, false] {
        section.set_maintenance(on).unwrap();
        assert_eq!(store.maintenance().unwrap(), on);
    }
}

#[test]
fn a_held_lock_makes_others_wait_until_their_limit() {
    let (_folder, path) = folder();
    let store = Store::new(&path);
    let mut holder = Running::start(driver().arg("hold").arg(&path));
    holder.expect("locked");
    // Who has it is left out if lsof takes too long, as it can on a busy computer.
    let holders = (0..5).find_map(|_| match store.lock(Duration::from_millis(50), None) {
        Err(Error::LockTimeout { holders, .. }) => holders,
        other => panic!("it was not refused: {:?}", other.map(drop)),
    });
    let pid = holder.child.id().to_string();
    assert!(holders.unwrap().contains(&pid));

    let cancel = Cancel::new().unwrap();
    cancel.request();
    let canceled = store.lock(LOCK_WAIT, Some(&cancel));
    assert!(matches!(canceled, Err(Error::Canceled)), "{canceled:?}");

    holder.kill();
    assert!(!is_locked(&store));
}

#[test]
fn a_waiter_gets_the_lock_when_it_is_released() {
    let (_folder, path) = folder();
    let store = Store::new(&path);
    let held = store.lock(LOCK_WAIT, None).unwrap();
    std::thread::scope(|scope| {
        // Another opening of the lock file competes even within one process.
        let waiter = scope.spawn(|| Store::new(&path).lock(LOCK_WAIT, None).map(drop));
        std::thread::sleep(Duration::from_millis(100));
        assert!(!waiter.is_finished());
        drop(held);
        waiter.join().unwrap().unwrap();
    });
}

#[test]
fn finds_who_listens_on_loopback() {
    let ours = u64::from(std::process::id());
    let at = |address: std::net::SocketAddr| host::listeners(address.port()).unwrap();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    // A program that another test is starting has a copy of it for a moment.
    let only_ours = || host::listeners(port).unwrap() == [ours];
    wait_until("only this test listens", only_ours);
    // A connection to it is not a second listener.
    let client = std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    wait_until("only this test listens", only_ours);
    assert!(at(client.local_addr().unwrap()).is_empty());
    drop(listener);
    // An emulator listens on 127.0.0.1 itself.
    let everywhere = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    assert!(at(everywhere.local_addr().unwrap()).is_empty());
    let other = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).unwrap();
    assert!(at(other.local_addr().unwrap()).is_empty());
}

#[test]
fn looks_up_processes() {
    use host::Lookup;
    let Lookup::Running(own) = host::look_up(std::process::id().into()) else {
        panic!("this test is running");
    };
    assert_eq!(own.path, std::env::current_exe().ok());
    // launchd belongs to root.
    assert_eq!(host::look_up(1), Lookup::Hidden);
    // Ours, but it runs as root.
    let mut top =
        Running::start(std::process::Command::new("/usr/bin/top").args(["-l", "0", "-s", "60"]));
    let pid = top.child.id().into();
    wait_until("top runs as root", || host::look_up(pid) == Lookup::Hidden);
    top.kill();
    assert_eq!(host::look_up(pid), Lookup::Gone);
    assert_eq!(host::look_up(0), Lookup::Gone);
    assert_eq!(host::look_up(99_999_999), Lookup::Gone);
    assert_eq!(host::look_up(u64::MAX), Lookup::Gone);
    let listed = host::processes(None).unwrap();
    assert!(
        listed
            .iter()
            .any(|process| process.pid == own.identity.pid && process.pgid == own.pgid)
    );
    assert!(listed.iter().any(|process| process.pid == 1));
}
