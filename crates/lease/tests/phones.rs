//! What others do to a phone while someone waits for it or reads it.
//!
//! `agreement.rs` compares single operations with the older tool.
#![cfg(target_os = "macos")]

#[path = "support/simulation.rs"]
mod simulation;
#[path = "support/situations.rs"]
mod situations;

use std::cell::Cell;
use std::os::unix::fs::PermissionsExt;
use std::rc::Rc;
use std::time::Duration;

use adbuddy_lease::Code;
use adbuddy_lease::engine::Engine;
use adbuddy_lease::phones::Request;
use adbuddy_lease::records::Owner;
use adbuddy_lease::store::Store;
use adbuddy_lease::world::World;
use serde_json::{Value, json};
use simulation::{Simulation, Situation};

const PHONE: &str = "PHONE1";
const WIFI: &str = "10.0.0.5:5555";

fn connected_as(serial: &str) -> Value {
    json!([{ "serial": serial, "hardware": PHONE, "model": "Model", "bootId": "boot" }])
}

fn situation() -> Situation {
    let nothing = json!({ "processes": [], "emulators": [] });
    let world = situations::world(&nothing, json!({ "phones": connected_as(PHONE) }));
    Situation::new(&json!({ "records": {}, "phones": {}, "world": world }))
}

fn acquire(wait: u64) -> Value {
    json!({ "name": "acquirePhone", "phone": PHONE, "waitSeconds": wait })
}

fn on(name: &str, lease: &str) -> Value {
    json!({ "name": name, "lease": lease })
}

#[track_caller]
fn lease(it: &Situation) -> String {
    let acquired = it.run(&acquire(0));
    acquired["ok"]["lease"].as_str().unwrap().to_owned()
}

/// Something that someone else does to the leases.
type Act = Rc<dyn Fn(&Engine)>;

fn release(lease: &str) -> Act {
    let lease = lease.to_owned();
    Rc::new(move |engine| drop(engine.release_phone(&lease).unwrap()))
}

fn hold() -> Act {
    Rc::new(|engine| drop(engine.hold_phone(PHONE, None).unwrap()))
}

fn take() -> Act {
    Rc::new(|engine| {
        let request = Request {
            phone: PHONE.into(),
            purpose: "faster".into(),
            owner: Owner::default(),
            time: Duration::from_secs(600),
            wait: Duration::ZERO,
            reclaim: false,
        };
        drop(engine.acquire_phone(&request).unwrap());
    })
}

/// Does it once, `at` that many seconds, or when phones were read that many times.
fn once(
    it: &Situation,
    act: Act,
    is_due: impl Fn(&Simulation) -> bool + 'static,
) -> impl Fn(&Simulation) + 'static {
    let store = it.store.clone();
    let done = Cell::new(false);
    move |world| {
        if !done.get() && is_due(world) {
            done.set(true);
            act(&Engine {
                world,
                store: store.clone(),
                cancel: None,
            });
        }
    }
}

fn during_the_wait(it: &Situation, at: u64, act: Act) {
    let act = once(it, act, move |world| world.elapsed().as_secs() >= at);
    it.world.on_sleep.replace(Some(Box::new(act)));
}

fn after_reading(it: &Situation, times: u32, act: Act) {
    let reads = Cell::new(0);
    let act = once(it, act, move |_| {
        reads.set(reads.get() + 1);
        reads.get() == times
    });
    it.world.on_read.replace(Some(Box::new(act)));
}

#[test]
fn waiting_leaves_a_phone_alone_until_it_is_free() {
    let it = situation();
    let first = lease(&it);
    let reads = it.world.events().len();
    during_the_wait(&it, 12, release(&first));
    let acquired = it.run(&acquire(60));
    assert_ne!(acquired["ok"]["lease"], first.as_str(), "{acquired}");
    assert!(acquired["ok"]["lease"].is_string());
    assert_eq!(it.world.elapsed().as_secs(), 20);
    // Once to find it, and once when it was free.
    assert_eq!(it.world.events().len(), reads + 2);
}

#[test]
fn waiting_ends_with_its_time_or_once_the_owner_wants_the_phone() {
    let it = situation();
    let first = lease(&it);
    let refused = it.run(&acquire(15));
    assert_eq!(refused["code"], "LEASE_HELD");
    assert_eq!(refused["details"]["holder"]["lease"], first.as_str());
    assert_eq!(it.world.elapsed().as_secs(), 15);

    let it = situation();
    lease(&it);
    during_the_wait(&it, 5, hold());
    assert_eq!(it.run(&acquire(600))["code"], "PHONE_ON_HOLD");
    assert_eq!(it.world.elapsed().as_secs(), 10);
}

#[test]
fn waits_for_a_phone_that_reconnects_under_another_name() {
    let it = situation();
    let first = lease(&it);
    let store = it.store.clone();
    it.world.on_sleep.replace(Some(Box::new(move |world| {
        let seconds = world.elapsed().as_secs();
        if seconds == 10 {
            let engine = Engine {
                world,
                store: store.clone(),
                cancel: None,
            };
            let _ = engine.release_phone(&first);
            world.replace("phones", json!([]));
        } else if seconds == 30 {
            world.replace("phones", connected_as(WIFI));
        }
    })));
    let acquired = it.run(&acquire(60));
    assert_eq!(acquired["ok"]["phone"], PHONE, "{acquired}");
    assert_eq!(acquired["ok"]["serial"], WIFI);
}

#[test]
fn canceling_a_wait_changes_nothing() {
    let it = situation();
    lease(&it);
    let before = it.phone_records();
    let cancel = it.cancel.clone();
    during_the_wait(&it, 5, Rc::new(move |_| cancel.request()));
    assert_eq!(it.run(&acquire(60))["code"], "CANCELED");
    assert_eq!(it.phone_records(), before);
}

/// Both saw a free phone. The lock decides.
#[test]
fn one_of_two_callers_gets_a_phone() {
    let it = situation();
    after_reading(&it, 2, take());
    let refused = it.run(&acquire(0));
    assert_eq!(refused["code"], "LEASE_HELD", "{refused}");
    assert_eq!(refused["details"]["holder"]["purpose"], "faster");
    let records = it.phone_records();
    assert_eq!(records["PHONE1.json"]["purpose"], "faster");

    let it = situation();
    after_reading(&it, 2, hold());
    assert_eq!(it.run(&acquire(0))["code"], "PHONE_ON_HOLD");
    assert_eq!(it.phone_records()["PHONE1.json"]["kind"], "hold");
}

#[test]
fn a_permit_is_for_the_leased_phone_and_its_connection() {
    let it = situation();
    let lease = lease(&it);
    let others = |leased_as: &str| {
        let phone = |serial: &str, hardware: &str| json!({ "serial": serial, "hardware": hardware, "model": "Model", "bootId": hardware });
        let mut silent = phone("PHONE2", "PHONE2");
        silent["silent"] = true.into();
        let mut emulator = phone("10.0.0.6:5555", "EMULATOR");
        emulator["qemu"] = "1".into();
        let leased = phone(leased_as, PHONE);
        it.world.replace(
            "phones",
            json!([silent, phone("PHONE3", "PHONE3"), leased, emulator]),
        );
    };
    let permit = |device: Option<&str>| {
        let permit = it.engine().permit(&lease, device);
        permit.map(|it| (it.serial, it.transport, it.is_phone))
    };
    let refused = |device: &str| permit(Some(device)).unwrap_err().code();
    let before = it.phone_records();

    others(PHONE);
    let asked = it.world.events().len();
    for device in [None, Some(PHONE)] {
        assert_eq!(permit(device).unwrap(), (PHONE.into(), 102, true));
    }
    // Not the one that is silent.
    assert_eq!(it.world.events()[asked..], ["read PHONE1", "read PHONE1"]);
    assert_eq!(refused("PHONE3"), Code::LeaseWrongDevice);
    assert_eq!(refused("10.0.0.6:5555"), Code::LeaseWrongDevice);
    // Also if nothing answers there: the leased phone is connected.
    for device in ["PHONE2", WIFI, "emulator-5554"] {
        assert_eq!(refused(device), Code::LeaseWrongDevice);
    }

    // Without its cable it has to be looked for.
    others(WIFI);
    for device in [None, Some(WIFI)] {
        assert_eq!(permit(device).unwrap(), (WIFI.into(), 102, true));
    }
    assert_eq!(refused(PHONE), Code::LeaseWrongDevice);
    it.world.replace("phones", json!([]));
    assert_eq!(refused(PHONE), Code::PhoneNotConnected);
    assert_eq!(it.phone_records(), before);
}

#[test]
fn a_check_does_not_outlive_its_lease() {
    for (act, code) in [(None, "LEASE_NOT_FOUND"), (Some(hold()), "PHONE_ON_HOLD")] {
        let it = situation();
        let lease = lease(&it);
        let act = act.unwrap_or_else(|| release(&lease));
        after_reading(&it, 1, act.clone());
        assert_eq!(it.run(&on("checkPhone", &lease))["code"], code);

        let it = situation();
        let lease = self::lease(&it);
        after_reading(&it, 1, act);
        let permit = it.engine().permit(&lease, None);
        let refused = serde_json::to_value(permit.unwrap_err().code()).unwrap();
        assert_eq!(refused, code);
    }
}

#[test]
fn gives_a_phone_time_to_restart() {
    let absent = || {
        let it = situation();
        let lease = lease(&it);
        it.world.replace("phones", json!([]));
        (it, lease)
    };
    let connect = |it: &Situation, serial: &'static str| {
        it.world.on_sleep.replace(Some(Box::new(move |world| {
            if world.elapsed().as_secs() >= 60 {
                world.replace("phones", connected_as(serial));
            }
        })));
    };
    for serial in [PHONE, WIFI] {
        let (it, lease) = absent();
        connect(&it, serial);
        let permit = it.engine().permit_when_back(&lease, None).unwrap();
        assert_eq!(permit.serial, serial);
        assert!((60..=70).contains(&it.world.elapsed().as_secs()));
    }
    let code = |it: &Situation, lease: &str, device| {
        let permit = it.engine().permit_when_back(lease, device);
        (permit.unwrap_err().code(), it.world.elapsed().as_secs())
    };
    let (it, lease) = absent();
    assert_eq!(code(&it, &lease, None), (Code::PhoneNotConnected, 120));
    // One that is listed but too slow to answer is asked again.
    let (it, lease) = absent();
    let mut slow = connected_as(WIFI);
    slow[0]["silent"] = true.into();
    it.world.replace("phones", slow);
    connect(&it, WIFI);
    let permit = it.engine().permit_when_back(&lease, None).unwrap();
    assert_eq!(permit.serial, WIFI);
    // Whoever ends the lease ends the wait.
    let (it, lease) = absent();
    during_the_wait(&it, 20, release(&lease));
    let (ended, after) = code(&it, &lease, None);
    assert_eq!(ended, Code::LeaseNotFound);
    assert!(after <= 30, "{after}");

    let it = situation();
    let lease = self::lease(&it);
    let wrong = code(&it, &lease, Some("emulator-5554"));
    assert_eq!(wrong, (Code::LeaseWrongDevice, 0));
}

#[test]
fn a_lease_that_may_be_on_record_is_named() {
    let mut it = situation();
    let root = it.store.root().to_owned();
    it.store = Store::new(&root);
    let phones = root.join("phones");
    let set_mode = move |mode| {
        std::fs::set_permissions(&phones, PermissionsExt::from_mode(mode)).unwrap();
    };
    let block = set_mode.clone();
    // A write can fail once the file is there, which nobody can tell from this.
    it.world
        .on_id
        .replace(Some(Box::new(move |_| block(0o300))));
    let failed = it.run(&acquire(0));
    set_mode(0o700);
    assert_eq!(failed["code"], "LEASE_STORE_ERROR", "{failed}");
    assert_eq!(failed["details"]["lease"], "00000001");
    assert_eq!(failed["details"]["phone"], PHONE);
}

#[test]
fn whoever_lost_a_phone_to_a_hold_is_told_so_whatever_they_do() {
    let it = situation();
    let lease = lease(&it);
    hold()(&it.engine());
    for operation in [
        on("checkPhone", &lease),
        on("releasePhone", &lease),
        on("renewPhone", &lease),
        on("check", &lease),
        on("release", &lease),
        on("renew", &lease),
        on("restart", &lease),
    ] {
        let refused = it.run(&operation);
        assert_eq!(refused["code"], "PHONE_ON_HOLD", "{operation}: {refused}");
    }
}
