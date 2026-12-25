//! Who may change a device without a lease.
#![cfg(target_os = "macos")]

#[path = "support/simulation.rs"]
mod simulation;
#[path = "support/situations.rs"]
mod situations;

use adbuddy_lease::{Code, Error};
use serde_json::{Value, json};
use simulation::Situation;

const SERIAL: &str = "emulator-5554";
const PHONE: &str = "PHONE1";
const ADDRESS: &str = "10.0.0.5:5555";

fn named(list: Vec<(String, Value)>, name: &str) -> Value {
    let found = list.into_iter().find(|(it, _)| it == name);
    found.unwrap_or_else(|| panic!("no {name}")).1
}

fn emulator(records: Value, device: &str) -> Situation {
    let world = situations::world(&named(situations::devices(), device), json!({}));
    Situation::new(&json!({ "records": records, "world": world }))
}

fn phone(serial: &str, changes: Value) -> Situation {
    let mut phone =
        json!({ "serial": serial, "hardware": PHONE, "model": "Model", "bootId": "boot" });
    for (key, value) in changes.as_object().unwrap() {
        phone[key] = value.clone();
    }
    let nothing = json!({ "processes": [], "emulators": [] });
    let world = situations::world(&nothing, json!({ "phones": [phone] }));
    Situation::new(&json!({ "records": {}, "phones": {}, "world": world }))
}

/// The refusal's code, after making sure that asking changed nothing.
#[track_caller]
fn ask(it: &Situation, serial: &str) -> Option<Code> {
    let before = (it.records(), it.phone_records());
    let answer = it.engine().refuse_if_taken(serial);
    assert_eq!((it.records(), it.phone_records()), before);
    answer.err().map(|error| error.code())
}

#[test]
fn every_record_but_an_idle_one_keeps_others_off_its_emulator() {
    for (name, record) in situations::records() {
        let expected = match record["kind"].as_str().unwrap() {
            "idle" => None,
            "lease" => Some(Code::LeaseHeld),
            _ => Some(Code::LeaseReserved),
        };
        // Whatever state the emulator is in, and also if its AVD was renamed meanwhile.
        for device in [
            "",
            "rebooted ",
            "hung ",
            "offline ",
            "unmarked ",
            "renamed ",
        ] {
            let device = format!("{device}other emulator");
            let it = emulator(json!({ "P": record }), &device);
            let is_known = device != "renamed other emulator" || record["serial"] == SERIAL;
            let expected = expected.filter(|_| is_known);
            assert_eq!(ask(&it, SERIAL), expected, "{name}, {device}");
        }
        let it = emulator(json!({ "P": record }), "moved other emulator");
        assert_eq!(ask(&it, "emulator-5556"), expected, "{name}, moved");
    }
}

#[test]
fn a_refusal_names_the_holder() {
    let record = named(situations::records(), "ready lease, adopted");
    let it = emulator(json!({ "P": record }), "other emulator");
    let Err(Error::Refused(refusal)) = it.engine().refuse_if_taken(SERIAL) else {
        panic!("it was allowed");
    };
    assert_eq!(refusal.details["avd"], "P");
    assert_eq!(refusal.details["holder"]["purpose"], "test");
    assert_eq!(refusal.details["holder"]["owner"]["worktree"], "/work");
}

#[test]
fn without_records_adb_is_not_even_asked() {
    for device in ["other emulator", "mute other emulator", "nothing"] {
        assert_eq!(ask(&emulator(json!({}), device), SERIAL), None, "{device}");
    }
    let it = phone(PHONE, json!({ "silent": true }));
    assert_eq!(ask(&it, PHONE), None);
    assert_eq!(it.world.events(), Vec::<String>::new());
}

/// A record that moves to another name can be gone from the old file before it is read, while
/// the new one was not there yet when the folder was listed.
#[test]
fn a_record_that_moves_is_not_missed() {
    let it = emulator(json!({}), "other emulator");
    let old = it.store.root().join("leases/Q.json");
    // Listed, but not there.
    std::os::unix::fs::symlink("/none", &old).unwrap();
    let new = old.with_file_name("P.json");
    let move_it = move |_: &simulation::Simulation| {
        let record = named(situations::records(), "ready lease, adopted");
        std::fs::write(&new, record.to_string()).unwrap();
        std::fs::remove_file(&old).unwrap();
    };
    it.world.on_step.replace(Some((0, Box::new(move_it))));
    let answer = it.engine().refuse_if_taken(SERIAL);
    assert_eq!(answer.unwrap_err().code(), Code::LeaseHeld);
}

#[test]
fn an_emulator_that_nobody_has_is_free() {
    // Someone else's record is about another AVD, on a serial that this one has now.
    let mut record = named(situations::records(), "ready lease, adopted");
    record["avd"] = "Q".into();
    record["path"] = "/avds/Q.avd".into();
    let it = emulator(json!({ "Q": record }), "other emulator");
    assert_eq!(ask(&it, SERIAL), None);
    let it = emulator(
        json!({ "Q": record }),
        "a program that looks like an emulator",
    );
    assert_eq!(ask(&it, SERIAL), None);
}

#[test]
fn what_cannot_be_told_is_refused() {
    let record = named(situations::records(), "ready lease, adopted");
    let it = emulator(json!({ "P": record }), "mute other emulator");
    assert_eq!(ask(&it, SERIAL), Some(Code::AdbQueryFailed));
    let it = emulator(json!({ "P": record }), "nothing");
    assert_eq!(ask(&it, SERIAL), Some(Code::EmulatorNotRunning));
    let it = emulator(json!({ "P": "broken" }), "other emulator");
    assert_eq!(ask(&it, SERIAL), Some(Code::LeaseCorruptRecord));
    let it = emulator(json!({ "Other": "broken" }), "renamed other emulator");
    assert_eq!(ask(&it, SERIAL), Some(Code::LeaseCorruptRecord));
    // Two names for one folder.
    let mut second = record.clone();
    second["avd"] = "Q".into();
    let it = emulator(json!({ "P": record, "Q": second }), "other emulator");
    assert_eq!(ask(&it, SERIAL), Some(Code::LeaseConflictingRecords));
}

#[test]
fn another_emulator_that_hangs_does_not_matter() {
    let record = named(situations::records(), "idle");
    let it = emulator(json!({ "P": record }), "two emulators of one AVD");
    let mut emulators = it.world.replace("emulators", json!([]));
    emulators[1]["consoleDead"] = true.into();
    it.world.replace("emulators", emulators);
    assert_eq!(ask(&it, SERIAL), None);
    assert_eq!(ask(&it, "emulator-5556"), Some(Code::AdbQueryFailed));
}

#[test]
fn a_leased_phone_is_kept_from_others_by_any_name() {
    for serial in [PHONE, ADDRESS] {
        let it = phone(serial, json!({}));
        let lease = it.run(&json!({ "name": "acquirePhone", "phone": PHONE }));
        assert!(lease["ok"].is_object(), "{lease}");
        assert_eq!(ask(&it, serial), Some(Code::LeaseHeld));

        it.run(&json!({ "name": "hold", "phone": PHONE }));
        assert_eq!(ask(&it, serial), Some(Code::PhoneOnHold));
        it.run(&json!({ "name": "unhold", "phone": PHONE }));
        assert_eq!(ask(&it, serial), None);
    }
}

#[test]
fn phones_that_cannot_be_told_apart() {
    let ask_with = |records: Value, phones: Value, changes: Value| {
        let connected = phone(ADDRESS, changes);
        let world = connected.world.replace("phones", json!([]));
        let nothing = json!({ "processes": [], "emulators": [] });
        let world = situations::world(&nothing, json!({ "phones": world }));
        let it = Situation::new(&json!({ "records": records, "phones": phones, "world": world }));
        ask(&it, ADDRESS)
    };
    let nobody = || json!({});
    let other = || json!({ "PHONE2": "broken" });
    // Another phone's record says nothing about this one.
    assert_eq!(ask_with(nobody(), other(), json!({})), None);
    let own = json!({ PHONE: "broken" });
    let answer = ask_with(nobody(), own, json!({}));
    assert_eq!(answer, Some(Code::LeaseCorruptRecord));
    let answer = ask_with(nobody(), other(), json!({ "silent": true }));
    assert_eq!(answer, Some(Code::PhoneUnidentified));
    // Without a hardware serial it cannot have been leased.
    assert_eq!(ask_with(nobody(), other(), json!({ "hardware": "" })), None);

    let emulator = || json!({ "qemu": "1" });
    assert_eq!(ask_with(nobody(), other(), emulator()), None);
    let leased = json!({ "P": named(situations::records(), "ready lease, adopted") });
    let answer = ask_with(leased, nobody(), emulator());
    assert_eq!(answer, Some(Code::PhoneUnidentified));

    let it = phone(PHONE, json!({}));
    it.run(&json!({ "name": "acquirePhone", "phone": PHONE }));
    assert_eq!(ask(&it, "GONE"), Some(Code::PhoneUnidentified));
}

#[test]
fn canceling_ends_the_question() {
    let record = named(situations::records(), "ready lease, adopted");
    let it = emulator(json!({ "P": record }), "other emulator");
    it.cancel.request();
    assert_eq!(ask(&it, SERIAL), Some(Code::Canceled));
}
