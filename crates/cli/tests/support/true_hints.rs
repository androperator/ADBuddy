//! Does what every hint says, after the engine has failed for real.
//!
//! The engine runs on a simulated Mac. Whatever a hint tells holders to do about their own
//! lease has to work, and what it says about the lease has to be so. The made-up errors in
//! the other tests of hints have to be of kinds that occur here.

#[path = "../../../lease/tests/support/simulation.rs"]
mod simulation;
#[path = "../../../lease/tests/support/situations.rs"]
mod situations;

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Duration;

use adbuddy_core::process::Cancel;
use adbuddy_core::{Code, Error};
use adbuddy_lease::world::World;
use serde_json::{Value, json};
use simulation::{Simulation, Situation};
use situations::*;

use super::{for_error, tests};

const BROKEN: &str = "leases/Other.json";
const PHONE: &str = "PHONE1";
/// How many threads split the longest parts.
const SHARES: usize = 4;
const FIVE_MINUTES: i64 = 5 * 60 * 1000 + 1000;

/// What hints decide by.
const DECISIVE: [&str; 15] = [
    "avd",
    "excluded",
    "exited",
    "holder",
    "lease",
    "leaseKept",
    "log",
    "phone",
    "phones",
    "port",
    "reclaiming",
    "records",
    "recover",
    "retryable",
    "state",
];

/// The code, and what the details have that hints decide by.
fn kind_of(error: &Error) -> String {
    let mut kind = format!("{:?}", error.code);
    for name in DECISIVE {
        match error.details.get(name) {
            None | Some(Value::Null | Value::Bool(false)) if name != "leaseKept" => {}
            None => {}
            Some(value) if value.is_boolean() || name == "state" => {
                kind += &format!(" {name}={value}");
            }
            Some(_) => kind += &format!(" {name}"),
        }
    }
    kind
}

fn error_of(result: &Value) -> Option<Error> {
    let code = result["code"].as_str()?;
    let mut error = Error::new(code_of(code), "It failed.");
    error.details = result["details"].as_object().unwrap().clone();
    Some(error)
}

/// IDs of the leases on record, and those that boot, stop, or have failed.
fn leases(it: &Situation) -> BTreeSet<String> {
    // Where a test broke the folder.
    let _ = std::fs::remove_dir(it.store.root().join(BROKEN));
    let (avds, phones) = (it.records(), it.phone_records());
    let records = [avds, phones];
    let records = records
        .iter()
        .flat_map(|it| it.as_object().unwrap().values());
    let leases = records.filter(|record| record["kind"] == "lease" || record["kind"] == "phone");
    leases
        .map(|record| record["id"].as_str().unwrap().to_owned())
        .collect()
}

/// The commands of a hint that are about the caller's own lease.
fn own_commands(hint: &str, lease: &str, is_phone: bool) -> Vec<Value> {
    let commands = hint.split('`').skip(1).step_by(2);
    let own = commands.filter_map(|command| {
        let words: Vec<_> = command.split(' ').collect();
        let after = |option: &str| {
            let at = words.iter().position(|word| *word == option)?;
            words.get(at + 1).copied()
        };
        let ["adbuddy", "lease", name, ..] = words[..] else {
            return None;
        };
        if name == "recover" {
            return Some(json!({ "name": name, "avd": after("--avd")? }));
        }
        if after("--lease") != Some(lease) {
            return None;
        }
        let name = if is_phone {
            format!("{name}Phone")
        } else {
            name.into()
        };
        let stop = words.contains(&"--stop");
        Some(json!({ "name": name, "lease": lease, "stop": stop }))
    });
    own.collect()
}

#[derive(Default)]
struct Findings {
    kinds: BTreeSet<String>,
    /// Kind of error and command, and one situation where it did not work.
    refused: BTreeMap<(String, String), String>,
    worked: BTreeSet<(String, String)>,
    /// Kind of error, and one situation where its whole hint did not help.
    useless: BTreeMap<String, String>,
}

/// Whatever was wrong is over.
fn heal(it: &mut Situation) {
    let _ = std::fs::remove_dir(it.store.root().join(BROKEN));
    it.world.replace("faults", json!([]));
    it.world.replace("launchPlan", launch_plan(&json!({})));
    it.world.on_step.take();
    it.world.on_sleep.take();
    it.cancel = Cancel::new().unwrap().into();
}

/// Runs a command as a hint has it, which may say to wait before it is run again.
fn follow(it: &Situation, hint: &str, command: &Value) -> Value {
    let mut done = it.run(command);
    if !done["code"].is_null() && hint.contains("try again in a minute") {
        it.world.sleep(Duration::from_secs(60));
        done = it.run(command);
    }
    let next = error_of(&done).and_then(|error| for_error(&error));
    let is_later = [Some(hint), next.as_deref()]
        .into_iter()
        .flatten()
        .any(|hint| hint.contains("five minutes"));
    if done["code"].is_null() || command["name"] != "recover" || !is_later {
        return done;
    }
    it.world.wall.set(it.world.wall.get() + FIVE_MINUTES);
    it.run(command)
}

impl Findings {
    fn add(&mut self, other: Self) {
        self.kinds.extend(other.kinds);
        self.useless.extend(other.useless);
        self.worked.extend(other.worked);
        self.refused.extend(other.refused);
        self.refused.retain(|key, _| !self.worked.contains(key));
    }

    /// Fails in a situation, and holds the hint against it.
    fn check(&mut self, name: &str, make: &dyn Fn() -> Situation, operation: &Value) {
        let mut it = make();
        let before = leases(&it);
        let had_emulator = it.world.has_emulator();
        let result = it.run(operation);
        let Some(error) = error_of(&result) else {
            return;
        };
        let after = leases(&it);
        let kind = kind_of(&error);
        self.kinds.insert(kind.clone());
        let hint = for_error(&error).unwrap_or_default();
        let at = format!("{name} | {operation}\n{result}\nhint: {hint}\nleases: {after:?}");
        let is_acquire = operation["name"].as_str().unwrap().starts_with("acquire");
        let own = operation["lease"].as_str();
        let named = error.details.get("lease").and_then(Value::as_str);
        let is_kept = named.is_some_and(|lease| after.contains(lease));

        for new in after.difference(&before) {
            assert!(is_acquire && hint.contains(new), "a lease is lost: {at}");
        }
        for old in &before {
            assert!(own == Some(old) || !hint.contains(old), "not theirs: {at}");
        }
        if hint.contains("ou still hold") {
            assert!(is_kept, "they hold no lease: {at}");
        }
        if error.details.get("leaseKept") == Some(&json!(true)) {
            assert!(hint.contains("ou still hold"), "they hold one: {at}");
        }
        if hint.contains("No lease was") {
            assert!(is_acquire && after.is_subset(&before), "they do: {at}");
        }
        if hint.contains("This lease has ended") {
            assert!(named.is_some() && !is_kept, "it has not: {at}");
        }
        if hint.contains("the device this lease holds") {
            let other = &error.details["avd"];
            let is_other = operation["name"] == "start" && *other != operation["avd"];
            assert!(
                is_other || !operation["serial"].is_null(),
                "it holds none: {at}"
            );
        }
        assert!(!hint.contains("--avd NAME"), "which AVD? {at}");
        // Whoever is refused by someone else's lease may have one of their own.
        if hint.contains("--lease ID") {
            assert_eq!(error.code, Code::LeaseHeld, "which lease? {at}");
        }

        // Only a start that ran the emulator has its log.
        let is_theirs = error.details.contains_key("log") && !error.details.contains_key("holder");
        if operation["name"] == "start" && !is_theirs {
            assert!(!hint.contains("emulator stop"), "whose emulator? {at}");
        }
        if operation["name"] == "start" && own.is_some() {
            let is_new = it.world.has_emulator() && !had_emulator;
            assert!(named.is_some() || !is_new, "whose emulator? {at}");
        }
        let is_ordinary = operation["name"] == "start" && own.is_none();
        if is_ordinary && it.world.has_emulator() && !had_emulator {
            let ways = [
                ("emulator stop P", json!({ "name": "stop", "avd": "P" })),
                ("recover --avd P", json!({ "name": "recover", "avd": "P" })),
                ("start P --reuse", operations()[13].clone()),
            ];
            heal(&mut it);
            let mut refused = Vec::new();
            let mut hints = vec![hint.clone()];
            let mut helps = false;
            // One of its commands helps, or one that the next error names.
            while let Some(hint) = hints.pop()
                && !helps
            {
                for (_, way) in ways.iter().filter(|(way, _)| hint.contains(way)) {
                    let done = follow(&it, &hint, way);
                    helps |= done["code"].is_null();
                    if let Some(next) = error_of(&done).filter(|_| refused.len() < 3) {
                        hints.push(for_error(&next).unwrap_or_default());
                    }
                    refused.push(done.to_string());
                }
            }
            // One that was told to stop may take its time.
            it.world.sleep(Duration::from_secs(60));
            helps |= !it.world.has_emulator();
            assert!(helps, "what about the one it started? {refused:#?}\n{at}");
        }

        let Some(lease) = named else {
            return;
        };
        let is_phone = error.details.contains_key("phone");
        let commands = own_commands(&hint, lease, is_phone);
        for (index, command) in commands.iter().enumerate() {
            let key = (
                kind.clone(),
                format!("{} {}", command["name"], command["stop"]),
            );
            if self.worked.contains(&key) {
                continue;
            }
            // Some follow the one before, and others are for when it is refused.
            let try_after = |earlier: &[Value]| {
                let mut again = make();
                again.run(operation);
                heal(&mut again);
                // One that does not answer may only be rebooting.
                let mut emulators = again.world.replace("emulators", json!([]));
                for emulator in emulators.as_array_mut().unwrap() {
                    emulator["guestHangs"] = false.into();
                }
                again.world.replace("emulators", emulators);
                for command in earlier {
                    follow(&again, &hint, command);
                }
                follow(&again, &hint, command)
            };
            let done = [&[], &commands[..index]].map(try_after);
            if done.iter().any(|done| done["code"].is_null()) {
                self.refused.remove(&key);
                self.worked.insert(key);
            } else {
                self.refused.insert(key, format!("{done:?}\n{at}"));
            }
        }
        if !commands.is_empty() {
            heal(&mut it);
            let mut walk = Vec::new();
            let ends_well = ends_well(&it, &error, &hint, &mut walk);
            let gives_up =
                |hint: &str| hint.contains("to the user") || hint.contains("its owner must accept");
            let gives_up = gives_up(&hint) || walk.iter().any(|step| gives_up(step));
            let is_fine = ends_well || (gives_up && is_stuck(make, operation, lease));
            if !is_fine {
                let example = format!("{walk:#?}\n{at}");
                self.useless.entry(kind).or_insert(example);
            }
        }
    }
}

/// Whether there is nothing that holders could do about their lease, so a person has to.
fn is_stuck(make: &dyn Fn() -> Situation, operation: &Value, lease: &str) -> bool {
    let ways = [
        json!({ "name": "restart", "lease": lease }),
        json!({ "name": "release", "lease": lease, "stop": true }),
        json!({ "name": "recover", "avd": "P" }),
        json!({ "name": "checkPhone", "lease": lease }),
    ];
    !ways.iter().any(|way| {
        let mut it = make();
        it.run(operation);
        heal(&mut it);
        it.world.wall.set(FIVE_MINUTES);
        it.run(way)["code"].is_null()
    })
}

/// Does what the hint says, one command after the other. Is the lease usable or gone then?
fn ends_well(it: &Situation, error: &Error, hint: &str, walk: &mut Vec<String>) -> bool {
    // While adb cannot answer for a device, nobody should do more than report it.
    if error.code == Code::AdbQueryFailed {
        return hint.contains("report the message to the user");
    }
    // What clears these can stop an emulator that somebody uses.
    if error.code == Code::LeaseConflictingRecords {
        return hint.contains("only after") && hint.contains("the user confirm");
    }
    let Some(lease) = error.details.get("lease").and_then(Value::as_str) else {
        // It names the ADB server that the lease needs, and this Mac runs another.
        return error.code == Code::LeaseEndpointMismatch;
    };
    let is_phone = error.details.contains_key("phone");
    let mut last = None;
    for command in own_commands(hint, lease, is_phone) {
        let done = follow(it, hint, &command);
        walk.push(format!("{command} -> {done}"));
        let name = command["name"].as_str().unwrap();
        let is_ready = done["code"].is_null() && ["check", "checkPhone", "restart"].contains(&name);
        if is_ready || !leases(it).contains(lease) {
            return true;
        }
        last = error_of(&done).or(last);
    }
    // The details of these say all that is left, so the hint has to be enough.
    let is_known = match error.code {
        Code::EmulatorBootTimeout | Code::LeaseNotGone => true,
        Code::EmulatorStartFailed => error.details.contains_key("exited"),
        _ => false,
    };
    let Some(next) = last.filter(|next| !is_known && next.code != error.code) else {
        return false;
    };
    let hint = for_error(&next).unwrap_or_default();
    walk.push(format!("{}: {hint}", kind_of(&next)));
    ends_well(it, &next, &hint, walk)
}

fn code_of(name: &str) -> Code {
    use Code::*;
    let codes = [
        AdbQueryFailed,
        AndroidAvdAlreadyExists,
        AvdFolderShared,
        Canceled,
        EmulatorBootTimeout,
        EmulatorStartFailed,
        EmulatorAlreadyRunning,
        EmulatorNotFound,
        EmulatorNotRunning,
        EmulatorSetupFailed,
        EmulatorStopFailed,
        EmulatorUnknownAvd,
        LeaseBootUnconfirmed,
        LeaseConflictingRecords,
        LeaseCorruptRecord,
        LeaseEndpointMismatch,
        LeaseExpired,
        LeaseHeld,
        LeaseLockTimeout,
        LeaseMaintenance,
        LeaseMarkerFailed,
        LeaseMarkerMismatch,
        LeaseNoMatchingAvd,
        LeaseNoneAvailable,
        LeaseNotFound,
        LeaseNotGone,
        LeaseNotReady,
        LeasePortBusy,
        LeaseRebooted,
        LeaseReserved,
        LeaseRunningUnleased,
        LeaseStoreError,
        LeaseWrongDevice,
        PhoneNotConnected,
        PhoneOnHold,
        PhoneUnidentified,
        UnsupportedDevice,
    ];
    let found = codes.into_iter().find(|code| json!(code) == name);
    found.unwrap_or_else(|| panic!("{name} is not in this list"))
}

fn operations() -> Vec<Value> {
    vec![
        json!({ "name": "acquire", "avd": "P" }),
        json!({ "name": "acquire", "avd": "P", "takeRunning": true, "reclaim": true }),
        json!({ "name": "acquire", "avd": "P", "reclaim": true }),
        json!({ "name": "acquire" }),
        json!({ "name": "acquire", "api": 21 }),
        json!({ "name": "acquire", "avd": "P", "port": 5554 }),
        json!({ "name": "restart", "lease": LEASE }),
        json!({ "name": "check", "lease": LEASE }),
        json!({ "name": "renew", "lease": LEASE }),
        json!({ "name": "release", "lease": LEASE, "stop": false }),
        json!({ "name": "release", "lease": LEASE, "stop": true }),
        json!({ "name": "recover", "avd": "P" }),
        json!({ "name": "start", "avd": "P" }),
        json!({ "name": "start", "avd": "P", "reuse": true, "developerOptions": true }),
        json!({ "name": "start", "avd": "P", "lease": LEASE }),
        json!({ "name": "stop", "avd": "P" }),
        json!({ "name": "start", "avd": "P", "lease": LEASE, "developerOptions": true }),
        json!({ "name": "create", "avd": "P" }),
        json!({ "name": "create", "avd": "P", "replace": true }),
        json!({ "name": "delete", "avd": "P" }),
    ]
}

fn found(all: Vec<(String, Value)>, name: &str) -> Value {
    let found = all.into_iter().find(|(it, _)| it == name);
    found.unwrap_or_else(|| panic!("{name}")).1
}

/// Picks the same situations whatever others there are.
fn hash(text: &str) -> usize {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash: u64, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    (hash >> 16) as usize
}

/// Everything on record, beside every emulator, with something broken.
fn any_situation(findings: &mut Findings, share: usize) {
    let faults = [
        "",
        "adb",
        "ps",
        "listeners",
        "hostBoot",
        "avds",
        "programs",
        "writeMarker",
        "clearMarker",
        "settings",
    ];
    let single = records().into_iter();
    let single = single.map(|(name, record)| (name, json!({ "P": record })));
    let mut all: Vec<_> = single.chain(crowds()).collect();
    all.push(("no record at all".into(), json!({})));
    for (record_name, records) in &all {
        for (device_name, device) in devices() {
            for fault in faults {
                for operation in operations() {
                    let name = format!("{record_name} | {device_name} | {fault}");
                    // All of them take many minutes.
                    if hash(&format!("{name} {operation}")) % (101 * SHARES) != 101 * share {
                        continue;
                    }
                    let faults: Vec<_> = [fault].into_iter().filter(|it| !it.is_empty()).collect();
                    let scenario = json!({
                        "records": records, "world": world(&device, json!({ "faults": faults })),
                    });
                    findings.check(&name, &|| Situation::new(&scenario), &operation);
                }
            }
        }
    }
}

type Act = fn(&Situation, u32) -> Box<dyn Fn(&Simulation)>;

/// Launches that go wrong in every way, and are interrupted at every step.
fn any_launch(findings: &mut Findings, share: usize) {
    let ready = found(records(), "ready lease, adopted");
    let idle = found(records(), "idle");
    let plans = [
        json!({}),
        json!({ "listedAfter": 900_000, "bootedAfter": 900_000 }),
        json!({ "bootedAfter": 900_000 }),
        json!({ "bootedAfter": 900_000, "lingers": 60_000 }),
        json!({ "exitsAfter": 2_000 }),
        json!({ "exitsAfter": 2_000, "leaves": true }),
        json!({ "exitsAfter": 9_000 }),
        json!({ "exitsAfter": 9_000, "leaves": true }),
        json!({ "restartsAs": boot(2) }),
        json!({ "restartsAs": boot(2), "lingers": 60_000 }),
        json!({ "execFails": true }),
        json!({ "refused": true }),
        json!({ "settings": "fail" }),
    ];
    let cancel: Act = |it, _| {
        let cancel = it.cancel.clone();
        Box::new(move |_| cancel.request())
    };
    let break_folder: Act = |it, _| {
        let broken = it.store.root().join(BROKEN);
        // Reading a folder as a file fails.
        Box::new(move |_| std::fs::create_dir_all(&broken).unwrap())
    };
    let starts = [
        ("nothing", json!({}), &operations()[0]),
        ("other emulator", json!({ "P": idle }), &operations()[0]),
        ("nothing", json!({ "P": ready }), &operations()[6]),
        ("nothing", json!({}), &operations()[13]),
        ("other emulator", json!({}), &operations()[13]),
        ("nothing", json!({ "P": ready }), &operations()[16]),
        ("other emulator", json!({ "P": ready }), &operations()[16]),
    ];
    for plan in plans.iter().skip(share).step_by(SHARES) {
        for (from, records, operation) in &starts {
            // An exit is certain only if the program is known to stay in its group.
            for is_known in [true, false] {
                let mut changes = json!({ "launchPlan": launch_plan(plan) });
                if plan["settings"] == "fail" {
                    changes = json!({ "faults": ["settings"] });
                }
                if !is_known {
                    changes["hashes"] = json!({});
                }
                let scenario = json!({
                    "records": records, "world": world(&found(devices(), from), changes),
                });
                let make = || Situation::new(&scenario);
                let name = format!("{plan} | {from} | known: {is_known}");
                findings.check(&name, &make, operation);
                if !is_known {
                    continue;
                }
                let stride = if *plan == json!({}) { 3 } else { 23 };
                for (what, act) in [("canceled", cancel), ("broken", break_folder)] {
                    for step in (0..).step_by(stride) {
                        let has_happened = Rc::new(Cell::new(false));
                        let make = || {
                            let it = make();
                            let act = act(&it, step);
                            let happened = has_happened.clone();
                            let act = move |world: &Simulation| {
                                happened.set(true);
                                act(world);
                            };
                            it.world.on_step.replace(Some((step, Box::new(act))));
                            it
                        };
                        findings.check(&format!("{name} | {what} at {step}"), &make, operation);
                        // It ended before that step.
                        if !has_happened.get() {
                            break;
                        }
                    }
                }
            }
        }
    }
}

/// Others who act on the lease during its boot, by its ID or for its AVD.
fn others_meanwhile(findings: &mut Findings) {
    let ready = found(records(), "ready lease, adopted");
    let acts = [
        json!({ "name": "release", "stop": true }),
        json!({ "name": "release", "stop": false }),
        json!({ "name": "restart" }),
        json!({ "name": "recover", "avd": "P" }),
    ];
    for (records, operation) in [
        (json!({}), &operations()[0]),
        (json!({ "P": ready }), &operations()[6]),
    ] {
        for plan in [json!({}), json!({ "lingers": 60_000 })] {
            for act in &acts {
                for at in [2, 8, 15] {
                    let changes = json!({ "launchPlan": launch_plan(&plan) });
                    let scenario = json!({
                        "records": records, "world": world(&found(devices(), "nothing"), changes),
                    });
                    let make = || {
                        let it = Situation::new(&scenario);
                        let store = it.store.clone();
                        let act = act.clone();
                        let done = Cell::new(false);
                        it.world.on_sleep.replace(Some(Box::new(move |world| {
                            let is_time = world.elapsed() >= Duration::from_secs(at);
                            // Nobody else gets the lock while someone waits with it.
                            if is_time && !world.is_locked() && !done.replace(true) {
                                interfere(world, &store, &act);
                            }
                        })));
                        it
                    };
                    let name = format!("{plan} | {act} after {at} s");
                    findings.check(&name, &make, operation);
                }
            }
        }
    }
}

fn interfere(world: &Simulation, store: &adbuddy_lease::store::Store, act: &Value) {
    let engine = adbuddy_lease::engine::Engine {
        world,
        store: store.clone(),
        cancel: None,
    };
    let valid = store.read().unwrap().valid;
    let Some(stored) = valid.first() else {
        return;
    };
    let lease = stored.record.id.clone();
    match act["name"].as_str().unwrap() {
        "release" => drop(engine.release(&lease, act["stop"] == true)),
        "restart" => {
            drop(engine.restart(&lease, &Default::default()));
        }
        _ => drop(engine.recover("P")),
    }
}

/// An emulator that adb does not list yet, or no longer.
fn in_between(findings: &mut Findings) {
    let device = found(devices(), "only the launcher");
    let scenario = json!({ "records": {}, "world": world(&device, json!({})) });
    for operation in operations() {
        findings.check("in between", &|| Situation::new(&scenario), &operation);
    }
}

fn ports(findings: &mut Findings) {
    let mut pinned = found(records(), "ready lease, adopted");
    pinned["pinned"] = true.into();
    let all: Vec<u16> = (5554..=5585).collect();
    for busy in [json!([5554]), json!(all)] {
        for (records, operation) in [
            (json!({}), &operations()[0]),
            (json!({}), &operations()[5]),
            (json!({ "P": pinned }), &operations()[6]),
        ] {
            let changes = json!({ "busyPorts": busy });
            let scenario = json!({
                "records": records, "world": world(&found(devices(), "nothing"), changes),
            });
            let name = format!("{busy} in use");
            findings.check(&name, &|| Situation::new(&scenario), operation);
        }
    }
}

fn phones(findings: &mut Findings) {
    let lease = |id: &str, expires: &str| {
        json!({ PHONE: {
            "schema": 2, "kind": "phone", "id": id, "phone": PHONE, "model": "Model",
            "owner": { "label": null, "worktree": "/work", "host": "test-mac" },
            "purpose": "a test", "acquiredAt": AT, "expiresAt": expires,
        } })
    };
    let hold = json!({ PHONE: {
        "schema": 2, "kind": "hold", "phone": PHONE, "model": null, "note": null,
        "createdAt": AT, "endedLease": LEASE,
    } });
    let usb = json!({ "serial": PHONE, "hardware": PHONE, "model": "M", "bootId": "b" });
    let with = |name: &str, value: Value| {
        let mut phone = usb.clone();
        phone[name] = value;
        phone
    };
    let connections = [
        json!([]),
        json!([usb]),
        json!([with("state", json!("unauthorized"))]),
        json!([with("silent", json!(true))]),
        json!([with("hardware", json!(""))]),
        json!([with("hardware", json!("PHONE2"))]),
        json!([with("hardware", json!("PHONE2")), { "serial": "W", "hardware": PHONE, "model": "M", "bootId": "o" }]),
        json!([usb, { "serial": "W", "hardware": PHONE, "model": "M", "bootId": "other" }]),
    ];
    let nothing = found(devices(), "nothing");
    for records in [
        json!({}),
        lease(LEASE, LATER),
        lease(LEASE, RECENT),
        lease("00cc00cc", LATER),
        hold,
    ] {
        for connected in &connections {
            for fault in ["", "adb"] {
                for operation in [
                    json!({ "name": "acquirePhone", "phone": PHONE }),
                    json!({ "name": "acquirePhone", "phone": PHONE, "reclaim": true }),
                    json!({ "name": "checkPhone", "lease": LEASE }),
                    json!({ "name": "checkPhone", "lease": LEASE, "serial": "W" }),
                    json!({ "name": "renewPhone", "lease": LEASE }),
                    json!({ "name": "releasePhone", "lease": LEASE }),
                    json!({ "name": "release", "lease": LEASE, "stop": true }),
                    json!({ "name": "restart", "lease": LEASE }),
                ] {
                    let faults: Vec<_> = [fault].into_iter().filter(|it| !it.is_empty()).collect();
                    let changes = json!({ "phones": connected, "faults": faults });
                    let scenario = json!({
                        "records": {}, "phones": records, "world": world(&nothing, changes),
                    });
                    let name = format!("{records} | {connected} | {fault}");
                    findings.check(&name, &|| Situation::new(&scenario), &operation);
                }
            }
        }
    }
}

#[test]
fn a_hint_is_true_and_helps() {
    type Part = Box<dyn Fn(&mut Findings) + Send>;
    let mut parts: Vec<Part> = vec![
        Box::new(others_meanwhile),
        Box::new(in_between),
        Box::new(ports),
        Box::new(phones),
    ];
    for share in 0..SHARES {
        parts.push(Box::new(move |findings| any_launch(findings, share)));
        parts.push(Box::new(move |findings| any_situation(findings, share)));
    }
    let findings = std::thread::scope(|scope| {
        let start = |part: Part| {
            scope.spawn(move || {
                let mut findings = Findings::default();
                part(&mut findings);
                findings
            })
        };
        let parts: Vec<_> = parts.into_iter().map(start).collect();
        let mut all = Findings::default();
        for part in parts {
            all.add(part.join().unwrap());
        }
        all
    });

    let useless: String = findings
        .useless
        .values()
        .map(|it| format!("\n{it}\n"))
        .collect();
    let mut dead = String::new();
    for ((kind, command), example) in &findings.refused {
        dead += &format!("\n{kind}: {command}\n  {example}\n");
    }
    assert!(useless.is_empty(), "these do not help: {useless}");
    assert!(dead.is_empty(), "these never work: {dead}");

    let made_up = tests::errors().into_iter().filter(|(name, code, details)| {
        let is_simulated = findings
            .kinds
            .iter()
            .any(|kind| kind.split(' ').next() == Some(&format!("{code:?}")));
        let kind = kind_of(&tests::error(*code, details));
        is_simulated && !name.starts_with("recover, ") && !findings.kinds.contains(&kind)
    });
    let made_up: Vec<_> = made_up
        .map(|(_, code, details)| kind_of(&tests::error(code, &details)))
        .collect();
    let kinds = &findings.kinds;
    assert!(made_up.is_empty(), "{made_up:#?} are not among {kinds:#?}");
}
