//! What the lease operations promise, on a Mac that is simulated.
//!
//! `agreement.rs` compares them with the older tool. This is about what that cannot show:
//! runs that die or are canceled, clocks that change, and where this crate differs.
#![cfg(target_os = "macos")]

#[path = "support/simulation.rs"]
mod simulation;
#[path = "support/situations.rs"]
mod situations;

use std::panic::{AssertUnwindSafe, catch_unwind};

use adbuddy_lease::Code;
use serde_json::{Value, json};
use simulation::{Died, Situation};
use situations::*;

fn record(name: &str) -> Value {
    let records = records();
    let found = records.iter().find(|(it, _)| it == name);
    found.unwrap_or_else(|| panic!("{name}")).1.clone()
}

fn device(name: &str) -> Value {
    let devices = devices();
    let found = devices.iter().find(|(it, _)| it == name);
    found.unwrap_or_else(|| panic!("{name}")).1.clone()
}

fn situation(record_name: &str, device_name: &str, changes: Value) -> Situation {
    Situation::new(&json!({
        "records": { "P": record(record_name) },
        "world": world(&device(device_name), changes),
    }))
}

fn release(stop: bool) -> Value {
    json!({ "name": "release", "lease": LEASE, "stop": stop })
}

fn recover() -> Value {
    json!({ "name": "recover", "avd": "P" })
}

/// Dies at every point of an operation in turn, and has the next one finish the work.
fn dies_anywhere(record_name: &str, device_name: &str, operation: &Value) {
    for steps in 0.. {
        let at = format!("{record_name} | {device_name} | {operation} | step {steps}");
        let situation = situation(record_name, device_name, json!({}));
        situation.world.dies_after.set(Some(steps));
        let run = catch_unwind(AssertUnwindSafe(|| situation.run(operation)));
        let died = match run {
            Ok(result) => {
                assert!(result["code"].is_null(), "{at}: {result}");
                false
            }
            Err(reason) if reason.is::<Died>() => true,
            Err(reason) => std::panic::resume_unwind(reason),
        };
        situation.world.dies_after.set(None);
        let left = situation.store.read().unwrap();
        assert!(left.corrupt.is_empty(), "{at}");

        if died {
            // For five minutes a stop that has begun still belongs to whoever began it.
            if operation["name"] == "recover" {
                situation.world.wall.set(6 * 60 * 1000);
            }
            let again = situation.run(operation);
            // The first run may have come as far as removing the record.
            let done = again["code"].is_null() || again["code"] == "LEASE_NOT_FOUND";
            assert!(
                done,
                "{at}: {again} {:?} {}",
                situation.world.events(),
                situation.records()
            );
        }
        let records = situation.records();
        if operation["stop"] == false {
            assert!(situation.world.has_emulator(), "{at}");
            assert_eq!(records["P.json"]["kind"], "idle", "{at}");
        } else {
            assert!(!situation.world.has_emulator(), "{at}");
            assert_eq!(records, json!({}), "{at}");
        }
        if !died {
            assert!(steps > 10, "{at}");
            return;
        }
    }
}

#[test]
fn the_next_run_finishes_what_one_that_died_began() {
    let cases = [
        ("ready lease, adopted", "other emulator", release(false)),
        ("ready lease, adopted", "other emulator", release(true)),
        ("ready lease, adopted", "slow other emulator", release(true)),
        ("ready lease, adopted", "hung other emulator", release(true)),
        (
            "ready lease, seen launch",
            "launched emulator",
            release(false),
        ),
        (
            "ready lease, seen launch",
            "launched emulator",
            release(true),
        ),
        (
            "expired ready lease, seen launch",
            "launched emulator",
            recover(),
        ),
        (
            "expired ready lease, seen launch",
            "slow launched emulator",
            recover(),
        ),
        (
            "expired booting lease, contained launch",
            "launched emulator",
            recover(),
        ),
        (
            "expired unconfirmed stopping lease, seen launch",
            "launched emulator",
            recover(),
        ),
        // The emulator ignores its console, so only signals end it.
        (
            "failed lease, seen launch",
            "stubborn launched emulator",
            recover(),
        ),
        ("idle", "other emulator", recover()),
    ];
    std::thread::scope(|scope| {
        for (record, device, operation) in cases {
            scope.spawn(move || dies_anywhere(record, device, &operation));
        }
    });
}

#[test]
fn canceling_ends_a_wait_and_leaves_the_stop_on_record() {
    for operation in [release(true), recover()] {
        let lease = "expired ready lease, seen launch";
        let situation = situation(lease, "very slow launched emulator", json!({}));
        let waited = std::rc::Rc::new(std::cell::Cell::new(0));
        let (count, cancel) = (waited.clone(), situation.cancel.clone());
        situation.world.on_sleep.replace(Some(Box::new(move |_| {
            count.set(count.get() + 1);
            if count.get() == 3 {
                cancel.request();
            }
        })));
        let result = situation.run(&operation);
        assert_eq!(result["code"], "LEASE_NOT_GONE", "{result}");
        assert_eq!(waited.get(), 3);
        assert_eq!(situation.records()["P.json"]["state"], "stopping");
    }
}

/// People and network time change the clock on the wall.
#[test]
fn a_wait_does_not_follow_the_clock_on_the_wall() {
    for jump in [-3_600_000, 3_600_000] {
        let lease = "ready lease, adopted";
        let slow = |seconds: i64| {
            let mut device = device("other emulator");
            device["emulators"][0]["lingers"] = (seconds * 1000).into();
            let situation = Situation::new(&json!({
                "records": { "P": record(lease) }, "world": world(&device, json!({})),
            }));
            situation
                .world
                .on_sleep
                .replace(Some(Box::new(move |world| world.wall.set(jump))));
            situation.run(&release(true))
        };
        assert_eq!(slow(29)["code"], Value::Null);
        assert_eq!(slow(31)["code"], "LEASE_NOT_GONE");
    }
}

#[test]
fn a_check_can_ask_for_a_certain_device() {
    let situation = situation("ready lease, adopted", "other emulator", json!({}));
    let engine = situation.engine();
    let check = |serial, avds: &[&str]| {
        let result = engine.check(LEASE, serial, avds);
        result.map(|checked| checked.serial).map_err(|it| it.code())
    };
    let ok = Ok("emulator-5554".to_owned());
    assert_eq!(check(None, &[]), ok);
    assert_eq!(check(Some("emulator-5554"), &["Other", "p"]), ok);
    assert_eq!(
        check(Some("emulator-5556"), &[]),
        Err(Code::LeaseWrongDevice)
    );
    assert_eq!(check(None, &["Other"]), Err(Code::LeaseWrongDevice));
}

/// What each does otherwise than version 0.4.1, which got stuck in these places.
#[test]
fn differs_from_the_older_tool_on_purpose() {
    // The device is stopped even if its marker cannot be cleared.
    let faults = |name: &str| json!({ "faults": [name] });
    let (lease, other) = ("ready lease, adopted", "other emulator");
    let it = situation(lease, other, faults("clearMarker"));
    assert_eq!(it.run(&release(true))["ok"]["stopped"], true);
    assert_eq!(it.records(), json!({}));
    // Without a stop it stays someone else's, so then it matters.
    let it = situation(lease, other, faults("clearMarker"));
    assert_eq!(it.run(&release(false))["code"], "ADB_QUERY_FAILED");
    assert_eq!(it.records()["P.json"]["state"], "ready");

    // What cannot be identified gets no stop, but may go by itself.
    let it = situation("stopping lease, adopted", other, faults("listeners"));
    assert_eq!(it.run(&release(true))["code"], "LEASE_NOT_GONE");
    assert_eq!(it.world.events(), [""; 0]);

    // A launch that was only planned cannot have left anything.
    let planned = "unconfirmed failed lease, planned launch";
    let it = situation(planned, "nothing", faults("hostBoot"));
    assert_eq!(it.run(&recover())["ok"]["recovered"], true);
    assert_eq!(it.records(), json!({}));

    // A deleted AVD's record goes once the launcher has, as another AVD's does.
    let left = "only something the launch left";
    let it = situation("failed lease, seen launch", left, json!({ "avdList": [] }));
    assert_eq!(it.run(&recover())["ok"]["recovered"], true);
    assert_eq!(it.records(), json!({}));
}

/// Someone else may have changed anything while an operation waited for its turn.
#[test]
fn reads_the_records_only_once_it_has_the_lock() {
    let it = situation("ready lease, adopted", "other emulator", json!({}));
    let store = it.store.clone();
    let (locked, is_locked) = std::sync::mpsc::channel();
    let other = std::thread::spawn(move || {
        let section = store.lock(std::time::Duration::ZERO, None).unwrap();
        locked.send(()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(500));
        let lease = &store.read().unwrap().valid[0];
        section.remove(lease).unwrap();
    });
    is_locked.recv().unwrap();
    assert_eq!(it.run(&release(true))["code"], "LEASE_NOT_FOUND");
    assert_eq!(it.world.events(), [""; 0]);
    other.join().unwrap();
}

#[test]
fn a_lease_can_be_kept_and_cleared_while_adb_is_broken() {
    let broken = || json!({ "faults": ["server", "adb"] });
    let lease = "expired unconfirmed failed lease, unseen launch";
    let it = situation(lease, "only the launcher", broken());
    let check = json!({ "name": "check", "lease": LEASE });
    assert_eq!(it.run(&check)["code"], "ADB_QUERY_FAILED");
    assert_eq!(it.run(&release(true))["code"], "ADB_QUERY_FAILED");
    let renew = json!({ "name": "renew", "lease": LEASE });
    assert_eq!(it.run(&renew)["ok"]["expiresInSeconds"], 600);
    // Its launch is ended, but without adb nothing shows that the emulator is gone.
    assert_eq!(it.run(&recover())["code"], "LEASE_NOT_GONE");
    assert_eq!(it.world.events(), ["SIGTERM 2000"]);
}

/// A group that the launch does not lead has other processes in it. Group 1 means all.
#[test]
fn signals_go_only_to_a_group_that_the_launch_leads() {
    for (recorded, actual) in [(1, 1), (1999, 1999), (2000, 1999)] {
        let mut lease = record("failed lease, unseen launch");
        lease["launch"]["pgid"] = recorded.into();
        let mut launcher = device("only the launcher");
        launcher["processes"][0]["pgid"] = actual.into();
        let it = Situation::new(&json!({
            "records": { "P": lease }, "world": world(&launcher, json!({})),
        }));
        assert_eq!(it.run(&recover())["code"], "LEASE_NOT_GONE");
        assert_eq!(it.world.events(), [""; 0], "{recorded} {actual}");
        assert_eq!(it.records()["P.json"]["state"], "stopping");
    }
}

/// A launcher's ID that belongs to someone else's process now says nothing about its group.
#[test]
fn a_process_that_cannot_be_seen_is_not_taken_for_one_that_ended() {
    let mut device = device("launched emulator");
    device["processes"][0]["hidden"] = true.into();
    let it = Situation::new(&json!({
        "records": { "P": record("unconfirmed failed lease, unseen launch") },
        "world": world(&device, json!({})),
    }));
    assert_eq!(it.run(&release(true))["code"], "LEASE_NOT_GONE");
    assert_eq!(it.world.events(), [""; 0]);
}
