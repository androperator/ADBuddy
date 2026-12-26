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
use std::time::Duration;

use adbuddy_lease::Code;
use adbuddy_lease::acquire::Request;
use adbuddy_lease::boot::Start;
use adbuddy_lease::engine::Engine;
use adbuddy_lease::store::Store;
use adbuddy_lease::world::World;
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

/// Whatever is on record and whatever runs, a command is let through only if a check
/// passes, on the connection that was checked, and asking changes nothing.
#[test]
fn a_permit_is_a_check() {
    let mut permitted = 0;
    for (record_name, record) in records() {
        for (device_name, device) in devices() {
            let at = format!("{record_name} | {device_name}");
            let situation = Situation::new(&json!({
                "records": { "P": record }, "world": world(&device, json!({})),
            }));
            let before = situation.records();
            let engine = situation.engine();
            let checked = engine.check(LEASE, None, &[]).map_err(|it| it.code());
            let permit = engine.permit(LEASE, None).map_err(|it| it.code());
            permitted += usize::from(permit.is_ok());
            if let Ok(permit) = &permit {
                assert_eq!((permit.transport, permit.is_phone), (7, false), "{at}");
            }
            assert_eq!(
                permit.map(|it| it.serial),
                checked.map(|it| it.serial),
                "{at}"
            );
            assert_eq!(situation.records(), before, "{at}");
            assert_eq!(situation.world.events(), [""; 0], "{at}");
        }
    }
    assert!(permitted > 0);

    let situation = situation("ready lease, adopted", "other emulator", json!({}));
    let permit = |serial| situation.engine().permit(LEASE, Some(serial));
    assert_eq!(permit("emulator-5554").unwrap().serial, "emulator-5554");
    let other = permit("emulator-5556").unwrap_err();
    assert_eq!(other.code(), Code::LeaseWrongDevice);
}

/// Restarting adb inside takes a moment. Waiting for anything else would be in vain, and
/// others need the lock meanwhile.
#[test]
fn gives_an_emulator_a_short_time_to_come_back() {
    const READY: &str = "ready lease, adopted";
    let good = device("other emulator")["emulators"].clone();
    for (name, code) in [
        ("offline other emulator", Code::LeaseBootUnconfirmed),
        ("hung other emulator", Code::LeaseBootUnconfirmed),
        ("unlisted other emulator", Code::AdbQueryFailed),
    ] {
        let it = situation(READY, name, json!({}));
        let root = it.store.root().to_owned();
        it.world.on_sleep.replace(Some(Box::new(move |_| {
            let store = Store::new(&root);
            let free = store.lock(Duration::ZERO, None).is_ok();
            assert!(free, "others can use their leases during a pause");
        })));
        let before = it.records();
        let refused = it.engine().permit_when_back(LEASE, None).unwrap_err();
        assert_eq!(refused.code(), code, "{name}");
        assert_eq!(it.world.elapsed().as_secs(), 30, "{name}");
        assert_eq!(it.records(), before);

        let it = situation(READY, name, json!({}));
        let good = good.clone();
        it.world.on_sleep.replace(Some(Box::new(move |world| {
            if world.elapsed().as_secs() >= 5 {
                world.replace("emulators", good.clone());
            }
        })));
        let permit = it.engine().permit_when_back(LEASE, None).unwrap();
        assert_eq!(permit.serial, "emulator-5554");
        assert!(it.world.elapsed().as_secs() < 15, "{name}");
    }
    for (record, device, serial, code) in [
        (READY, "nothing", None, Code::LeaseWrongDevice),
        (READY, "rebooted other emulator", None, Code::LeaseRebooted),
        (
            READY,
            "offline other emulator",
            Some("emulator-5556"),
            Code::LeaseWrongDevice,
        ),
        (
            "failed lease, adopted",
            "nothing",
            None,
            Code::LeaseNotReady,
        ),
        (
            "expired ready lease, adopted",
            "other emulator",
            None,
            Code::LeaseExpired,
        ),
    ] {
        let it = situation(record, device, json!({}));
        let refused = it.engine().permit_when_back(LEASE, serial).unwrap_err();
        assert_eq!(refused.code(), code, "{record} | {device}");
        assert_eq!(it.world.elapsed(), Duration::ZERO, "{record} | {device}");
    }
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

    // A deleted AVD's emulator may only be known to adb. While it runs, so does the record.
    let gone = json!({ "avdList": [] });
    let it = situation("stopping lease, adopted", UNNAMED, gone);
    assert_eq!(it.run(&release(true))["code"], "LEASE_NOT_GONE");
    assert_eq!(it.records()["P.json"]["state"], "stopping");

    // A deleted AVD's record goes once the launcher has, as another AVD's does.
    let left = "only something the launch left";
    let it = situation("failed lease, seen launch", left, json!({ "avdList": [] }));
    assert_eq!(it.run(&recover())["ok"]["recovered"], true);
    assert_eq!(it.records(), json!({}));
}

/// adb knows it only by the AVD's former name, which the older tool takes for nothing.
#[test]
fn an_emulator_whose_avd_was_renamed_is_not_forgotten() {
    let avds = json!([{ "name": "Q", "path": "/avds/P.avd", "api": 35, "form": "phone", "playStore": false }]);
    let it = situation(
        "stopping lease, adopted",
        UNNAMED,
        json!({ "avdList": avds }),
    );
    let result = it.run(&release(true));
    assert_eq!(result["code"], "LEASE_NOT_GONE", "{result}");
    assert_eq!(it.records()["P.json"]["state"], "stopping");
    assert_eq!(it.world.events(), [""; 0]);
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
    assert_eq!(it.run(&recover())["code"], "ADB_QUERY_FAILED");
    assert_eq!(it.world.events(), ["SIGTERM 2000"]);
}

/// Everything about others that can hang or fail does, and is not even asked for.
#[test]
fn a_check_needs_only_its_own_emulator() {
    let check = json!({ "name": "check", "lease": LEASE });
    let with_a_mute_one = |own: &str| {
        let it = situation("ready lease, adopted", own, json!({ "faults": ["ps"] }));
        let mut emulators = device(own)["emulators"].as_array().unwrap().clone();
        let mut mute = emulators[0].clone();
        for (key, value) in [("serial", json!("emulator-5560")), ("pid", json!(4100))] {
            mute[key] = value;
        }
        mute["consoleDead"] = true.into();
        emulators.insert(0, mute);
        it.world.replace("emulators", emulators.into());
        it
    };
    let checked = with_a_mute_one("other emulator").run(&check);
    assert_eq!(checked["ok"]["serial"], "emulator-5554", "{checked}");
    // What is wrong with its own still counts.
    for (own, code) in [
        ("rebooted other emulator", "LEASE_REBOOTED"),
        ("unmarked other emulator", "LEASE_MARKER_MISMATCH"),
        ("hung other emulator", "LEASE_BOOT_UNCONFIRMED"),
        ("mute other emulator", "ADB_QUERY_FAILED"),
        // The lease's own process still runs, so asking again may help.
        ("renamed other emulator", "ADB_QUERY_FAILED"),
        // Another process serves the port, and without `ps` nothing says which.
        ("launched emulator", "ADB_QUERY_FAILED"),
    ] {
        let result = with_a_mute_one(own).run(&check);
        assert_eq!(result["code"], code, "{own}: {result}");
    }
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

fn acquire(changes: Value) -> Value {
    let mut operation = json!({ "name": "acquire", "avd": "P" });
    for (key, value) in changes.as_object().unwrap() {
        operation[key] = value.clone();
    }
    operation
}

fn restart() -> Value {
    json!({ "name": "restart", "lease": LEASE })
}

fn free(plan: Value) -> Situation {
    let changes = json!({ "launchPlan": launch_plan(&plan) });
    Situation::new(&json!({ "records": {}, "world": world(&device("nothing"), changes) }))
}

fn launches_in(situation: &Situation) -> Vec<String> {
    let mut events = situation.world.events();
    events.retain(|event| event.starts_with("launch"));
    events
}

/// Dies at every point of a start in turn. Nothing may run that no record knows of, nobody
/// else may be given it, and the AVD has to be usable again.
fn a_start_dies_anywhere(new: impl Fn() -> Situation, name: &str, operation: &Value) {
    for steps in 0.. {
        let at = format!("{name} | {operation} | step {steps}");
        let situation = new();
        situation.world.dies_after.set(Some(steps));
        let run = catch_unwind(AssertUnwindSafe(|| situation.run(operation)));
        situation.world.dies_after.set(None);
        match run {
            Ok(result) => {
                assert!(result["ok"]["lease"].is_string(), "{at}: {result}");
                assert!(steps > 10, "{at}");
                return;
            }
            Err(reason) if reason.is::<Died>() => {}
            Err(reason) => std::panic::resume_unwind(reason),
        }
        let left = situation.store.read().unwrap();
        assert!(left.corrupt.is_empty(), "{at}");
        let launched = !launches_in(&situation).is_empty();
        if launched {
            let groups = situation.world.groups();
            let recorded = situation.records()["P.json"]["launch"]["pgid"].as_u64();
            assert_eq!(
                groups.into_iter().collect::<Vec<_>>(),
                [recorded.unwrap()],
                "{at}"
            );
        }

        // The next one may get a free AVD, but never one that is being started.
        let next = situation.run(&acquire(json!({})));
        if launched {
            assert_eq!(next["code"], "LEASE_HELD", "{at}");
        }
        assert!(situation.world.groups().len() <= 1, "{at}: {next}");

        // Hours later, the lease is no longer in force.
        situation.world.wall.set(5 * 3_600_000);
        situation.world.sleep(std::time::Duration::from_secs(60));
        let recovered = situation.run(&recover());
        let done = recovered["code"].is_null() || recovered["code"] == "LEASE_NOT_FOUND";
        assert!(done, "{at}: {recovered} {}", situation.records());
        let again = situation.run(&acquire(json!({ "takeRunning": true })));
        assert!(again["ok"]["lease"].is_string(), "{at}: {again}");
    }
}

#[test]
fn a_start_that_died_leaves_nothing_unknown() {
    let from =
        |record: &'static str, device: &'static str| move || situation(record, device, json!({}));
    let expired = "expired ready lease, adopted";
    std::thread::scope(|scope| {
        scope.spawn(|| a_start_dies_anywhere(|| free(json!({})), "free", &acquire(json!({}))));
        scope.spawn(|| {
            let becomes = || free(json!({ "becomes": true }));
            a_start_dies_anywhere(becomes, "becomes", &acquire(json!({})));
        });
        scope.spawn(|| {
            let new = from("idle", "other emulator");
            a_start_dies_anywhere(new, "idle", &acquire(json!({})));
        });
        scope.spawn(|| {
            let new = from(expired, "nothing");
            a_start_dies_anywhere(new, "cleared", &acquire(json!({ "reclaim": true })));
        });
        scope.spawn(|| {
            let new = from(expired, "other emulator");
            let take = acquire(json!({ "reclaim": true, "takeRunning": true }));
            a_start_dies_anywhere(new, "taken over", &take);
        });
        scope.spawn(|| {
            let new = from("ready lease, adopted", "slow other emulator");
            a_start_dies_anywhere(new, "running", &restart());
        });
        scope.spawn(|| {
            let new = from("ready lease, seen launch", "hung launched emulator");
            a_start_dies_anywhere(new, "hung", &restart());
        });
    });
}

#[test]
fn a_new_lease_passes_its_check() {
    let started = free(json!({}));
    let running = situation("idle", "unmarked other emulator", json!({}));
    for situation in [started, running] {
        let acquired = situation.run(&acquire(json!({})));
        let lease = &acquired["ok"]["lease"];
        assert!(lease.is_string(), "{acquired}");
        let checked = situation.run(&json!({ "name": "check", "lease": lease }));
        assert_eq!(checked["ok"]["serial"], "emulator-5554", "{checked}");
    }
}

/// Calls `act` in the middle of a wait, as someone else would act then.
fn during_the_wait(
    situation: &Situation,
    seconds: i64,
    act: impl Fn(&simulation::Simulation) + 'static,
) {
    let done = std::cell::Cell::new(false);
    situation
        .world
        .on_sleep
        .replace(Some(Box::new(move |world| {
            if !done.get() && world.elapsed().as_secs() as i64 >= seconds {
                done.set(true);
                act(world);
            }
        })));
}

fn someone_else<T>(
    world: &simulation::Simulation,
    store: &adbuddy_lease::store::Store,
    act: impl FnOnce(&Engine) -> T,
) -> T {
    act(&Engine {
        world,
        store: store.clone(),
        cancel: None,
    })
}

#[test]
fn whoever_takes_over_during_a_boot_is_left_alone() {
    // The first lease that the simulation gives out.
    const NEW: &str = "00000002";
    // Released: the lease is gone.
    let it = free(json!({}));
    let store = it.store.clone();
    during_the_wait(&it, 9, move |world| {
        let released = someone_else(world, &store, |engine| engine.release(NEW, true));
        assert!(released.unwrap().stopped);
    });
    assert_eq!(it.run(&acquire(json!({})))["code"], "LEASE_NOT_FOUND");
    assert_eq!(it.records(), json!({}));

    // Started again: this launch is not the one to wait for.
    let it = free(json!({}));
    let store = it.store.clone();
    during_the_wait(&it, 9, move |world| {
        let again = someone_else(world, &store, |engine| {
            engine.restart(NEW, &Default::default())
        });
        assert_eq!(again.unwrap().lease, NEW);
    });
    assert_eq!(it.run(&acquire(json!({})))["code"], "LEASE_NOT_FOUND");
    assert_eq!(it.records()["P.json"]["state"], "ready");

    // Marked by a tool that died: a failed lease is not brought back, and a stop goes on,
    // however this boot ends.
    let ends = [
        (json!({}), "LEASE_NOT_READY"),
        (json!({ "bootedAfter": 900_000 }), "EMULATOR_BOOT_TIMEOUT"),
        (
            json!({ "bootedAfter": 900_000, "exitsAfter": 30_000 }),
            "EMULATOR_START_FAILED",
        ),
        (json!({ "bootedAfter": 900_000 }), "CANCELED"),
    ];
    for ((plan, code), state) in ends
        .iter()
        .flat_map(|end| ["failed", "stopping"].map(|state| (end, state)))
    {
        let at = format!("{code}, {state}");
        let it = free(plan.clone());
        let store = it.store.clone();
        let cancel = (*code == "CANCELED").then(|| it.cancel.clone());
        during_the_wait(&it, 9, move |world| {
            let mut record = store.read().unwrap().valid[0].record.to_json();
            record["state"] = state.into();
            record.as_object_mut().unwrap().remove("expected");
            if state == "stopping" {
                record["stoppingSince"] = record["updatedAt"].clone();
            }
            let file = store.root().join("leases/P.json");
            std::fs::write(file, record.to_string()).unwrap();
            let read = store.read().unwrap();
            assert!(read.corrupt.is_empty(), "{record} {:?}", read.corrupt);
            assert!(world.has_emulator());
            if let Some(cancel) = &cancel {
                cancel.request();
            }
        });
        let result = it.run(&acquire(json!({})));
        assert_eq!(result["code"], *code, "{at}: {result}");
        assert_eq!(result["details"]["lease"], NEW, "{at}");
        assert!(result["details"]["log"].is_string(), "{at}");
        let is_canceled = *code == "CANCELED";
        let is_left = state == "failed" || is_canceled;
        let has_exited = !plan["exitsAfter"].is_null();
        assert_eq!(it.world.has_emulator(), is_left && !has_exited, "{at}");
        let records = it.records();
        let expected = if is_left { json!(state) } else { Value::Null };
        assert_eq!(records["P.json"]["state"], expected, "{at}");
        if *code == "LEASE_NOT_READY" {
            assert_eq!(result["details"]["state"], state);
        }
        let stops = it.world.events().len() - 1;
        assert_eq!(stops > 0, !is_left && !has_exited, "{at}");
    }
}

#[test]
fn canceling_a_boot_leaves_a_lease_that_can_be_released() {
    for seconds in [0, 1, 9] {
        let it = free(json!({}));
        let cancel = it.cancel.clone();
        during_the_wait(&it, seconds, move |_| cancel.request());
        let result = it.run(&acquire(json!({})));
        assert_eq!(result["code"], "CANCELED", "{result}");
        let lease = result["details"]["lease"].as_str().unwrap();
        assert_eq!(it.records()["P.json"]["state"], "failed");
        assert_eq!(it.world.events().len(), 1, "it was only started");
        // The emulator goes on, and is seen by the time someone releases it.
        it.world.on_sleep.replace(None);
        it.world.sleep(std::time::Duration::from_secs(30));
        let released = someone_else(&it.world, &it.store, |engine| engine.release(lease, true));
        assert!(released.unwrap().stopped);
        assert_eq!(it.records(), json!({}));
    }
}

#[test]
fn an_emulator_that_someone_else_started_during_a_boot_is_not_taken_for_its_own() {
    let it = free(json!({ "bootedAfter": 40_000 }));
    // By now the lease's own emulator was seen.
    during_the_wait(&it, 21, |world| {
        let other = device("unmarked other emulator");
        for part in ["processes", "emulators"] {
            world.replace(part, other[part].clone());
        }
    });
    let result = it.run(&acquire(json!({})));
    assert_eq!(result["code"], "LEASE_BOOT_UNCONFIRMED", "{result}");
    assert_eq!(it.records()["P.json"]["state"], "failed");
    assert!(it.world.has_emulator());
    assert_eq!(it.world.replace("emulators", json!([]))[0]["marker"], "");
}

#[test]
fn a_boot_that_ends_while_adb_is_broken_leaves_a_lease_to_clear() {
    for plan in [
        json!({ "bootedAfter": 900_000 }),
        json!({ "bootedAfter": 175_000 }),
        json!({ "bootedAfter": 900_000, "exitsAfter": 175_000 }),
    ] {
        let it = free(plan.clone());
        during_the_wait(&it, 170, |world| {
            world.replace("faults", json!(["server", "adb"]));
        });
        let result = it.run(&acquire(json!({})));
        let details = &result["details"];
        assert_eq!(result["code"], "EMULATOR_BOOT_TIMEOUT", "{plan}: {result}");
        assert!(details["lease"].is_string() && details["log"].is_string());
        assert_eq!(details["leaseKept"], true);
        assert_eq!(it.records()["P.json"]["state"], "failed");
        it.world.on_sleep.replace(None);
        it.world.replace("faults", json!([]));
        let cleared = it.run(&recover());
        assert!(cleared["ok"].is_object(), "{plan}: {cleared}");
        assert!(!it.world.has_emulator());
        assert_eq!(it.records(), json!({}));
    }
}

#[test]
fn a_boot_goes_on_while_the_adb_server_is_away() {
    // With no `adb` that could start another server, too.
    for fault in ["server", "adbProgram"] {
        let it = free(json!({}));
        it.world.on_sleep.replace(Some(Box::new(move |world| {
            let is_away = (3..13).contains(&world.elapsed().as_secs());
            let faults = if is_away { json!([fault]) } else { json!([]) };
            world.replace("faults", faults);
        })));
        let result = it.run(&acquire(json!({})));
        assert!(result["ok"]["lease"].is_string(), "{fault}: {result}");
    }
    // It went away for good. With no `adb`, someone else starts another one later.
    for faults in [json!(["serverGone"]), json!(["serverGone", "adbProgram"])] {
        let it = free(json!({}));
        let at_3 = faults.clone();
        it.world.on_sleep.replace(Some(Box::new(move |world| {
            match world.elapsed().as_millis() {
                3000 => drop(world.replace("faults", at_3.clone())),
                13_000 if at_3.as_array().unwrap().len() == 2 => {
                    world.replace("faults", json!([]));
                }
                _ => {}
            }
        })));
        let result = it.run(&acquire(json!({})));
        assert!(result["ok"]["lease"].is_string(), "{faults}: {result}");
    }
}

#[test]
fn an_error_during_a_boot_names_the_lease() {
    let it = free(json!({}));
    let leases = it.store.root().join("leases");
    let aside = it.store.root().join("aside");
    let (from, to) = (leases.clone(), aside.clone());
    during_the_wait(&it, 9, move |_| {
        std::fs::rename(&from, &to).unwrap();
        std::fs::write(&from, "").unwrap();
    });
    let result = it.run(&acquire(json!({})));
    std::fs::remove_file(&leases).unwrap();
    std::fs::rename(&aside, &leases).unwrap();
    assert_eq!(result["code"], "LEASE_STORE_ERROR", "{result}");
    assert_eq!(result["details"]["lease"], it.records()["P.json"]["id"]);
}

/// As when the disk is full.
#[test]
fn a_launch_that_cannot_be_noted_names_its_lease() {
    use std::os::unix::fs::PermissionsExt;
    for (operation, refused) in [
        (acquire(json!({})), false),
        (acquire(json!({})), true),
        (restart(), false),
        (restart(), true),
    ] {
        let is_restart = operation["name"] == "restart";
        let changes = json!({ "launchPlan": launch_plan(&json!({ "refused": refused })) });
        let records = if is_restart {
            json!({ "P": record("ready lease, adopted") })
        } else {
            json!({})
        };
        let world = world(&device("nothing"), changes);
        let it = Situation::new(&json!({ "records": records, "world": world }));
        let leases = it.store.root().join("leases");
        let folder = leases.clone();
        let allow = |folder: &std::path::Path, mode| {
            std::fs::set_permissions(folder, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        it.world
            .on_launch
            .replace(Some(Box::new(move |_| allow(&folder, 0o500))));
        let result = it.run(&operation);
        allow(&leases, 0o700);
        let code = if refused {
            "EMULATOR_START_FAILED"
        } else {
            "LEASE_STORE_ERROR"
        };
        assert_eq!(result["code"], code, "{result}");
        let lease = it.records()["P.json"]["id"].clone();
        assert!(lease.is_string());
        assert_eq!(result["details"]["lease"], lease, "{result}");
        assert!(result["details"]["log"].is_string());
        // And that is enough to end it.
        it.world.on_launch.replace(None);
        it.world.sleep(std::time::Duration::from_secs(30));
        let lease = lease.as_str().unwrap();
        let released = someone_else(&it.world, &it.store, |engine| engine.release(lease, true));
        assert!(released.is_ok(), "{operation} {refused}: {released:?}");
        assert!(!it.world.has_emulator());
        assert_eq!(it.records(), json!({}));
    }
}

/// Breaks the lease folder at every point in turn. Whoever gets an error has to know the
/// lease that it left them, and nothing about anyone else's.
#[test]
fn an_error_names_the_lease_it_leaves_and_no_other() {
    let stale = "expired unconfirmed failed lease, unseen launch";
    for (from, device_name) in [
        (None, "nothing"),
        (Some("idle"), "other emulator"),
        (Some("expired ready lease, adopted"), "other emulator"),
        (Some("expired ready lease, adopted"), "nothing"),
        (
            Some("expired stopping lease, seen launch"),
            "launched emulator",
        ),
        (Some(stale), "launched emulator"),
    ] {
        let mut named = 0;
        for steps in 0.. {
            let at = format!("{from:?}, {device_name}, step {steps}");
            let it = match from {
                Some(name) => {
                    let mut stale = record(name);
                    if !stale["stoppingSince"].is_null() {
                        stale["stoppingSince"] = "2026-12-06T23:00:00.000Z".into();
                    }
                    let world = world(&device(device_name), json!({}));
                    Situation::new(&json!({ "records": { "P": stale }, "world": world }))
                }
                None => free(json!({})),
            };
            let other = it.store.root().join("leases/Other.json");
            let broken = other.clone();
            // Reading a folder as a file fails.
            let break_it = move |_: &simulation::Simulation| {
                std::fs::create_dir_all(&broken).unwrap();
            };
            it.world.on_step.replace(Some((steps, Box::new(break_it))));
            let asked = if from.is_some_and(|record| record != "idle") {
                json!({ "takeRunning": true, "reclaim": true })
            } else {
                json!({})
            };
            let result = it.run(&acquire(asked));
            if it.world.on_step.take().is_some() {
                assert!(result["code"].is_null(), "{at}: {result}");
                break;
            }
            std::fs::remove_dir(&other).unwrap();
            if result["code"].is_null() {
                continue;
            }
            assert_eq!(result["code"], "LEASE_STORE_ERROR", "{at}: {result}");
            let details = &result["details"];
            assert!(!details.to_string().contains(LEASE), "{at}: {result}");
            let records = it.records();
            let left = &records["P.json"];
            if left["kind"] == "lease" && left["id"] != LEASE {
                named += 1;
                assert_eq!(details["lease"], left["id"], "{at}: {result}");
                assert_eq!(details["log"], left["launch"]["log"], "{at}: {result}");
            }
        }
        assert!(named > 0, "{from:?}, {device_name}");
    }
}

/// The marker may be on the device by then, but the lease that was there still is too.
#[test]
fn a_takeover_that_fails_keeps_what_was_there() {
    let faults = json!({ "faults": ["writeMarker"] });
    let it = situation("idle", "other emulator", faults.clone());
    let before = it.records();
    let result = it.run(&acquire(json!({})));
    assert_eq!(result["code"], "LEASE_MARKER_FAILED", "{result}");
    assert_eq!(it.records(), before);

    let it = situation("expired ready lease, adopted", "other emulator", faults);
    let before = it.records();
    let asked = acquire(json!({ "takeRunning": true, "reclaim": true }));
    let result = it.run(&asked);
    assert_eq!(result["code"], "LEASE_MARKER_FAILED", "{result}");
    assert_eq!(it.records(), before);
    it.world.replace("faults", json!([]));
    let result = it.run(&asked);
    assert_eq!(result["ok"]["reclaimed"], LEASE, "{result}");
}

#[test]
fn nothing_begins_once_it_is_canceled() {
    let it = free(json!({}));
    it.cancel.request();
    assert_eq!(it.run(&acquire(json!({})))["code"], "CANCELED");
    assert_eq!(it.records(), json!({}));
    assert_eq!(it.world.events(), Vec::<String>::new());

    let it = phone_situation(Some("hold"));
    let before = it.phone_records();
    it.cancel.request();
    let unhold = json!({ "name": "unhold", "phone": "PHONE1" });
    assert_eq!(it.run(&unhold)["code"], "CANCELED");
    assert_eq!(it.phone_records(), before);

    let it = situation("ready lease, adopted", "other emulator", json!({}));
    let before = it.records();
    it.cancel.request();
    assert_eq!(it.run(&restart())["code"], "CANCELED");
    assert_eq!(it.records(), before);
    assert_eq!(it.world.events(), Vec::<String>::new());
}

/// Cancels at every point of an operation in turn. As long as nothing has changed by then,
/// nothing does, and no emulator is stopped or started unless that is on record already. The
/// only exception is while a record is made, which takes no time. That is up to three steps,
/// for its ID and times, and one more for a release, which clears its mark first. A cancel
/// while settings are being written is too late for them as well.
fn cancels_anywhere(new: impl Fn() -> Situation, name: &str, operation: &Value) {
    let at = format!("{name} | {operation}");
    let is_begun = |state: &Value| {
        let mut records = state[0].as_object().unwrap().values();
        records.any(|it| it["state"] == "stopping" || it["state"] == "booting")
    };
    let mut late = Vec::new();
    for steps in 0.. {
        let it = new();
        let root = it.store.root().to_owned();
        let state = move |world: &simulation::Simulation| {
            let mut events = world.events();
            events.retain(|event| !event.starts_with("read"));
            let files = |name| Situation::files(root.join(name));
            json!([files("leases"), files("phones"), events])
        };
        let first = state(&it.world);
        let seen = std::rc::Rc::new(std::cell::RefCell::new(None));
        let (then, cancel, look) = (seen.clone(), it.cancel.clone(), state.clone());
        let on_step = move |world: &simulation::Simulation| {
            cancel.request();
            then.replace(Some(look(world)));
        };
        it.world.on_step.replace(Some((steps, Box::new(on_step))));
        let result = it.run(operation);
        let last = state(&it.world);
        let Some(then) = seen.take() else {
            assert!(steps > 0, "{at}: {result}");
            assert!(result["code"].is_null() && last != first, "{at}: {result}");
            let settings = usize::from(operation["developerOptions"] == true);
            assert!(late.len() <= 4 + settings, "{at}: {late:#?}");
            return;
        };
        // Whatever has changed is named, and not only told by a code.
        if last != first && result["code"] == "CANCELED" {
            let details = &result["details"];
            let is_named = !details["lease"].is_null() || !details["avd"].is_null();
            assert!(is_named, "{at} | step {steps}: {result}");
        }
        let changed = then == first && last != first;
        let begun = !is_begun(&then) && then[2] != last[2];
        if changed || begun {
            late.push(format!("step {steps}: {result}, {last}"));
        } else if last == first {
            assert_eq!(result["code"], "CANCELED", "{at} | step {steps}");
        }
    }
}

/// A phone after `before`, if anything.
fn phone_situation(before: Option<&str>) -> Situation {
    let phones = json!([{ "serial": "PHONE1", "hardware": "PHONE1", "bootId": "boot" }]);
    let world = world(&device("nothing"), json!({ "phones": phones }));
    let it = Situation::new(&json!({ "records": {}, "world": world }));
    if let Some(name) = before {
        let done = it.run(&json!({ "name": name, "phone": "PHONE1" }));
        assert!(done["ok"].is_object(), "{done}");
    }
    it
}

#[test]
fn nothing_begins_after_a_cancel_at_any_point() {
    let ready = "ready lease, seen launch";
    let expired = "expired ready lease, seen launch";
    let mut cases = Vec::new();
    for device in ["launched emulator", "hung launched emulator"] {
        cases.push((ready, device, release(true)));
        cases.push((ready, device, restart()));
        cases.push((expired, device, recover()));
    }
    let taking = json!({ "takeRunning": true, "reclaim": true });
    cases.extend([
        (ready, "launched emulator", release(false)),
        (ready, "nothing", restart()),
        (
            "idle",
            "other emulator",
            start(json!({ "reuse": true, "developerOptions": true })),
        ),
        ("idle", "other emulator", acquire(json!({}))),
        (expired, "launched emulator", acquire(taking)),
        (expired, "nothing", acquire(json!({ "reclaim": true }))),
        (
            "idle",
            "other emulator",
            json!({ "name": "stop", "avd": "P" }),
        ),
        (
            "idle",
            "hung other emulator",
            json!({ "name": "stop", "avd": "P" }),
        ),
        (
            ready,
            "nothing",
            start(json!({ "lease": LEASE, "developerOptions": true })),
        ),
    ]);
    std::thread::scope(|scope| {
        for (lease, device, operation) in cases {
            let new = move || situation(lease, device, json!({}));
            scope.spawn(move || cancels_anywhere(new, device, &operation));
        }
        for operation in [
            acquire(json!({})),
            start(json!({ "developerOptions": true })),
            json!({ "name": "delete", "avd": "P" }),
            json!({ "name": "create", "avd": "P", "replace": true }),
        ] {
            let new = || free(json!({}));
            scope.spawn(move || cancels_anywhere(new, "free", &operation));
        }
        for (before, name) in [
            (None, "acquirePhone"),
            (None, "hold"),
            (Some("acquirePhone"), "hold"),
        ] {
            let operation = json!({ "name": name, "phone": "PHONE1" });
            let new = move || phone_situation(before);
            scope.spawn(move || cancels_anywhere(new, "phone", &operation));
        }
    });
}

#[test]
fn canceling_while_the_lock_is_busy_says_what_is_left() {
    let it = free(json!({}));
    let (cancel, store) = (it.cancel.clone(), it.store.clone());
    let (held, is_held) = std::sync::mpsc::channel();
    during_the_wait(&it, 1, move |_| {
        cancel.request();
        let store = store.clone();
        let held = held.clone();
        std::thread::spawn(move || {
            let section = store.lock(std::time::Duration::ZERO, None).unwrap();
            held.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_secs(8));
            drop(section);
        });
        is_held
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
    });
    let result = it.run(&acquire(json!({})));
    assert_eq!(result["code"], "CANCELED");
    assert_eq!(result["details"]["leaseKept"], true);
    assert_eq!(it.records()["P.json"]["state"], "booting");
}

#[test]
fn canceling_a_wait_for_an_avd_changes_nothing() {
    let it = situation("ready lease, adopted", "other emulator", json!({}));
    let before = it.records();
    let cancel = it.cancel.clone();
    during_the_wait(&it, 15, move |_| cancel.request());
    let result = it.run(&acquire(json!({ "waitSeconds": 60 })));
    assert_eq!(result["code"], "CANCELED");
    assert_eq!(it.records(), before);
    assert_eq!(it.world.elapsed().as_secs(), 15);
}

#[test]
fn waits_for_an_avd_until_it_is_free() {
    let it = situation("ready lease, adopted", "other emulator", json!({}));
    let store = it.store.clone();
    during_the_wait(&it, 12, move |world| {
        someone_else(world, &store, |engine| engine.release(LEASE, false)).unwrap();
    });
    let result = it.run(&acquire(json!({ "waitSeconds": 60 })));
    assert_eq!(result["ok"]["adopted"], true, "{result}");
    assert_eq!(it.world.elapsed().as_secs(), 20);

    let it = situation("ready lease, adopted", "other emulator", json!({}));
    let result = it.run(&acquire(json!({ "waitSeconds": 15 })));
    assert_eq!(result["code"], "LEASE_HELD");
    assert_eq!(it.world.elapsed().as_secs(), 15);
}

#[test]
fn nothing_begins_during_maintenance() {
    let it = situation("ready lease, adopted", "other emulator", json!({}));
    let pause = |on| {
        let section = it.store.lock(std::time::Duration::ZERO, None).unwrap();
        section.set_maintenance(on).unwrap();
    };
    pause(true);
    for operation in [acquire(json!({})), restart()] {
        assert_eq!(it.run(&operation)["code"], "LEASE_MAINTENANCE");
    }
    // Holders can still finish.
    assert_eq!(it.run(&release(false))["ok"]["stopped"], false);
    assert_eq!(it.run(&acquire(json!({})))["code"], "LEASE_MAINTENANCE");
    pause(false);
    assert_eq!(it.run(&acquire(json!({})))["ok"]["adopted"], true);
}

#[test]
fn an_emulator_that_restarts_while_it_is_marked_is_not_handed_over() {
    let mut restarts = device("other emulator");
    restarts["emulators"][0]["restartsAs"] = boot(2).into();
    let it = Situation::new(&json!({
        "records": { "P": record("idle") }, "world": world(&restarts, json!({})),
    }));
    let before = it.records();
    let result = it.run(&acquire(json!({})));
    assert_eq!(result["code"], "LEASE_BOOT_UNCONFIRMED");
    assert_eq!(it.records(), before);

    // It restarted between the look at it and the lease.
    let it = situation("idle", "other emulator", json!({}));
    it.world.on_id.replace(Some(Box::new(|world| {
        let mut emulators = world.replace("emulators", json!([]));
        emulators[0]["bootId"] = boot(3).into();
        world.replace("emulators", emulators);
    })));
    let result = it.run(&acquire(json!({})));
    assert_eq!(result["code"], "LEASE_BOOT_UNCONFIRMED", "{result}");
    assert_eq!(it.records(), before);

    // One that was started for the lease stays on record, to be started again.
    let it = free(json!({ "restartsAs": boot(2) }));
    let result = it.run(&acquire(json!({})));
    assert_eq!(result["code"], "LEASE_BOOT_UNCONFIRMED");
    assert_eq!(it.records()["P.json"]["state"], "failed");
}

#[test]
fn only_harmless_emulator_options_are_passed_on() {
    let start = |options: &[&str]| {
        let it = free(json!({}));
        let start = Start {
            window: true,
            options: options.iter().map(|&option| option.into()).collect(),
            ..Start::default()
        };
        let request = Request {
            start,
            ..simulation::request(&acquire(json!({})))
        };
        let result = it.engine().acquire(&request).map_err(|error| error.code());
        (result.map(drop), launches_in(&it))
    };
    let (result, launches) = start(&["-gpu", "host", "-no-boot-anim"]);
    assert_eq!(result, Ok(()));
    let options = "-no-snapshot -crash-report-mode disabled -no-audio -gpu host -no-boot-anim";
    assert_eq!(launches, [format!("launch -avd P -port 5554 {options}")]);
    let refused = [
        &["-port", "5580"][..],
        &["-avd", "Q"],
        &["-no-snapshot", "-read-only"],
        &["-gpu"],
        &["-gpu", "-wipe-data"],
        &["host"],
    ];
    for options in refused {
        assert_eq!(start(options), (Err(Code::LeaseOptionRefused), vec![]));
    }
}

/// A look may find nothing while a program changes into another, or not be possible at all.
#[test]
fn one_bad_look_does_not_end_a_boot() {
    // Before adb lists the emulator, and after.
    let looks = [
        (3.0, "processes", json!([])),
        (9.0, "processes", json!([])),
        (9.0, "faults", json!(["ps", "adb"])),
    ];
    for (at, part, value) in looks {
        let it = free(json!({}));
        let was = std::cell::RefCell::new(None);
        let seen = std::rc::Rc::new(std::cell::Cell::new(false));
        let is_seen = seen.clone();
        it.world.on_sleep.replace(Some(Box::new(move |world| {
            let seconds = world.elapsed().as_secs_f64();
            if seconds >= at && was.borrow().is_none() {
                was.replace(Some(world.replace(part, value.clone())));
            } else if seconds > at && !is_seen.replace(true) {
                let was = was.borrow().clone().unwrap();
                world.replace(part, was);
            }
        })));
        let result = it.run(&acquire(json!({})));
        assert!(
            result["ok"]["lease"].is_string(),
            "{part} at {at}: {result}"
        );
        assert!(seen.get());
    }
}

/// Its own launch has ended, but the AVD is not free.
#[test]
fn a_boot_does_not_end_while_something_else_runs_the_avd() {
    let it = free(json!({ "bootedAfter": 900_000 }));
    during_the_wait(&it, 21, |world| {
        let mut other = device("other emulator");
        other["emulators"][0]["bootedAt"] = i64::MAX.into();
        for part in ["processes", "emulators"] {
            world.replace(part, other[part].clone());
        }
    });
    let result = it.run(&acquire(json!({})));
    assert_eq!(result["code"], "EMULATOR_BOOT_TIMEOUT", "{result}");
    assert!(it.world.has_emulator());
}

#[test]
fn a_lease_of_another_adb_server_is_not_started_again() {
    let mut elsewhere = record("ready lease, adopted");
    elsewhere["endpoint"] = "tcp:127.0.0.1:5038".into();
    let it = Situation::new(&json!({
        "records": { "P": elsewhere }, "world": world(&device("other emulator"), json!({})),
    }));
    let before = it.records();
    assert_eq!(it.run(&restart())["code"], "LEASE_ENDPOINT_MISMATCH");
    assert_eq!(it.records(), before);
    assert_eq!(it.world.events(), [""; 0]);
}

/// What makes a new start impossible has to come up before the old emulator is stopped.
#[test]
fn a_restart_that_cannot_work_stops_nothing() {
    let it = situation("ready lease, adopted", "other emulator", json!({}));
    let start = Start {
        options: vec!["-wipe-data".into()],
        ..Start::default()
    };
    let error = it.engine().restart(LEASE, &start).unwrap_err();
    assert_eq!(error.code(), Code::LeaseOptionRefused);

    let it = situation(
        "ready lease, adopted",
        "other emulator",
        json!({ "faults": ["programs"] }),
    );
    let before = it.records();
    assert_eq!(it.run(&restart())["code"], "ADB_QUERY_FAILED");
    let take = acquire(json!({ "reclaim": true }));
    assert_eq!(it.run(&take)["code"], "LEASE_HELD");
    assert_eq!(it.records(), before);
    assert_eq!(it.world.events(), [""; 0]);
}

#[test]
fn recover_says_why_adb_did_not_start() {
    // It is stopped, but only adb could show that it is gone.
    let broken = json!({ "faults": ["server", "adb"] });
    let it = situation(
        "expired ready lease, seen launch",
        "launched emulator",
        broken,
    );
    let failed = it.run(&recover());
    assert_eq!(it.world.events()[0], "SIGTERM 2000", "{failed}");
    assert_eq!(failed["code"], "ADB_QUERY_FAILED");
    assert_eq!(failed["details"]["records"][0]["code"], "LEASE_NOT_GONE");
    assert_eq!(it.records()["P.json"]["state"], "stopping");

    let broken = json!({ "faults": ["server", "adb"] });
    let it = situation(
        "expired ready lease, adopted",
        "other emulator",
        broken.clone(),
    );
    let failed = it.run(&recover());
    assert_eq!(failed["details"]["adbServer"], "server", "{failed}");
    let it = Situation::new(&json!({
        "records": {}, "world": world(&device("nothing"), broken),
    }));
    let failed = it.run(&recover());
    assert_eq!(failed["code"], "LEASE_NOT_FOUND");
    assert_eq!(failed["details"]["adbServer"], "server");
}

fn start(changes: Value) -> Value {
    let mut operation = json!({ "name": "start", "avd": "P" });
    for (key, value) in changes.as_object().unwrap() {
        operation[key] = value.clone();
    }
    operation
}

fn without_records(device_name: &str, changes: Value) -> Situation {
    Situation::new(&json!({ "records": {}, "world": world(&device(device_name), changes) }))
}

#[test]
fn a_start_wants_an_emulator_that_does_not_run() {
    for (record_name, device_name) in [
        ("idle", "other emulator"),
        ("idle", "offline other emulator"),
    ] {
        let it = situation(record_name, device_name, json!({}));
        let before = it.records();
        let refused = it.run(&start(json!({})));
        assert_eq!(refused["code"], "EMULATOR_ALREADY_RUNNING", "{refused}");
        assert_eq!(refused["details"]["serial"], "emulator-5554");
        assert_eq!(it.records(), before);
        assert_eq!(it.world.events(), [""; 0]);
    }
    let it = without_records("only the launcher", json!({}));
    let refused = it.run(&start(json!({ "reuse": true })));
    assert_eq!(refused["code"], "EMULATOR_ALREADY_RUNNING", "{refused}");
    assert_eq!(refused["details"]["retryable"], true);
}

#[test]
fn a_start_uses_a_running_emulator_if_asked() {
    let it = situation("idle", "other emulator", json!({}));
    let used = it.run(&start(json!({ "reuse": true, "developerOptions": true })));
    let expected = json!({ "avd": "P", "serial": "emulator-5554", "started": false, "log": null });
    assert_eq!(used["ok"], expected, "{used}");
    // Nobody may take it for one to hand on now.
    assert_eq!(it.records(), json!({}));
    assert_eq!(it.world.events(), ["settings emulator-5554"]);
}

#[test]
fn starts_as_asked() {
    for (asked, options) in [
        (
            json!({}),
            "-no-snapshot-load -no-boot-anim -crash-report-mode disabled",
        ),
        (
            json!({ "mode": "quick" }),
            "-no-boot-anim -crash-report-mode disabled",
        ),
        (
            json!({ "mode": "wipe", "headless": true }),
            "-wipe-data -no-boot-anim -crash-report-mode disabled -no-window -no-audio",
        ),
    ] {
        let it = without_records("nothing", json!({}));
        let started = it.run(&start(asked));
        assert_eq!(started["ok"]["started"], true, "{started}");
        assert_eq!(started["ok"]["serial"], "emulator-5554");
        assert!(started["ok"]["log"].as_str().unwrap().ends_with(".log"));
        assert_eq!(
            it.world.events(),
            [format!("launch -avd P -port 5554 {options}")]
        );
        assert_eq!(it.records(), json!({}));
    }
}

#[test]
fn the_next_start_or_stop_goes_on_after_one_that_died() {
    let stop = json!({ "name": "stop", "avd": "P" });
    for operation in [start(json!({ "reuse": true })), stop] {
        let is_start = operation["name"] == "start";
        for steps in 0.. {
            let from = if is_start {
                "nothing"
            } else {
                "slow other emulator"
            };
            let it = without_records(from, json!({}));
            it.world.dies_after.set(Some(steps));
            let run = catch_unwind(AssertUnwindSafe(|| it.run(&operation)));
            it.world.dies_after.set(None);
            let at = format!("{operation}, step {steps}: {}", it.records());
            assert!(it.store.read().unwrap().corrupt.is_empty(), "{at}");
            let died = match run {
                Ok(done) => {
                    assert!(done["code"].is_null(), "{at}: {done}");
                    false
                }
                Err(reason) if reason.is::<Died>() => true,
                Err(reason) => std::panic::resume_unwind(reason),
            };
            // Time for what was begun, and for a reservation to run out.
            it.world.sleep(std::time::Duration::from_secs(30));
            if died {
                it.world.wall.set(6 * 60 * 1000);
                let mut again = it.run(&operation);
                if again["code"] == "LEASE_RESERVED" {
                    // It sent the stop that was still to be sent.
                    it.world.sleep(std::time::Duration::from_secs(10));
                    again = it.run(&operation);
                }
                let is_done = again["code"].is_null() || again["code"] == "EMULATOR_NOT_RUNNING";
                if !is_done {
                    // The launch was let go, but nothing shows that it ran.
                    assert!(
                        is_start && again["code"] == "LEASE_RESERVED",
                        "{at}: {again}"
                    );
                    assert!(it.run(&recover())["code"].is_null(), "{at}");
                    let again = it.run(&operation);
                    assert!(again["code"].is_null(), "{at}: {again}");
                }
            }
            assert_eq!(it.world.has_emulator(), is_start, "{at}");
            assert_eq!(it.records(), json!({}), "{at}");
            assert!(it.world.groups().len() <= 1, "{at}");
            if !died {
                assert!(steps > 10, "{at}");
                break;
            }
        }
    }
}

#[test]
fn a_start_that_someone_else_cleared_up_after_still_counts() {
    // Anyone who looks at the AVD once adb lists its emulator ends the reservation.
    let it = without_records("nothing", json!({}));
    let store = it.store.clone();
    *it.world.on_sleep.borrow_mut() = Some(Box::new(move |world| {
        if world.has_emulator() && world.elapsed().as_secs() > 9 {
            let section = store.lock(std::time::Duration::ZERO, None).unwrap();
            for stored in store.read().unwrap().valid {
                section.remove(&stored).unwrap();
            }
        }
    }));
    let started = it.run(&start(json!({ "developerOptions": true })));
    assert_eq!(started["ok"]["started"], true, "{started}");
    assert_eq!(it.world.events()[1], "settings emulator-5554");
}

#[test]
fn an_emulator_that_replaced_ones_own_is_not_called_ones_own() {
    for is_canceled in [false, true] {
        // Never listed by adb before the other one has its place.
        let it = without_records("nothing", json!({ "bootedAfter": 900_000 }));
        let cancel = it.cancel.clone();
        during_the_wait(&it, 1, move |world| {
            let other = device("unmarked other emulator");
            for part in ["processes", "emulators"] {
                world.replace(part, other[part].clone());
            }
            if is_canceled {
                cancel.request();
            }
        });
        let result = it.run(&start(json!({})));
        assert_eq!(result["code"], "EMULATOR_START_FAILED", "{result}");
        assert!(result["details"]["exited"].is_null(), "{result}");
        assert!(it.world.has_emulator());
        assert_eq!(it.records(), json!({}));
    }
}

#[test]
fn an_error_of_a_start_names_the_emulator_it_leaves() {
    let mut named = 0;
    for steps in 0.. {
        let it = without_records("nothing", json!({}));
        let other = it.store.root().join("leases/Other.json");
        let broken = other.clone();
        // Reading a folder as a file fails.
        let break_it = move |_: &simulation::Simulation| {
            std::fs::create_dir_all(&broken).unwrap();
        };
        it.world.on_step.replace(Some((steps, Box::new(break_it))));
        let result = it.run(&start(json!({ "developerOptions": true })));
        if it.world.on_step.take().is_some() {
            break;
        }
        std::fs::remove_dir(&other).unwrap();
        if result["code"].is_null() || !it.world.has_emulator() {
            continue;
        }
        named += 1;
        let details = &result["details"];
        assert_eq!(details["avd"], "P", "step {steps}: {result}");
        assert_eq!(details["serial"], "emulator-5554", "step {steps}: {result}");
        assert!(details["log"].is_string(), "step {steps}: {result}");
        assert!(details["lease"].is_null(), "step {steps}: {result}");
    }
    assert!(named > 0);
}

/// The start's own reservation may be over by then, which it cannot know.
#[test]
fn a_start_yields_to_whoever_took_the_avd_meanwhile() {
    for (from, reuse) in [("nothing", false), ("other emulator", true)] {
        for (taken, code) in [
            ("ready lease, adopted", Some("LEASE_HELD")),
            ("stopping reservation, adopted", Some("LEASE_RESERVED")),
            // What a lease that has ended left.
            ("idle", None),
        ] {
            let at = format!("{from}, {taken}");
            let it = without_records(from, json!({}));
            if reuse {
                let mut emulators = it.world.replace("emulators", json!([]));
                emulators[0]["bootedAt"] = (NOW + 20_000).into();
                it.world.replace("emulators", emulators);
            }
            let store = it.store.clone();
            during_the_wait(&it, 10, move |world| {
                assert!(world.has_emulator());
                let mut record = record(taken);
                record["updatedAt"] = LATER.into();
                if !record["stoppingSince"].is_null() {
                    record["stoppingSince"] = LATER.into();
                }
                std::fs::write(store.root().join("leases/P.json"), record.to_string()).unwrap();
            });
            let result = it.run(&start(json!({ "reuse": reuse, "developerOptions": true })));
            assert_eq!(result["code"].as_str(), code, "{at}: {result}");
            let settings = it
                .world
                .events()
                .iter()
                .any(|it| it.starts_with("settings"));
            assert_eq!(settings, code.is_none(), "{at}");
            if code == Some("LEASE_HELD") {
                assert_eq!(it.records()["P.json"]["id"], LEASE);
            }
            if code.is_none() {
                assert_eq!(it.records(), json!({}), "{at}");
            }
        }
    }
}

#[test]
fn two_starts_of_one_lease_start_it_once() {
    let it = situation("ready lease, adopted", "nothing", json!({}));
    let store = it.store.clone();
    during_the_wait(&it, 4, move |world| {
        let request = adbuddy_lease::ordinary::Request {
            avd: "P".into(),
            mode: adbuddy_core::emulator::Mode::Cold,
            headless: false,
            reuse: false,
            lease: Some(LEASE.into()),
            developer_options: false,
            boot_limit: std::time::Duration::from_secs(60),
        };
        let again = someone_else(world, &store, |engine| engine.start_emulator(&request));
        assert_eq!(again.unwrap_err().code(), Code::LeaseNotReady);
    });
    let started = it.run(&start(json!({ "lease": LEASE })));
    assert_eq!(started["ok"]["started"], true, "{started}");
    assert_eq!(it.world.events().len(), 1);
}

#[test]
fn a_start_does_not_take_another_emulator_for_its_own() {
    let it = without_records("other emulator", json!({}));
    let mut emulators = it.world.replace("emulators", json!([]));
    emulators[0]["bootedAt"] = (NOW + 20_000).into();
    it.world.replace("emulators", emulators);
    *it.world.on_sleep.borrow_mut() = Some(Box::new(|world| {
        let mut processes = world.replace("processes", json!([]));
        processes[0]["startSec"] = 1_796_601_000.into();
        world.replace("processes", processes);
    }));
    let failed = it.run(&start(json!({ "reuse": true, "developerOptions": true })));
    assert_eq!(failed["code"], "EMULATOR_START_FAILED", "{failed}");
    assert_eq!(it.world.events(), [""; 0]);
}

#[test]
fn a_canceled_start_leaves_the_emulator_and_names_it() {
    for (seconds, is_reserved) in [(3, true), (12, false)] {
        let it = without_records("nothing", json!({}));
        let cancel = it.cancel.clone();
        *it.world.on_sleep.borrow_mut() = Some(Box::new(move |world| {
            if world.elapsed().as_secs() >= seconds {
                cancel.request();
            }
        }));
        let canceled = it.run(&start(json!({})));
        assert_eq!(canceled["code"], "CANCELED", "{canceled}");
        assert_eq!(canceled["details"]["avd"], "P");
        assert_eq!(canceled["details"]["serial"], "emulator-5554");
        assert!(it.world.has_emulator());
        assert_eq!(it.records() != json!({}), is_reserved, "after {seconds} s");
    }
}

#[test]
fn a_slow_start_leaves_its_emulator_and_no_record() {
    let changes = json!({ "launchPlan": launch_plan(&json!({ "bootedAfter": 900_000 })) });
    let it = without_records("nothing", changes);
    let slow = it.run(&start(json!({})));
    assert_eq!(slow["code"], "EMULATOR_BOOT_TIMEOUT", "{slow}");
    assert_eq!(slow["details"]["serial"], "emulator-5554");
    assert!(slow["details"]["log"].is_string());
    assert!(it.world.has_emulator());
    assert_eq!(it.records(), json!({}));
}

#[test]
fn an_avd_that_is_gone_does_not_start_for_its_lease() {
    for avds in [
        json!([]),
        json!([{ "name": "Q", "path": "/avds/P.avd", "api": 35, "form": "phone", "playStore": false }]),
    ] {
        let it = situation(
            "ready lease, adopted",
            "nothing",
            json!({ "avdList": avds }),
        );
        let refused = it.run(&start(json!({ "lease": LEASE })));
        assert_eq!(refused["code"], "LEASE_WRONG_DEVICE", "{refused}");
        assert_eq!(it.world.events(), [""; 0]);
    }
}

#[test]
fn a_holder_starts_an_emulator_that_ended() {
    let it = situation("ready lease, adopted", "nothing", json!({}));
    let asked = start(json!({ "lease": LEASE, "developerOptions": true }));
    let started = it.run(&asked);
    assert_eq!(started["ok"]["started"], true, "{started}");
    assert_eq!(it.records()["P.json"]["state"], "ready");
    let again = it.run(&asked);
    assert_eq!(again["ok"]["started"], false, "{again}");
    let events = it.world.events();
    assert_eq!(
        events[1..],
        ["settings emulator-5554", "settings emulator-5554"]
    );
}

#[test]
fn stops_by_name_or_serial() {
    for asked in [json!({ "avd": "p" }), json!({ "serial": "emulator-5554" })] {
        let it = situation("idle", "other emulator", json!({}));
        let mut stop = asked.clone();
        stop["name"] = "stop".into();
        let stopped = it.run(&stop);
        let expected = json!({ "avd": "P", "serial": "emulator-5554", "stopped": true });
        assert_eq!(stopped["ok"], expected, "{stopped}");
        assert_eq!(it.records(), json!({}));
        assert!(!it.world.has_emulator());
        assert_eq!(it.run(&stop)["code"], "EMULATOR_NOT_RUNNING");
    }
    let it = situation("ready lease, adopted", "other emulator", json!({}));
    let refused = it.run(&json!({ "name": "stop", "avd": "P" }));
    assert_eq!(refused["code"], "LEASE_HELD");
    assert_eq!(refused["details"]["holder"]["purpose"], "test");
    assert!(it.world.has_emulator());
    let missing = it.run(&json!({ "name": "stop", "avd": "none" }));
    assert_eq!(missing["code"], "EMULATOR_NOT_FOUND");
}

fn create(name: &str, replace: bool) -> Value {
    json!({ "name": "create", "avd": name, "replace": replace })
}

fn delete() -> Value {
    json!({ "name": "delete", "avd": "P" })
}

/// `N` is a name that nothing has.
fn for_a_new_avd(device_name: &str) -> Situation {
    let missing = json!({ "missing": ["/avds/N.ini", "/avds/N.avd"] });
    without_records(device_name, missing)
}

fn avds(it: &Situation) -> Vec<String> {
    let list = it.world.replace("avdList", json!([]));
    it.world.replace("avdList", list.clone());
    let names = list.as_array().unwrap().iter();
    names
        .map(|avd| avd["name"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn whoever_took_the_avd_while_a_new_one_was_made_keeps_it() {
    // Leased, about to run, and running without any record.
    for (taken, code) in [
        (Some("ready lease, adopted"), "LEASE_HELD"),
        (
            Some("fresh booting reservation, seen launch"),
            "LEASE_RESERVED",
        ),
        (None, "EMULATOR_ALREADY_RUNNING"),
    ] {
        let it = without_records("nothing", json!({}));
        let store = it.store.clone();
        it.world.on_build.replace(Some(Box::new(move |world| {
            let other = device("other emulator");
            for part in ["processes", "emulators"] {
                world.replace(part, other[part].clone());
            }
            if let Some(taken) = taken {
                let record = record(taken);
                std::fs::write(store.root().join("leases/P.json"), record.to_string()).unwrap();
            }
        })));
        let result = it.run(&create("P", true));
        let events = it.world.events();
        assert_eq!(result["code"], code, "{result} {events:?} {}", it.records());
        assert_eq!(events, [""; 0], "{code}");
        assert_eq!(
            it.records().as_object().unwrap().len(),
            usize::from(taken.is_some())
        );
    }
}

#[test]
fn a_name_that_was_taken_while_an_avd_was_made_stays_with_the_other() {
    let it = for_a_new_avd("nothing");
    it.world.on_build.replace(Some(Box::new(|world| {
        world.replace("missing", json!([]));
        let mut avds = world.replace("avdList", json!([]));
        avds.as_array_mut()
            .unwrap()
            .push(json!({ "name": "N", "path": "/avds/N.avd", "playStore": false }));
        world.replace("avdList", avds);
    })));
    let result = it.run(&create("N", false));
    assert_eq!(result["code"], "ANDROID_AVD_ALREADY_EXISTS", "{result}");
    assert_eq!(it.world.events(), [""; 0]);
}

#[test]
fn no_avd_changes_during_maintenance() {
    for operation in [create("N", false), create("P", true), delete()] {
        let is_create = operation["name"] == "create";
        let it = for_a_new_avd("nothing");
        it.engine().set_maintenance(true).unwrap();
        it.world
            .on_build
            .replace(Some(Box::new(|_| panic!("made for nothing"))));
        assert_eq!(it.run(&operation)["code"], "LEASE_MAINTENANCE");
        it.engine().set_maintenance(false).unwrap();

        // It can also begin meanwhile.
        if is_create {
            let store = it.store.clone();
            it.world.on_build.replace(Some(Box::new(move |world| {
                let pause = |engine: &Engine| engine.set_maintenance(true);
                someone_else(world, &store, pause).unwrap();
            })));
            assert_eq!(it.run(&operation)["code"], "LEASE_MAINTENANCE");
        }
        assert_eq!(it.world.events(), [""; 0]);
    }
}

#[test]
fn nothing_is_changed_while_something_cannot_be_told() {
    for fault in ["adb", "ps", "avds", "avdFiles", "swap"] {
        for operation in [create("N", false), create("P", true), delete()] {
            let it = for_a_new_avd("nothing");
            it.world.replace("faults", json!([fault]));
            let result = it.run(&operation);
            assert!(result["code"].is_string(), "{fault}, {operation}: {result}");
            assert_eq!(avds(&it), ["P"], "{fault}, {operation}");
            assert_eq!(it.world.events(), [""; 0]);
        }
    }
}

#[test]
fn dying_while_an_avd_is_changed_leaves_no_record() {
    for operation in [create("N", false), create("P", true), delete()] {
        for steps in 0.. {
            let it = for_a_new_avd("nothing");
            it.world.dies_after.set(Some(steps));
            let run = catch_unwind(AssertUnwindSafe(|| it.run(&operation)));
            it.world.dies_after.set(None);
            assert_eq!(it.records(), json!({}), "{operation}, step {steps}");
            assert!(it.world.events().len() <= 1);
            match run {
                Ok(done) => {
                    assert!(done["code"].is_null(), "{operation}: {done}");
                    assert_eq!(it.world.events().len(), 1);
                    break;
                }
                Err(reason) if reason.is::<Died>() => {}
                Err(reason) => std::panic::resume_unwind(reason),
            }
            // Nobody is kept waiting.
            if it.world.events().is_empty() {
                let again = it.run(&operation);
                assert!(
                    again["code"].is_null(),
                    "{operation}, step {steps}: {again}"
                );
            }
        }
    }
}

#[test]
fn a_folder_that_a_record_is_about_stays() {
    // P's files are elsewhere, and its usual folder belongs to a lease on a lost AVD.
    let it = without_records("nothing", json!({}));
    let elsewhere = json!([{ "name": "P", "path": "/elsewhere/P", "playStore": false }]);
    it.world.replace("avdList", elsewhere);
    let mut other = record("ready lease, adopted");
    other["avd"] = "Q".into();
    other["path"] = "/avds/P.avd".into();
    std::fs::write(it.store.root().join("leases/Q.json"), other.to_string()).unwrap();
    for operation in [delete(), create("P", true)] {
        let result = it.run(&operation);
        assert_eq!(result["code"], "LEASE_RESERVED", "{operation}: {result}");
        assert_eq!(result["details"]["avd"], "Q");
        assert_eq!(it.world.events(), [""; 0]);
    }
}

#[test]
fn a_new_avd_does_not_get_the_name_of_a_deleted_one_that_runs() {
    let it = without_records("other emulator", json!({}));
    it.world.replace("avdList", json!([]));
    it.world
        .replace("missing", json!(["/avds/P.ini", "/avds/P.avd"]));
    let result = it.run(&create("P", false));
    assert_eq!(result["code"], "EMULATOR_ALREADY_RUNNING", "{result}");
    assert_eq!(result["details"]["deleted"], true, "{result}");
}

#[test]
fn relative_pointer_uses_the_same_folder_as_core() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    std::fs::create_dir(home.join("Relative")).unwrap();
    std::fs::write(home.join("Demo.ini"), "path=Relative").unwrap();
    std::fs::write(home.join("Relative/config.ini"), "hw.device.name=demo").unwrap();
    let devices = adbuddy_lease::avds::discover(home).unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(
        std::path::Path::new(&devices[0].path),
        adbuddy_core::avds::list_in(home).unwrap()[0].path
    );
}
