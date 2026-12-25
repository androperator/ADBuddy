//! Who has leased one device, as told without the lock.
#![cfg(target_os = "macos")]

#[path = "support/simulation.rs"]
mod simulation;
#[path = "support/situations.rs"]
mod situations;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use adbuddy_lease::Code;
use adbuddy_lease::records::Record;
use adbuddy_lease::store::Store;
use serde_json::{Value, json};
use simulation::Situation;

const SERIAL: &str = "emulator-5554";
const SECOND: &str = "emulator-5556";
const PHONE: &str = "PHONE1";
const ADDRESS: &str = "10.0.0.5:5555";
const LOOKALIKE: &str = "a program that looks like an emulator";

fn named(list: Vec<(String, Value)>, name: &str) -> Value {
    let found = list.into_iter().find(|(it, _)| it == name);
    found.unwrap_or_else(|| panic!("no {name}")).1
}

fn record(name: &str) -> Value {
    named(situations::records(), name)
}

/// A lease on `serial` for another AVD than P.
fn lease_of_q(serial: &str) -> Value {
    let mut record = record("ready lease, adopted");
    record["avd"] = "Q".into();
    record["path"] = "/avds/Q.avd".into();
    record["id"] = "00cc00cc".into();
    record["serial"] = serial.into();
    record["session"]["process"] = situations::identity(9000);
    record
}

fn emulator_in(records: Value, device: &Value) -> Situation {
    let world = situations::world(device, json!({}));
    let it = Situation::new(&json!({ "records": records, "world": world }));
    it.world.needs_no_lock.set(true);
    it
}

fn emulator(records: Value, device: &str) -> Situation {
    emulator_in(records, &named(situations::devices(), device))
}

fn phones(records: Value, phone_records: Value, phones: Value) -> Situation {
    let nothing = json!({ "processes": [], "emulators": [] });
    let world = situations::world(&nothing, json!({ "phones": phones }));
    let it =
        Situation::new(&json!({ "records": records, "phones": phone_records, "world": world }));
    it.world.needs_no_lock.set(true);
    it
}

fn phone(serial: &str) -> Value {
    json!({ "serial": serial, "hardware": PHONE, "model": "Model", "bootId": "boot" })
}

fn phone_lease() -> Value {
    json!({
        "schema": 2, "kind": "phone", "id": situations::LEASE, "phone": PHONE, "model": "Model",
        "owner": { "label": null, "worktree": "/work", "host": "test-mac" }, "purpose": "test",
        "acquiredAt": situations::AT, "expiresAt": situations::LATER,
    })
}

fn phone_hold() -> Value {
    json!({
        "schema": 2, "kind": "hold", "phone": PHONE, "model": "Model", "note": "mine",
        "createdAt": situations::AT, "endedLease": situations::LEASE,
    })
}

/// The answer, or the code, after making sure that asking changed nothing.
#[track_caller]
fn ask(it: &Situation, serial: &str) -> Result<Value, Code> {
    let before = (it.records(), it.phone_records());
    let answer = it.engine().holder(serial);
    assert_eq!((it.records(), it.phone_records()), before);
    let answer = json!(answer.map_err(|error| error.code())?);
    assert_eq!(answer["device"], serial);
    Ok(answer)
}

/// The ID of the lease, if any.
#[track_caller]
fn lease(it: &Situation, serial: &str) -> Result<Option<String>, Code> {
    let answer = ask(it, serial)?;
    assert_eq!(answer["hold"], Value::Null);
    Ok(answer["holder"]["lease"].as_str().map(str::to_owned))
}

fn held() -> Result<Option<String>, Code> {
    Ok(Some(situations::LEASE.into()))
}

const FREE: Result<Option<String>, Code> = Ok(None);

// Emulators

#[test]
fn a_lease_is_never_missed_whatever_runs() {
    for (name, record) in situations::records() {
        let is_lease = record["kind"] == "lease";
        let it = emulator(json!({ "P": record }), "nothing");
        for (device_name, device) in situations::devices() {
            for part in ["processes", "emulators"] {
                it.world.replace(part, device[part].clone());
            }
            let answer = lease(&it, SERIAL);
            let what = format!("{name}, {device_name}: {answer:?}");
            match answer {
                Ok(Some(id)) => assert!(is_lease && id == situations::LEASE, "{what}"),
                Ok(None) => assert!(!is_lease || device_name == LOOKALIKE, "{what}"),
                Err(Code::AdbQueryFailed) => {
                    assert!(device_name.starts_with("mute"), "{what}");
                }
                Err(_) => panic!("{what}"),
            }
        }
        let expected = if is_lease { held() } else { FREE };
        let it = emulator(json!({ "P": record }), "moved other emulator");
        assert_eq!(lease(&it, SECOND), expected, "{name}, moved");
    }
}

#[test]
fn says_the_same_as_status() {
    let records = situations::records().into_iter();
    for (name, record) in records.filter(|(_, record)| record["kind"] == "lease") {
        let it = emulator(json!({ "P": record }), "other emulator");
        let holder = ask(&it, SERIAL).unwrap()["holder"].clone();
        it.world.needs_no_lock.set(false);
        let status = it.run(&json!({ "name": "status" }));
        assert_eq!(status["ok"]["avds"][0]["holder"], holder, "{name}");
    }
    for (record, part) in [(phone_lease(), "holder"), (phone_hold(), "hold")] {
        let it = phones(json!({}), json!({ PHONE: record }), json!([phone(ADDRESS)]));
        let answer = ask(&it, ADDRESS).unwrap();
        assert!(answer[part].is_object());
        let status = it.run(&json!({ "name": "status" }));
        let status = &status["ok"]["phones"][0];
        for part in ["holder", "hold"] {
            assert_eq!(status[part], answer[part]);
        }
    }
}

#[test]
fn needs_neither_the_lock_nor_other_emulators() {
    let two = named(situations::devices(), "two emulators of one AVD");
    let mut idle = record("idle");
    idle["serial"] = SECOND.into();
    for (record, expected) in [
        (record("ready lease, seen launch"), held()),
        (record("idle"), FREE),
        (idle, FREE),
    ] {
        let mut device = two.clone();
        device["emulators"][1]["consoleDead"] = true.into();
        let it = emulator_in(json!({ "P": record }), &device);
        let lock = it.store.lock(Duration::ZERO, None).unwrap();
        assert_eq!(lease(&it, SERIAL), expected);
        assert_eq!(lease(&it, SECOND).ok().flatten(), None);
        drop(lock);
    }
    let record = json!({ PHONE: phone_lease() });
    let it = phones(json!({}), record, json!([phone(ADDRESS)]));
    let _lock = it.store.lock(Duration::ZERO, None).unwrap();
    assert_eq!(lease(&it, ADDRESS), held());
}

#[test]
fn a_running_lease_is_known_from_its_record_alone() {
    for name in ["ready lease, adopted", "booting lease, seen launch"] {
        let device = if name.ends_with("adopted") {
            "mute other emulator"
        } else {
            "mute launched emulator"
        };
        let it = emulator(json!({ "P": record(name) }), device);
        it.world.replace("faults", json!(["adbProgram", "adb"]));
        assert_eq!(lease(&it, SERIAL), held(), "{name}");
    }
}

#[test]
fn a_serial_that_another_emulator_has_now_is_not_leased() {
    let records = || json!({ "Q": lease_of_q(SERIAL) });
    let it = emulator(records(), "other emulator");
    assert_eq!(lease(&it, SERIAL), FREE);
    // Its process ID was reused as well.
    let mut reused = lease_of_q(SERIAL);
    reused["session"]["process"] = situations::identity(situations::ADOPTED);
    reused["session"]["process"]["startSec"] = 1.into();
    let it = emulator(json!({ "Q": reused }), "other emulator");
    assert_eq!(lease(&it, SERIAL), FREE);
    // Nobody can tell which emulator hangs there.
    let it = emulator(records(), "mute other emulator");
    assert_eq!(lease(&it, SERIAL), Err(Code::AdbQueryFailed));
    // Both have leases.
    let both = json!({ "P": record("ready lease, adopted"), "Q": lease_of_q(SERIAL) });
    assert_eq!(lease(&emulator(both, "other emulator"), SERIAL), held());
}

#[test]
fn an_emulator_that_does_not_run() {
    let q = || lease_of_q(SECOND);
    let lease_on = |records: Value| lease(&emulator(records, "nothing"), SERIAL);
    assert_eq!(lease_on(json!({ "Q": q() })), FREE);
    // It may be about to start again.
    let own = || record("ready lease, adopted");
    assert_eq!(lease_on(json!({ "P": own(), "Q": q() })), held());
    assert_eq!(lease_on(json!({ "P": record("idle") })), FREE);
    let two = json!({ "P": own(), "Q": lease_of_q(SERIAL) });
    assert_eq!(lease_on(two), Err(Code::LeaseConflictingRecords));
    // That one may be about it.
    let broken = json!({ "Q": "broken" });
    assert_eq!(lease_on(broken), Err(Code::LeaseCorruptRecord));
}

/// Such as just after its server started.
#[test]
fn an_emulator_that_adb_does_not_list_yet() {
    let mut elsewhere = record("ready lease, adopted");
    elsewhere["serial"] = SECOND.into();
    elsewhere["session"]["process"] = situations::identity(9000);
    let it = emulator(json!({ "P": elsewhere }), "unlisted other emulator");
    assert_eq!(lease(&it, SERIAL), held());
    it.world.replace("faults", json!(["listeners"]));
    assert_eq!(lease(&it, SERIAL), Err(Code::AdbQueryFailed));
}

#[test]
fn several_records_and_corrupt_ones() {
    for (name, records) in situations::crowds() {
        let expected = match name.as_str() {
            "no record" => FREE,
            // Whoever wrote the new one has yet to remove the old one.
            "a lease that replaced an old one" | "a lease that replaced an idle one" => {
                Ok(Some("00cc00cc".into()))
            }
            "a corrupt record" => Err(Code::LeaseCorruptRecord),
            "a corrupt record under another name"
            | "two leases"
            | "a lease that replaced a stopping one"
            | "an old lease that replaced one"
            | "another lease after an idle one" => Err(Code::LeaseConflictingRecords),
            _ => held(),
        };
        let it = emulator(records, "other emulator");
        // Both are names of one folder.
        let avd = |name: &str| json!({ "name": name, "path": "/avds/P.avd", "form": "phone", "playStore": false });
        it.world.replace("avdList", json!([avd("P"), avd("Q")]));
        assert_eq!(lease(&it, SERIAL), expected, "{name}");
    }
}

#[test]
fn an_avd_by_any_name() {
    let mut other_name = record("ready lease, adopted");
    // So that its emulator has to be asked.
    other_name["serial"] = SECOND.into();
    other_name["session"]["process"] = situations::identity(9000);
    let mut other_letters = other_name.clone();
    other_name["avd"] = "Q".into();
    other_letters["avd"] = "p".into();
    other_letters["path"] = "/avds/moved.avd".into();
    for records in [json!({ "Q": other_name }), json!({ "p": other_letters })] {
        let it = emulator(records, "other emulator");
        assert_eq!(lease(&it, SERIAL), held());
    }
    // This Mac no longer has the AVD.
    let it = emulator(json!({ "p": other_letters }), "other emulator");
    it.world.replace("avdList", json!([]));
    assert_eq!(lease(&it, SERIAL), held());
    let it = emulator(json!({ "p": "broken" }), "other emulator");
    it.world.replace("avdList", json!([]));
    assert_eq!(lease(&it, SERIAL), Err(Code::LeaseCorruptRecord));
}

#[test]
fn what_this_mac_cannot_answer_is_an_error() {
    let records = || json!({ "Q": lease_of_q(SECOND) });
    for fault in ["avds", "adb", "server"] {
        let it = emulator(records(), "other emulator");
        it.world.replace("faults", json!([fault]));
        assert_eq!(lease(&it, SERIAL), Err(Code::AdbQueryFailed), "{fault}");
    }
    let it = emulator(records(), "other emulator");
    it.cancel.request();
    assert_eq!(lease(&it, SERIAL), Err(Code::Canceled));
    // Not a folder without records.
    let folder = it.store.root().join("leases");
    std::fs::remove_dir_all(&folder).unwrap();
    std::fs::write(&folder, "").unwrap();
    let it = it.engine().store;
    assert_eq!(it.read().unwrap_err().code(), Code::LeaseStoreError);
}

// Records that change meanwhile

#[test]
fn a_lease_that_begins_while_the_emulator_is_asked_shows() {
    let mut steps = 0;
    loop {
        let it = emulator(json!({ "Q": lease_of_q(SECOND) }), "other emulator");
        let file = it.store.root().join("leases/P.json");
        let begin = move |_: &simulation::Simulation| {
            std::fs::write(&file, record("ready lease, adopted").to_string()).unwrap();
        };
        it.world.on_step.replace(Some((steps, Box::new(begin))));
        let answer = it.engine().holder(SERIAL).unwrap();
        if it.world.on_step.take().is_some() {
            break;
        }
        assert!(answer.holder.is_some(), "after {steps} steps");
        steps += 1;
    }
    assert!(steps > 3, "{steps}");

    let records = json!({ "PHONE2": "broken" });
    let it = phones(json!({}), records, json!([phone(ADDRESS)]));
    let file = it.store.root().join("phones/PHONE1.json");
    let begin = move |_: &simulation::Simulation| {
        std::fs::write(&file, phone_lease().to_string()).unwrap();
    };
    it.world.on_read.replace(Some(Box::new(begin)));
    assert!(it.engine().holder(ADDRESS).unwrap().holder.is_some());
}

/// As a lease does that replaces one filed under another name: the new file comes first, and
/// then the old one goes. One look at the folder can miss both.
#[test]
fn a_record_that_moves_is_never_missed() {
    // Its process has ended, so that every answer needs more than one look.
    let mut lease = record("ready lease, adopted");
    lease["session"]["process"] = situations::identity(9000);
    let mut records = json!({ "P": lease });
    // They are read first, which gives the lease time to move.
    for number in 0..30 {
        let mut other = lease_of_q(SECOND);
        let name = format!("A{number}");
        other["path"] = format!("/avds/{name}.avd").into();
        other["avd"] = name.clone().into();
        records[name] = other;
    }
    let it = emulator(records, "other emulator");
    let is_over = AtomicBool::new(false);
    // Once two looks differ, the lease stays where it is until there is an answer. Otherwise a
    // slow reader might never see the same twice.
    let rests = Arc::new(AtomicBool::new(false));
    let rest = rests.clone();
    let on_sleep = move |_: &simulation::Simulation| rest.store(true, Ordering::Relaxed);
    it.world.on_sleep.replace(Some(Box::new(on_sleep)));
    let root = it.store.root().to_owned();
    // Nothing here may panic, or the other thread would go on forever.
    let mut answers = Vec::new();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let store = Store::without_syncing(root);
            while !is_over.load(Ordering::Relaxed) {
                for name in ["Q", "P"] {
                    while rests.load(Ordering::Relaxed) && !is_over.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    let mut new = lease.clone();
                    new["avd"] = name.into();
                    let new = Record::parse(new.to_string().as_bytes(), name).unwrap();
                    let old = store.read().unwrap().valid.pop().unwrap();
                    let lock = store.lock(Duration::from_secs(5), None).unwrap();
                    lock.write(&new).unwrap();
                    lock.remove(&old).unwrap();
                    drop(lock);
                    std::thread::sleep(Duration::from_millis(3));
                }
            }
        });
        for _ in 0..300 {
            answers.push(it.engine().holder(SERIAL));
            rests.store(false, Ordering::Relaxed);
        }
        is_over.store(true, Ordering::Relaxed);
    });
    answers.push(it.engine().holder(SERIAL));
    assert!(answers.last().unwrap().is_ok());
    for answer in answers {
        match answer {
            Ok(answer) => assert!(answer.holder.is_some()),
            // Both files were there.
            Err(error) => assert_eq!(error.code(), Code::LeaseConflictingRecords),
        }
    }
}

// Phones

#[test]
fn a_phone_by_any_name() {
    let with = |record: Value, phone: Value| phones(json!({}), json!({ PHONE: record }), phone);
    for serial in [PHONE, ADDRESS, "adb-PHONE1-x._adb-tls-connect._tcp"] {
        let all = json!([phone("PHONE2"), phone(serial)]);
        assert_eq!(lease(&with(phone_lease(), all.clone()), serial), held());
        let answer = ask(&with(phone_hold(), all.clone()), serial).unwrap();
        assert_eq!(answer["holder"], Value::Null);
        assert_eq!(
            answer["hold"],
            json!({ "note": "mine", "since": situations::AT, "endedLease": situations::LEASE })
        );
        let answer = lease(&with("broken".into(), all), serial);
        assert_eq!(answer, Err(Code::LeaseCorruptRecord));
    }
    // Neither the phone nor adb is needed for its own serial.
    let it = with(phone_lease(), json!([]));
    it.world.replace("faults", json!(["adbProgram", "adb"]));
    assert_eq!(lease(&it, PHONE), held());
    let mut old = phone_lease();
    old["expiresAt"] = situations::RECENT.into();
    let answer = ask(&with(old, json!([])), PHONE).unwrap();
    assert_eq!(answer["holder"]["staleReason"], "expired");
}

#[test]
fn a_phone_that_nobody_has() {
    let mut other = phone_lease();
    other["phone"] = "PHONE2".into();
    let records = || json!({ "PHONE2": other });
    for serial in [PHONE, ADDRESS] {
        let it = phones(json!({}), records(), json!([phone(serial)]));
        assert_eq!(lease(&it, serial), FREE);
        // It asks no other phone.
        assert_eq!(it.world.events(), [format!("read {serial}")]);
        let it = phones(json!({}), records(), json!([]));
        assert_eq!(lease(&it, serial), FREE, "not connected");
    }
    let mut nameless = phone(ADDRESS);
    nameless["hardware"] = "".into();
    let it = phones(json!({}), records(), json!([nameless]));
    assert_eq!(lease(&it, ADDRESS), FREE);
}

/// While only emulators are leased, a phone on USB need not be asked, but whatever could be
/// an emulator does.
#[test]
fn a_phone_on_usb_is_asked_only_if_a_phone_is_held() {
    let avd = || json!({ "P": record("ready lease, adopted") });
    let device = |serial: &str, qemu: &str| {
        let mut device = phone(serial);
        device["qemu"] = qemu.into();
        json!([device])
    };
    for state in ["device", "offline"] {
        let mut on_usb = device("R5CT-1_a", "");
        on_usb[0]["state"] = state.into();
        let it = phones(avd(), json!({}), on_usb);
        assert_eq!(lease(&it, "R5CT-1_a"), FREE);
        assert_eq!(it.world.events(), Vec::<String>::new(), "{state}");
    }
    for serial in [
        "localhost:5555",
        "127.0.0.1:5555",
        "adb-EMULATOR-x._adb-tls-connect._tcp",
        "adb-EMULATOR-x",
        "host.local",
    ] {
        let it = phones(avd(), json!({}), device(serial, "1"));
        assert_eq!(lease(&it, serial), Err(Code::PhoneUnidentified), "{serial}");
        let it = phones(avd(), json!({}), device(serial, ""));
        assert_eq!(lease(&it, serial), FREE, "{serial}");
        assert_eq!(it.world.events(), [format!("read {serial}")]);
    }
    // adb takes this for the emulator.
    let it = phones(avd(), json!({}), device("localhost:5555", "1"));
    assert_eq!(lease(&it, "localhost"), Err(Code::PhoneUnidentified));

    // The name on USB need not be the serial that the phone's record has.
    for (held, expected) in [
        (phone_lease(), held()),
        ("broken".into(), Err(Code::LeaseCorruptRecord)),
    ] {
        let it = phones(avd(), json!({ PHONE: held }), device("R5CT", ""));
        assert_eq!(lease(&it, "R5CT"), expected);
    }
    let it = phones(avd(), json!({}), device("R5CT", ""));
    let folder = it.store.root().join("phones");
    std::fs::remove_dir(&folder).unwrap();
    std::fs::write(&folder, "").unwrap();
    let error = it.engine().holder("R5CT").unwrap_err();
    assert_eq!(error.code(), Code::LeaseStoreError);
}

#[test]
fn a_phone_that_cannot_be_told_is_an_error() {
    let leased = || json!({ PHONE: phone_lease() });
    let changed = |changes: Value| {
        let mut phone = phone(ADDRESS);
        for (key, value) in changes.as_object().unwrap() {
            phone[key] = value.clone();
        }
        json!([phone])
    };
    let unknown = Err(Code::PhoneUnidentified);
    for changes in [
        json!({ "silent": true }),
        json!({ "state": "offline" }),
        json!({ "state": "unauthorized" }),
        json!({ "hardware": "", "model": "", "bootId": "" }),
    ] {
        let it = phones(json!({}), leased(), changed(changes.clone()));
        assert_eq!(lease(&it, ADDRESS), unknown, "{changes}");
    }
    // adb takes these for the phone, too.
    for name in ["10.0.0.5", "model:Model", "tcp:10.0.0.5:5555"] {
        let it = phones(json!({}), leased(), changed(json!({})));
        assert_eq!(lease(&it, name), unknown, "{name}");
    }

    // An emulator that was added by its address.
    let emulator = || changed(json!({ "qemu": "1" }));
    let avd = json!({ "P": record("ready lease, adopted") });
    assert_eq!(lease(&phones(avd, json!({}), emulator()), ADDRESS), unknown);
    assert_eq!(
        lease(&phones(json!({}), leased(), emulator()), ADDRESS),
        FREE
    );

    // A server that has just started does not list everything yet.
    let it = phones(json!({}), leased(), json!([]));
    it.world.replace("faults", json!(["serverGone"]));
    assert_eq!(lease(&it, ADDRESS), Err(Code::AdbQueryFailed));
    assert_eq!(lease(&it, ADDRESS), FREE);
}

#[test]
fn without_records_nothing_is_asked() {
    let faults = json!(["adbProgram", "adb", "avds", "listeners", "ps"]);
    for device in ["other emulator", "mute other emulator", "nothing"] {
        let it = emulator(json!({}), device);
        it.world.replace("faults", faults.clone());
        assert_eq!(lease(&it, SERIAL), FREE, "{device}");
    }
    let mut silent = phone(PHONE);
    silent["silent"] = true.into();
    let it = phones(json!({}), json!({}), json!([silent]));
    it.world.replace("faults", faults);
    assert_eq!(lease(&it, PHONE), FREE);
    assert_eq!(it.world.events(), Vec::<String>::new());
}
