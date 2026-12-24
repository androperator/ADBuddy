//! Holds every hint against what is on record once the engine has failed for real.
//!
//! The other tests of hints make up the details of an error, and so miss it if the engine
//! has others.

#[path = "../../../lease/tests/support/simulation.rs"]
mod simulation;
#[path = "../../../lease/tests/support/situations.rs"]
mod situations;

use std::collections::BTreeSet;

use adbuddy_core::{Code, Error};
use serde_json::{Value, json};
use simulation::Situation;
use situations::*;

use super::for_error;

const BROKEN: &str = "leases/Other.json";

fn leases(it: &Situation) -> BTreeSet<String> {
    let records = it.records();
    let records = records.as_object().unwrap().values();
    let leases = records.filter(|record| record["kind"] == "lease");
    leases
        .map(|record| record["id"].as_str().unwrap().to_owned())
        .collect()
}

/// Runs an operation and, if it fails, checks what its hint says. Returns the hint.
fn check(name: &str, it: &Situation, operation: &Value) -> Option<String> {
    let before = leases(it);
    let failed = it.run(operation);
    // Where a test broke the folder.
    let _ = std::fs::remove_dir(it.store.root().join(BROKEN));
    let code = failed["code"].as_str()?;
    let after = leases(it);
    let is_acquire = operation["name"] == "acquire";
    let own = operation["lease"].as_str();
    let mut error = Error::new(code_of(code), "It failed.");
    error.details = failed["details"].as_object().unwrap().clone();
    let hint = for_error(&error).unwrap_or_default();
    let at = format!("{name} | {operation}\n{failed}\nhint: {hint}\nleases: {after:?}");

    for new in after.difference(&before) {
        assert!(is_acquire && hint.contains(new), "a lease is lost: {at}");
    }
    for old in &before {
        assert!(own == Some(old) || !hint.contains(old), "not theirs: {at}");
    }
    let named = error.details.get("lease").and_then(Value::as_str);
    if hint.contains("You still hold") || hint.contains("you still hold") {
        let holds = named.is_some_and(|lease| after.contains(lease));
        assert!(holds, "they hold no lease: {at}");
    }
    if hint.contains("No lease was") {
        assert!(is_acquire && after.is_subset(&before), "they do: {at}");
    }
    if hint.contains("the device this lease holds") {
        assert!(!operation["serial"].is_null(), "it holds none: {at}");
    }
    // Someone else's hint may say to look for one's own lease.
    if hint.contains("--lease ID") {
        assert_eq!(code, "LEASE_HELD", "which lease? {at}");
    }
    Some(hint)
}

fn code_of(name: &str) -> Code {
    use Code::*;
    let codes = [
        AdbQueryFailed,
        Canceled,
        EmulatorBootTimeout,
        EmulatorStartFailed,
        LeaseBootUnconfirmed,
        LeaseConflictingRecords,
        LeaseCorruptRecord,
        LeaseEndpointMismatch,
        LeaseExpired,
        LeaseHeld,
        LeaseLockTimeout,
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
    ];
    let found = codes.into_iter().find(|code| json!(code) == name);
    found.unwrap_or_else(|| panic!("{name} is not in this list"))
}

fn operations() -> [Value; 7] {
    [
        json!({ "name": "acquire", "avd": "P" }),
        json!({ "name": "acquire", "avd": "P", "takeRunning": true, "reclaim": true }),
        json!({ "name": "acquire" }),
        json!({ "name": "restart", "lease": LEASE }),
        json!({ "name": "check", "lease": LEASE }),
        json!({ "name": "renew", "lease": LEASE }),
        json!({ "name": "release", "lease": LEASE, "stop": true }),
    ]
}

#[test]
fn a_hint_fits_what_is_on_record() {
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
    ];
    let single = records().into_iter();
    let single = single.map(|(name, record)| (name, json!({ "P": record })));
    let mut count = 0;
    let mut hints = BTreeSet::new();
    for (record_name, records) in single.chain(crowds()) {
        for (device_name, device) in devices() {
            for fault in faults {
                for operation in operations() {
                    count += 1;
                    // All of them take minutes. This share has every hint of theirs.
                    if count % 53 != 0 {
                        continue;
                    }
                    let faults: Vec<_> = [fault].into_iter().filter(|it| !it.is_empty()).collect();
                    let it = Situation::new(&json!({
                        "records": records, "world": world(&device, json!({ "faults": faults })),
                    }));
                    let name = format!("{record_name} | {device_name} | {fault}");
                    hints.extend(check(&name, &it, &operation));
                }
            }
        }
    }
    assert!(hints.len() > 20, "{}", hints.len());
}

/// Fails, or is canceled, at every step of a launch and of a takeover.
#[test]
fn a_hint_after_an_interrupted_acquire_names_what_is_left() {
    let find = |all: Vec<(String, Value)>, name: &str| {
        let found = all.into_iter().find(|(it, _)| it == name);
        found.unwrap_or_else(|| panic!("{name}")).1
    };
    let ready = find(records(), "ready lease, adopted");
    let idle = find(records(), "idle");
    let plans = [
        json!({}),
        json!({ "bootedAfter": 900_000 }),
        json!({ "exitsAfter": 9_000 }),
        json!({ "execFails": true }),
        json!({ "refused": true }),
    ];
    for plan in plans {
        for (from, records, operation) in [
            ("nothing", json!({}), &operations()[0]),
            ("other emulator", json!({ "P": idle }), &operations()[0]),
            ("nothing", json!({ "P": ready }), &operations()[3]),
        ] {
            for is_cancel in [false, true] {
                // The launches differ only late.
                let stride = if plan == json!({}) { 1 } else { 9 };
                for step in (0..).step_by(stride) {
                    let changes = json!({ "launchPlan": launch_plan(&plan) });
                    let device = find(devices(), from);
                    let it = Situation::new(&json!({
                        "records": records, "world": world(&device, changes),
                    }));
                    let cancel = it.cancel.clone();
                    let broken = it.store.root().join(BROKEN);
                    let interrupt = move |_: &simulation::Simulation| {
                        if is_cancel {
                            cancel.request();
                        } else {
                            // Reading a folder as a file fails.
                            std::fs::create_dir_all(&broken).unwrap();
                        }
                    };
                    it.world.on_step.replace(Some((step, Box::new(interrupt))));
                    let name = format!("{plan} | {from} | cancel: {is_cancel} | step {step}");
                    let hint = check(&name, &it, operation);
                    if it.world.on_step.take().is_some() {
                        assert!(step > 5, "{name}: {hint:?}");
                        break;
                    }
                }
            }
        }
    }
}
