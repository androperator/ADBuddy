//! Puts this crate and the published versions of the older tool in the same situations.
//!
//! They work on the same records and emulators, in turn. If each does the same as the
//! other would have, it does not matter which of them acts next.
#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

#[path = "support/simulation.rs"]
mod simulation;
#[path = "support/situations.rs"]
mod situations;

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};

use adbuddy_lease::time::Time;
use serde_json::{Value, json};
use situations::*;

/// Takes the situations one by one: all at once, they would fill the memory.
type Add<'a> = &'a mut dyn FnMut(Value);

fn operations() -> Vec<Value> {
    vec![
        json!({ "name": "check", "lease": LEASE }),
        json!({ "name": "renew", "lease": LEASE }),
        json!({ "name": "release", "lease": LEASE, "stop": false }),
        json!({ "name": "release", "lease": LEASE, "stop": true }),
        json!({ "name": "recover", "avd": "p" }),
    ]
}

/// Whether to run every situation. It takes the better part of an hour, so it is for changes
/// to what the operations do.
fn everything() -> bool {
    std::env::var("ADBUDDY_EVERY_SITUATION").is_ok_and(|value| value == "1")
}

/// Whether to run every situation that has this in its name, to look into some of them.
/// Several parts are separated by semicolons.
fn is_asked_for(name: &str) -> bool {
    std::env::var("ADBUDDY_EVERY_SITUATION")
        .is_ok_and(|parts| parts.split(';').any(|part| name.contains(part)))
}

fn hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn circumstances() -> Vec<(&'static str, Value)> {
    vec![
        ("", json!({})),
        ("adb is down", json!({ "faults": ["adb"] })),
        ("ps fails", json!({ "faults": ["ps"] })),
        (
            "listeners cannot be read",
            json!({ "faults": ["listeners"] }),
        ),
        (
            "the Mac's boot cannot be read",
            json!({ "faults": ["hostBoot"] }),
        ),
        (
            "the marker cannot be cleared",
            json!({ "faults": ["clearMarker"] }),
        ),
        ("SIGTERM is ignored", json!({ "ignored": ["SIGTERM"] })),
        (
            "signals are ignored",
            json!({ "ignored": ["SIGTERM", "SIGKILL"] }),
        ),
        ("the worktree is gone", json!({ "missing": ["/work"] })),
        ("the SDK files are whole", json!({ "sdkFilesWhole": true })),
        ("the AVDs cannot be read", json!({ "faults": ["avds"] })),
        ("the AVD is gone", json!({ "avdList": [] })),
        (
            "the AVD is gone and signals are ignored",
            json!({ "avdList": [], "ignored": ["SIGTERM", "SIGKILL"] }),
        ),
        (
            "the AVD is gone and ps fails",
            json!({ "avdList": [], "faults": ["ps"] }),
        ),
        (
            "the AVD has a second name",
            json!({ "avdList": [
                { "name": "P", "path": "/avds/P.avd", "api": 35, "form": "phone", "playStore": false },
                { "name": "Q", "path": "/avds/P.avd", "api": 35, "form": "phone", "playStore": false },
            ] }),
        ),
        (
            "the AVD has another name",
            json!({ "avdList": [{ "name": "Q", "path": "/avds/P.avd", "api": 35, "form": "phone", "playStore": false }] }),
        ),
    ]
}

/// Every record with every device, in every circumstance.
fn scenarios(operations: &[Value], circumstances: &[(&str, Value)], add: Add) {
    let singles = records()
        .into_iter()
        .map(|(name, record)| (name, json!({ "P": record })));
    for (record_name, records) in crowds().into_iter().chain(singles) {
        let crowd = records
            .get("P")
            .is_none_or(|record| record["kind"].is_null())
            || records.as_object().unwrap().len() > 1;
        for (device_name, device) in devices() {
            for (circumstance, changes) in circumstances {
                for operation in operations {
                    // Only a lease can be named by its ID.
                    if operation.get("lease").is_some() && !crowd && records["P"]["kind"] != "lease"
                    {
                        continue;
                    }
                    let name = format!("{record_name} | {device_name} | {circumstance}");
                    // There are too many for every run, so each run takes the same share.
                    let share = if circumstance.is_empty() { 4 } else { 30 };
                    if !everything()
                        && !is_asked_for(&name)
                        && !hash(&format!("{name}{operation}")).is_multiple_of(share)
                    {
                        continue;
                    }
                    add(json!({
                        "name": name,
                        "records": records,
                        "world": world(&device, changes.clone()),
                        "operation": operation,
                    }));
                }
            }
        }
    }
}

fn starts_and_stops(add: Add) {
    let start = |changes: Value| {
        // The old version takes a running emulator without being told to.
        let mut operation = json!({
            "name": "start", "avd": "P", "headless": true, "reuse": true, "developerOptions": true,
        });
        for (key, value) in changes.as_object().unwrap() {
            operation[key] = value.clone();
        }
        operation
    };
    let mut circumstances = circumstances();
    circumstances.retain(|(name, _)| !name.contains("marker") && !name.contains("SDK"));
    scenarios(
        &[
            start(json!({})),
            start(json!({ "lease": LEASE })),
            json!({ "name": "stop", "serial": "emulator-5554" }),
            json!({ "name": "stop", "serial": "emulator-5556" }),
        ],
        &circumstances,
        add,
    );
    let nothing = json!({ "processes": [], "emulators": [] });
    let leased = records()
        .into_iter()
        .find(|(name, _)| name == "ready lease, adopted");
    let leased = json!({ "P": leased.unwrap().1 });
    for (plan, changes) in plans() {
        for fault in [
            None,
            Some("ps"),
            Some("adb"),
            Some("listeners"),
            Some("settings"),
        ] {
            for (records, asked) in [
                (json!({}), json!({})),
                (json!({}), json!({ "mode": "quick", "headless": false })),
                (
                    json!({}),
                    json!({ "mode": "wipe", "developerOptions": false }),
                ),
                (leased.clone(), json!({ "lease": LEASE })),
            ] {
                let changes = json!({
                    "launchPlan": launch_plan(&changes),
                    "faults": fault.into_iter().collect::<Vec<_>>(),
                });
                add(json!({
                    "name": format!("a start that {plan}, {fault:?} fails"),
                    "records": records, "world": world(&nothing, changes),
                    "operation": start(asked),
                }));
            }
        }
    }
}

#[test]
fn starts_and_stops_as_the_published_versions_do() {
    compare(|add| starts_and_stops(add), [13, 10]);
}

/// What may happen between asking for an emulator and having it.
fn plans() -> Vec<(&'static str, Value)> {
    vec![
        ("boots", json!({})),
        ("becomes the emulator", json!({ "becomes": true })),
        ("is refused", json!({ "refused": true })),
        ("cannot run", json!({ "execFails": true })),
        ("is never listed", json!({ "listed": false })),
        ("never boots", json!({ "bootedAfter": 900_000 })),
        (
            "never boots and ignores its console",
            json!({ "bootedAfter": 900_000, "ignoresKill": true }),
        ),
        (
            "never boots and stops slowly",
            json!({ "bootedAfter": 900_000, "lingers": 10_000 }),
        ),
        ("hangs", json!({ "guestHangs": true })),
        ("is offline", json!({ "offline": true })),
        ("is mute", json!({ "consoleDead": true })),
        ("ends before it is listed", json!({ "exitsAfter": 2_000 })),
        ("ends once it is listed", json!({ "exitsAfter": 10_000 })),
        (
            "ends and leaves something",
            json!({ "exitsAfter": 10_000, "leaves": true }),
        ),
        (
            "ends early and leaves something",
            json!({ "exitsAfter": 2_000, "leaves": true }),
        ),
    ]
}

fn beginnings(add: Add) {
    let ask = |changes: Value| {
        let mut operation = json!({ "name": "acquire" });
        for (key, value) in changes.as_object().unwrap() {
            operation[key] = value.clone();
        }
        operation
    };
    let restart = json!({ "name": "restart", "lease": LEASE });
    let mut circumstances = circumstances();
    circumstances.retain(|(name, _)| !name.contains("SIGTERM") && !name.contains("signals"));
    circumstances.push((
        "the marker cannot be written",
        json!({ "faults": ["writeMarker"] }),
    ));
    scenarios(
        &[
            restart.clone(),
            ask(json!({ "avd": "p" })),
            ask(json!({ "avd": "P", "takeRunning": true })),
            ask(json!({ "avd": "P", "reclaim": true })),
            ask(json!({ "avd": "P", "takeRunning": true, "reclaim": true })),
            ask(json!({})),
        ],
        &circumstances,
        add,
    );

    let records = records();
    let record = |name: &str| records.iter().find(|(it, _)| it == name).unwrap().1.clone();
    let devices = devices();
    let device = |name: &str| devices.iter().find(|(it, _)| it == name).unwrap().1.clone();
    let mut add =
        |name: String, records: Value, device: &Value, changes: Value, operation: &Value| {
            add(json!({
                "name": name, "records": records, "world": world(device, changes),
                "operation": operation,
            }));
        };
    let nothing = device("nothing");
    let ready = "ready lease, adopted";
    let short = ask(json!({ "avd": "P", "ttlSeconds": 10 }));
    for (plan, changes) in plans() {
        let plan_it = || json!({ "launchPlan": launch_plan(&changes) });
        let acquire = ask(json!({ "avd": "P" }));
        add(
            format!("a launch that {plan}"),
            json!({}),
            &nothing,
            plan_it(),
            &acquire,
        );
        add(
            format!("a short lease that {plan}"),
            json!({}),
            &nothing,
            plan_it(),
            &short,
        );
        for from in ["nothing", "other emulator"] {
            let name = format!("a restart from {from} that {plan}");
            let records = json!({ "P": record(ready) });
            add(name, records, &device(from), plan_it(), &restart);
        }
        for fault in ["writeMarker", "ps", "adb", "listeners"] {
            let mut changes = plan_it();
            changes["faults"] = json!([fault]);
            let name = format!("a launch that {plan}, without {fault}");
            add(name, json!({}), &nothing, changes, &acquire);
        }
    }

    // Ports.
    let mut pinned = record(ready);
    pinned["pinned"] = true.into();
    let mut elsewhere = record(ready);
    for (key, value) in [("avd", "Q"), ("id", "00cc00cc"), ("path", "/avds/Q.avd")] {
        elsewhere[key] = value.into();
    }
    let all: Vec<u16> = (5554..=5585).collect();
    for busy in [
        json!([]),
        json!([5554]),
        json!([5555]),
        json!([5554, 5557]),
        json!(all),
    ] {
        let changes = json!({ "busyPorts": busy });
        for port in [
            Value::Null,
            json!(5554),
            json!(5558),
            json!(5555),
            json!(5586),
        ] {
            let mut operation = ask(json!({ "avd": "P" }));
            if !port.is_null() {
                operation["port"] = port.clone();
            }
            for (other, records) in [
                ("", json!({})),
                (" and another lease", json!({ "Q": elsewhere })),
            ] {
                let name = format!("port {port} with {busy} in use{other}");
                add(name, records, &nothing, changes.clone(), &operation);
            }
        }
        for (name, lease) in [
            ("a lease", record(ready)),
            ("a pinned lease", pinned.clone()),
        ] {
            let name = format!("a restart of {name} with {busy} in use");
            add(
                name,
                json!({ "P": lease }),
                &nothing,
                changes.clone(),
                &restart,
            );
        }
    }
    let other = device("other emulator");
    let mut idle_port = ask(json!({ "avd": "P", "takeRunning": true }));
    for port in [5554, 5556] {
        idle_port["port"] = port.into();
        for (name, records) in [
            ("no record", json!({})),
            ("an idle one", json!({ "P": record("idle") })),
        ] {
            let name = format!("a running emulator on port {port} with {name}");
            add(name, records, &other, json!({}), &idle_port);
        }
    }

    // Several AVDs to choose from. Q and P may be in use, R never is.
    let avd = |name: &str, api: u32, form: &str, play_store: bool| {
        json!({
            "name": name, "path": format!("/avds/{name}.avd"), "api": api, "form": form,
            "playStore": play_store,
        })
    };
    let fleet = json!([
        avd("P", 35, "phone", false),
        avd("Q", 34, "phone", false),
        avd("R", 34, "phone", true),
        avd("W", 34, "wear", false),
    ]);
    let filters = [
        json!({}),
        json!({ "api": 34 }),
        json!({ "api": 35 }),
        json!({ "api": 21 }),
        json!({ "form": "wear" }),
        json!({ "playStore": true }),
        json!({ "playStore": false }),
        json!({ "api": 35, "waitSeconds": 20 }),
    ];
    for from in [
        "nothing",
        "other emulator",
        "hung other emulator",
        "mute other emulator",
    ] {
        for (name, records) in [
            ("nothing", json!({})),
            ("a lease", json!({ "P": record(ready) })),
            ("an idle one", json!({ "P": record("idle") })),
            ("a corrupt record", json!({ "P": "{" })),
            ("two leases", json!({ "P": record(ready), "Q": elsewhere })),
            (
                "a reservation",
                json!({ "P": record("fresh booting reservation, seen launch") }),
            ),
        ] {
            for filter in &filters {
                let name = format!("a choice of four with {name} and {from}, {filter}");
                let changes = json!({ "avdList": fleet });
                add(
                    name,
                    records.clone(),
                    &device(from),
                    changes,
                    &ask(filter.clone()),
                );
            }
        }
    }
    let paused = ask(json!({ "avd": "None" }));
    add(
        "no such AVD".into(),
        json!({}),
        &nothing,
        json!({}),
        &paused,
    );
}

/// `N` is a new name.
fn changes_of_avds(add: Add) {
    let new = ["/avds/N.ini", "/avds/N.avd"];
    let mut circumstances = circumstances();
    circumstances.retain(|(name, _)| !name.contains("marker") && !name.contains("SDK"));
    let other_home = json!({ "avdList": [
        { "name": "P", "path": "/else/P.avd", "api": 35, "form": "phone", "playStore": false },
    ] });
    circumstances.extend([
        (
            "the AVD and its files are gone",
            json!({ "avdList": [], "missing": ["/avds/P.ini", "/avds/P.avd"] }),
        ),
        (
            "the AVD's folder is gone",
            json!({ "avdList": [], "missing": ["/avds/P.avd"] }),
        ),
        (
            "only the AVD's folder is left",
            json!({ "avdList": [], "missing": ["/avds/P.ini"] }),
        ),
        ("the AVD's folder is elsewhere", other_home),
        (
            "the AVD's folder is that of the new name",
            json!({ "avdList": [
                { "name": "P", "path": "/avds/N.avd", "api": 35, "form": "phone", "playStore": false },
            ] }),
        ),
    ]);
    for (_, changes) in &mut circumstances {
        let mut missing: Vec<Value> = changes["missing"].as_array().cloned().unwrap_or_default();
        missing.extend(new.map(Value::from));
        changes["missing"] = missing.into();
        changes["sdkFilesWhole"] = true.into();
    }
    scenarios(
        &[
            json!({ "name": "create", "avd": "P" }),
            json!({ "name": "create", "avd": "P", "replace": true }),
            json!({ "name": "delete", "avd": "P" }),
        ],
        &circumstances,
        add,
    );
    // Little about the other AVD matters to these.
    circumstances.retain(|(name, _)| {
        ["", "adb is down", "the Mac's boot cannot be read"].contains(name)
            || name.contains("new name")
    });
    scenarios(
        &[
            json!({ "name": "create", "avd": "N" }),
            json!({ "name": "create", "avd": "N", "replace": true }),
        ],
        &circumstances,
        add,
    );
}

#[test]
fn changes_avds_as_the_published_versions_do() {
    compare(|add| changes_of_avds(add), [7, 5]);
}

fn run_old(version: &str, scenarios: &[Value]) -> Vec<Value> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/old-engines");
    assert!(
        folder.join("node_modules/engine-0.4.1").exists(),
        "run: npm ci --ignore-scripts --prefix {}",
        folder.display()
    );
    let mut child = Command::new("node")
        .arg(folder.join("simulate.mjs"))
        .arg(version)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let input = Value::from(scenarios.to_vec()).to_string();
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let output = child.wait_with_output().unwrap();
    writer.join().unwrap().unwrap();
    assert!(output.status.success(), "{version} failed");
    serde_json::from_slice(&output.stdout).unwrap()
}

/// Leaves out what may differ: random IDs, folders, and words meant for people.
fn normalize(value: &Value) -> Value {
    match value {
        Value::Array(items) => items.iter().map(normalize).collect(),
        Value::Object(fields) => fields
            .iter()
            .map(|(key, value)| {
                let value = match (key.as_str(), value) {
                    ("note" | "inconsistent", Value::String(_)) => "some text".into(),
                    ("file" | "log" | "recordFile", Value::String(path)) => {
                        path.rsplit('/').next().unwrap().into()
                    }
                    ("recordFiles", Value::Array(paths)) => {
                        let names = paths.iter().map(|path| path.as_str().unwrap());
                        names.map(|path| path.rsplit('/').next().unwrap()).collect()
                    }
                    ("reason", Value::String(text)) if text.contains("hardware serial") => {
                        "some text".into()
                    }
                    ("id", Value::String(id)) if id.starts_with("idle-") => "idle-*".into(),
                    ("id", Value::String(id)) if id.starts_with("res-") => "res-*".into(),
                    _ => normalize(value),
                };
                (key.clone(), value)
            })
            .collect(),
        other => other.clone(),
    }
}

/// The part of an outcome that a caller, or the next tool, can act on.
fn essence(outcome: &Value) -> Value {
    let mut outcome = normalize(outcome);
    if let Some(details) = outcome["result"].get("details").cloned() {
        let recover = details.get("recover") == Some(&true.into());
        outcome["result"]["details"] = json!({
            "records": details.get("records"), "recover": recover,
            "exited": details.get("exited"), "leaseKept": details.get("leaseKept"),
            "excluded": details.get("excluded"), "holder": details.get("holder"),
            "note": details.get("note"), "since": details.get("since"),
            "endedLease": details.get("endedLease"), "transports": details.get("transports"),
        });
    }
    if let Some(ok) = outcome["result"]["ok"].as_object_mut() {
        // Only the status has it now.
        if ok.contains_key("lease") {
            ok.remove("endpoint");
        }
        // Version 0.4.0 does not return it.
        ok.remove("bootId");
        ok.remove("root");
        ok.remove("log");
    }
    outcome
}

/// Fields of an error that callers may rely on, which the new one does not have.
fn lost_details(scenario: &Value, old: &Value, new: &Value) -> Vec<String> {
    let before = scenario["records"].as_object().unwrap().len();
    let files_nothing =
        new["records"].as_object().unwrap().len() <= before && new["events"] == json!([]);
    // With two reasons for the same code, each may name another one.
    let two_reasons = scenario["world"]["faults"][0] == "hostBoot";
    if old["result"]["code"] != new["result"]["code"] || two_reasons {
        return Vec::new();
    }
    let details = |outcome: &Value| outcome["result"]["details"].as_object().cloned();
    let new = details(new).unwrap_or_default();
    let mut lost: Vec<_> = details(old).unwrap_or_default().into_iter().collect();
    // The message has the IDs of the processes.
    lost.retain(|(name, _)| !new.contains_key(name) && name != "listeners" && name != "errno");
    // Nothing was filed under that ID.
    if scenario["operation"]["name"] == "acquire" && files_nothing {
        lost.retain(|(name, _)| name != "lease");
    }
    // It names what is in the way instead of asking to wait.
    if is_renamed(scenario) && new.get("excluded").is_some_and(|it| *it != json!([])) {
        lost.retain(|(name, _)| name != "retryable");
    }
    // An AVD's name is always called that, and a reservation's ID is of no use to anyone.
    if ["start", "stop", "create", "delete"]
        .iter()
        .any(|name| scenario["operation"]["name"] == *name)
    {
        lost.retain(|(name, value)| match name.as_str() {
            "name" => !value.is_null() && new.get("avd") != Some(value),
            "record" => false,
            // It may name what uses the AVD, not what is in the way of its new folder.
            "path" => !scenario["name"].as_str().unwrap().contains(MOVED),
            _ => true,
        });
    }
    lost.into_iter().map(|(name, _)| name).collect()
}

/// What differs, as `path: old -> new`.
fn differences(path: &str, old: &Value, new: &Value, found: &mut Vec<String>) {
    match (old, new) {
        _ if old == new => {}
        // Not the same record, so its fields say little.
        _ if path.ends_with(".json") && old["id"] != new["id"] => {
            let name = |record: &Value| {
                let field = |name: &str| record[name].as_str().unwrap_or("none").to_owned();
                format!("{} {}", field("id"), field("state"))
            };
            found.push(format!("{path}: {} -> {}", name(old), name(new)));
        }
        (Value::Object(a), Value::Object(b)) => {
            let keys: std::collections::BTreeSet<_> = a.keys().chain(b.keys()).collect();
            for key in keys {
                differences(&format!("{path}/{key}"), &old[key], &new[key], found);
            }
        }
        _ => found.push(format!("{path}: {old} -> {new}")),
    }
}

/// Why this crate rightly does something else. Everything about the difference is checked,
/// so that no other hides behind it.
fn explain(version: &str, scenario: &Value, old: &Value, new: &Value) -> Option<&'static str> {
    let fault = |name: &str| scenario["world"]["faults"][0] == name;
    let named = |part: &str| scenario["name"].as_str().unwrap().contains(part);
    let operation = &scenario["operation"];
    let starts = operation["name"] == "start";
    let restarts = operation["name"] == "restart" || (starts && operation.get("lease").is_some());
    let stops = operation["stop"] == true || restarts;
    let recovers = operation["name"] == "recover";
    let could_not_tell = old["result"]["code"] == "ADB_QUERY_FAILED";
    let idle_before = old["events"] == json!([]);
    if version == "0.4.0"
        && without_time(old) == without_time(new)
        && old["clock"].as_i64() > new["clock"].as_i64()
    {
        return Some("0.4.0 waits for what waiting cannot change");
    }
    if version == "0.4.0"
        && scenario["name"]
            .as_str()
            .unwrap()
            .contains(REPLACED_LAUNCHER)
    {
        // It takes that process for a launcher, so it signals it instead of asking it to stop.
        let kills = |it: &Value| {
            it["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|event| event.as_str().unwrap().starts_with("kill"))
        };
        return (!kills(old)).then_some("0.4.0 does not know a launcher that became the emulator");
    }
    let filed = |outcome: &Value, id: &str| {
        let records = outcome["records"].as_object().unwrap();
        records.values().find(|it| it["id"] == id).cloned()
    };
    let refused = |outcome: &Value, code: &str| {
        let mut outcome = outcome.clone();
        let is_refused = outcome["result"]["code"] == code;
        outcome["result"]["code"] = Value::Null;
        is_refused.then_some(outcome)
    };
    if let (Some(old), Some(new)) = (
        refused(old, "INVALID_ARGUMENT"),
        refused(new, "UNSUPPORTED_DEVICE"),
    ) && old == new
        && scenario.get("phones").is_some()
    {
        return Some("an emulator is an unsupported device, not a mistake in the command");
    }
    let same_records = without_time(new)["records"] == without_time(old)["records"];
    let is_cleared = new["records"] == json!({}) && !new["result"]["ok"].is_null();
    let is_kept = new["records"]["P.json"]["state"] == "stopping"
        && new["result"]["code"] == "LEASE_NOT_GONE";
    // The lease that was asked for, whatever its file is called and what lies beside it.
    let lease = filed(new, LEASE);
    let others = |outcome: &Value| {
        let mut records = without_time(outcome)["records"]
            .as_object()
            .unwrap()
            .clone();
        records.retain(|_, it| it["id"] != LEASE);
        records
    };
    let same_others = others(old) == others(new);
    let is_released = same_others && lease.is_none() && !new["result"]["ok"].is_null();
    let is_stopping = same_others
        && lease.is_some_and(|lease| lease["state"] == "stopping")
        && new["result"]["code"] == "LEASE_NOT_GONE";
    if stops
        && fault("clearMarker")
        && could_not_tell
        && idle_before
        && new["events"][0] == "kill emulator-5554"
        && if restarts {
            // It does what it would have done if the marker could be cleared.
            let mut healthy = scenario.clone();
            healthy["world"]["faults"] = json!([]);
            let healthy = essence(&simulation::run(&healthy));
            ["result", "records", "events", "clock"]
                .iter()
                .all(|part| new[part] == healthy[part])
        } else {
            new["events"][1].is_null() && (is_released || is_stopping)
        }
    {
        return Some("a stop does not depend on the marker");
    }
    if stops
        && (fault("listeners") || fault("hostBoot") || named(SHARED) || named(UNNAMED))
        && could_not_tell
        && new["result"]["code"] == "LEASE_NOT_GONE"
        && new["events"] == old["events"]
        && same_records
    {
        return Some("an emulator that cannot be identified is waited for, and gets no stop");
    }
    if recovers
        && scenario["world"]["avdList"] == json!([])
        && old["result"]["code"] == "LEASE_NOT_GONE"
        && new["events"] == old["events"]
        && is_cleared
    {
        return Some("what a launch left in its group does not keep a deleted AVD's record");
    }
    if named(UNNAMED)
        && scenario["world"]["avdList"] == json!([])
        && if restarts {
            refuses_what_runs(scenario, new)
        } else {
            !old["result"]["ok"].is_null() && new["events"] == old["events"] && is_kept
        }
    {
        return Some("an emulator that adb still lists keeps a deleted AVD's record");
    }
    if is_renamed(scenario)
        && scenario["operation"]["name"] != "acquire"
        && !restarts
        && sees_renamed_emulator(scenario, old, new)
    {
        return Some("an emulator that adb lists by an AVD's former name runs that AVD");
    }
    if recovers
        && scenario["world"]["avdList"] == json!([])
        && scenario["records"]["P"]["launch"]["phase"] == "exec-failed"
        && old["result"]["code"] == "LEASE_NOT_GONE"
        && old["events"] == json!(["SIGTERM 2000", "SIGKILL 2000"])
        && new["events"] == json!(["SIGTERM 2000"])
        && is_cleared
    {
        return Some("a launch that could not run does not keep a deleted AVD's record");
    }
    if recovers
        && fault("hostBoot")
        && could_not_tell
        && new["events"] == old["events"]
        && scenario["records"]["P"]["launch"]["phase"] == "intent"
        && (is_cleared || same_records)
    {
        return Some("a launch that never started has no boot of the Mac to compare");
    }
    if version == "0.4.0"
        && old["result"]["code"] == "EMULATOR_BOOT_TIMEOUT"
        && new["result"]["code"] == "EMULATOR_START_FAILED"
        && new["result"]["details"]["exited"] == true
        && new["events"] == old["events"]
        && without_time(new)["records"] == without_time(old)["records"]
    {
        return Some("0.4.0 does not notice that an emulator ended");
    }
    if restarts
        && without_time(old) == without_time(new)
        && new["clock"].as_i64() == old["clock"].as_i64().map(|clock| clock + 30_000)
    {
        return Some("a restart waits for a stop as a release does");
    }
    if restarts
        && old["result"] == new["result"]
        && new["result"]["code"] == "LEASE_NOT_GONE"
        && new["events"] == old["events"]
        && new["records"]["P.json"]["state"] == "failed"
    {
        return Some("a lease that cannot start again has failed");
    }
    if (restarts || operation["name"] == "acquire")
        && is_renamed(scenario)
        && refuses_what_runs(scenario, new)
    {
        return Some("no second emulator starts for an AVD that runs under its former name");
    }
    if operation["name"] == "acquire"
        && let Some(reason) = explain_beginning(scenario, old, new)
    {
        return Some(reason);
    }
    if operation["name"] == "check" && could_not_tell && explain_check(scenario, old, new) {
        return Some("a check does not need to know about other emulators and processes");
    }
    if ["create", "delete"]
        .iter()
        .any(|name| operation["name"] == *name)
        && let Some(reason) = explain_change(scenario, old, new)
    {
        return Some(reason);
    }
    if ["start", "stop"]
        .iter()
        .any(|name| operation["name"] == *name)
        && let Some(reason) = explain_start_or_stop(version, scenario, old, new)
    {
        return Some(reason);
    }
    if version == "0.4.0" && scenario["name"].as_str().unwrap().contains(STRANGER) {
        // It takes the emulator for the launch's own, so it may stop it or forget the record.
        let events = |it: &Value| it["events"].as_array().unwrap().clone();
        let stops_less = events(old).starts_with(&events(new));
        let keeps_record = new["records"] != json!({}) || without_time(old)["records"] == json!({});
        return (stops_less && keeps_record).then_some("0.4.0 trusts a reused process ID");
    }
    None
}

/// Adb lists the emulator only by a name that its AVD no longer has.
fn is_renamed(scenario: &Value) -> bool {
    scenario["name"].as_str().unwrap().contains(UNNAMED)
        && scenario["world"]["avdList"][0]["name"] == "Q"
}

/// Nothing is started, and nothing that was on record is given to someone else.
fn refuses_what_runs(scenario: &Value, new: &Value) -> bool {
    let codes = [
        "LEASE_NONE_AVAILABLE",
        "LEASE_WRONG_DEVICE",
        "LEASE_NOT_GONE",
    ];
    let recorded = normalize(&scenario["records"]);
    let before: Vec<_> = recorded.as_object().unwrap().values().collect();
    let mut left = new["records"].as_object().unwrap().values();
    new["events"] == json!([])
        && codes.iter().any(|code| new["result"]["code"] == *code)
        && left.all(|it| before.iter().any(|was| was["id"] == it["id"]))
        && keeps_leases(scenario, new)
}

/// A reservation goes when nothing of what it was for is left, and any record when the lease
/// that replaces it is there already.
fn keeps_leases(scenario: &Value, new: &Value) -> bool {
    let left = new["records"].as_object().unwrap();
    let recorded = scenario["records"].as_object().unwrap();
    recorded.values().all(|was| {
        let id = &normalize(was)["id"];
        !["lease", "idle"].iter().any(|kind| was["kind"] == *kind)
            || left.values().any(|it| it["id"] == *id)
            || recorded.values().any(|it| it["replaces"] == was["id"])
    })
}

/// The old version takes the AVD for one that nothing runs, and removes its records. So the
/// new one may keep some of them, and say why, or end the launch that is still there.
fn sees_renamed_emulator(scenario: &Value, old: &Value, new: &Value) -> bool {
    if scenario["operation"]["name"] == "status" {
        let mut expected = old.clone();
        let state = &mut expected["result"]["ok"]["avds"][0]["state"];
        let was = std::mem::replace(state, "unleased-running".into());
        return was == "free" && expected == *new;
    }
    let is_launch_ended = scenario["operation"]["name"] == "recover"
        && scenario["records"]["P"]["launch"]["phase"] == "exec-failed"
        && new["events"] == json!(["SIGTERM 2000"]);
    let records = |outcome: &Value| outcome["records"].as_object().unwrap().clone();
    let (before, after) = (records(old), records(new));
    let only_keeps_more = before.iter().all(|(file, it)| after.get(file) == Some(it));
    if old["events"] != json!([]) || !(new["events"] == json!([]) || is_launch_ended) {
        return false;
    }
    if before.len() < after.len() {
        let codes = [
            "LEASE_NOT_GONE",
            "LEASE_CONFLICTING_RECORDS",
            "LEASE_RESERVED",
        ];
        let recorded = normalize(&scenario["records"]);
        // A stop is under way, or it is as it was.
        let is_fine = |(file, it): (&String, &Value)| {
            let name = file.strip_suffix(".json").unwrap();
            it["state"] == "stopping" || *it == recorded[name]
        };
        return only_keeps_more
            && after.iter().all(is_fine)
            && new["events"] == json!([])
            && codes.iter().any(|code| new["result"]["code"] == *code);
    }
    // Otherwise only the words for how a record went may differ.
    let without_words = |outcome: &Value| {
        let mut result = outcome["result"].clone();
        for part in ["ok", "details"] {
            for entry in result[part]["records"].as_array_mut().into_iter().flatten() {
                let is_stopped = entry["action"] == "stopped" && is_launch_ended;
                if is_stopped || entry["action"] == "removed" || entry["action"] == "discarded" {
                    entry["action"] = "gone".into();
                    entry["signaled"] = Value::Null;
                }
            }
        }
        result
    };
    before == after && without_words(old) == without_words(new)
}

fn without_time(outcome: &Value) -> Value {
    let mut outcome = outcome.clone();
    outcome["clock"] = Value::Null;
    for record in outcome["records"].as_object_mut().unwrap().values_mut() {
        if let Some(record) = record.as_object_mut() {
            record.remove("updatedAt");
        }
    }
    outcome
}

fn explain_start_or_stop(
    version: &str,
    scenario: &Value,
    old: &Value,
    new: &Value,
) -> Option<&'static str> {
    // The older ones never write why a start failed.
    let mut unnoted = new.clone();
    for record in unnoted["records"].as_object_mut()?.values_mut() {
        if record["kind"] == "ordinary" {
            record["note"] = Value::Null;
        }
    }
    let new = &unnoted;
    if old == new {
        return Some("a start that failed leaves a note");
    }
    if version == "0.4.0"
        && old["result"]["code"] == new["result"]["code"]
        && new["result"]["details"]["exited"] == true
        && new["events"] == old["events"]
        && without_time(new)["records"] == without_time(old)["records"]
    {
        return Some("0.4.0 does not notice that an emulator ended");
    }
    let (old_code, new_code) = (&old["result"]["code"], &new["result"]["code"]);
    let changed = |path: &str, value: Value| {
        let mut old = old.clone();
        *old.pointer_mut(path)? = value;
        Some(old)
    };
    let only_code = changed("/result/code", new_code.clone()).as_ref() == Some(new);
    let codes = |was: &str, is: &str| old_code == was && new_code == is;
    let mut recorded = scenario["records"].as_object()?.values();
    if only_code
        && new_code == "LEASE_NOT_FOUND"
        && scenario["operation"]["lease"].is_string()
        && recorded.any(|it| it["replaces"] == scenario["operation"]["lease"])
        && !new["records"]
            .as_object()?
            .values()
            .any(|it| it["id"] == scenario["operation"]["lease"])
    {
        return Some("a lease that another replaced is gone, whatever else cannot be told");
    }
    if only_code && codes("EMULATOR_START_FAILED", "EMULATOR_BOOT_TIMEOUT") {
        return Some("a start that takes too long has timed out, whether adb lists it or not");
    }
    if only_code
        && codes("ADB_QUERY_FAILED", "EMULATOR_SETUP_FAILED")
        && scenario["world"]["faults"] == json!(["settings"])
    {
        return Some("an emulator that is up without its settings has its own error");
    }
    if only_code && codes("ADB_QUERY_FAILED", "EMULATOR_NOT_RUNNING") && new["events"] != json!([])
    {
        return Some("an emulator that an earlier stop just ended is not running");
    }
    if scenario["operation"]["name"] == "stop"
        && new_code == "LEASE_NOT_GONE"
        && changed("/result/details/recover", true.into()).as_ref() == Some(new)
    {
        return Some("a stop that may have failed says how to go on");
    }
    if scenario["world"]["launchPlan"]["leaves"] == true
        && old["records"] == json!({})
        && new["records"]["P.json"]["state"] == "failed"
        && old["events"] == new["events"]
        && old_code == new_code
        && new["result"]["details"]["recover"] == true
    {
        return Some("a start stays on record until nothing of it is left");
    }
    if scenario["records"]["P"]["kind"] == "idle" && old["events"] == new["events"] {
        let is_kept = new["records"] == normalize(&json!({ "P.json": scenario["records"]["P"] }));
        if is_kept && new_code == "EMULATOR_BOOT_TIMEOUT" {
            return Some("an idle emulator is given up only once it is known to be up");
        }
        if only_code && codes("LEASE_BOOT_UNCONFIRMED", "ADB_QUERY_FAILED") {
            return Some("whether an idle emulator is still the same one need not be known");
        }
    }
    None
}

/// Whether the new one rightly knows more about the lease than that something else failed.
fn explain_check(scenario: &Value, old: &Value, new: &Value) -> bool {
    let (mut old, mut unanswered) = (without_time(old), without_time(new));
    old["result"] = Value::Null;
    unanswered["result"] = Value::Null;
    if old != unanswered {
        return false;
    }
    let recorded = scenario["records"].as_object().unwrap();
    let lease = recorded.values().find(|it| it["id"] == LEASE).unwrap();
    let emulators = scenario["world"]["emulators"].as_array().unwrap();
    let Some(own) = emulators.iter().find(|it| it["serial"] == lease["serial"]) else {
        return false;
    };
    let session = &lease["session"];
    // The lease may know the AVD by another name for the same folder.
    let avds = scenario["world"]["avdList"].as_array().unwrap();
    let runs_leased_avd = avds
        .iter()
        .any(|avd| avd["name"] == own["avd"] && avd["path"] == lease["path"]);
    let is_own = own["pid"] == session["process"]["pid"] && runs_leased_avd;
    let answers = own["guestHangs"] != true && own["offline"] != true;
    let is_confirmed =
        is_own && answers && own["marker"] == LEASE && own["bootId"] == session["bootId"];
    match new["result"]["code"].as_str() {
        None => is_confirmed,
        Some("LEASE_EXPIRED") => is_confirmed && lease["expiresAt"] == RECENT,
        Some("LEASE_BOOT_UNCONFIRMED") => is_own && !answers,
        Some("LEASE_MARKER_MISMATCH") => is_own && answers && own["marker"] != LEASE,
        Some("LEASE_REBOOTED") => {
            is_own && answers && own["marker"] == LEASE && own["bootId"] != session["bootId"]
        }
        _ => false,
    }
}

/// Of a situation where the AVD is not in the folder that a new one would get.
const MOVED: &str = "| the AVD's folder is ";

fn explain_change(scenario: &Value, old: &Value, new: &Value) -> Option<&'static str> {
    let (old_code, new_code) = (&old["result"]["code"], &new["result"]["code"]);
    let is_named = |part: &str| scenario["name"].as_str().unwrap().ends_with(part);
    let events = |it: &Value| it["events"].as_array().unwrap().clone();
    let operation = &scenario["operation"];
    let done = if operation["name"] == "delete" {
        "delete"
    } else {
        "create"
    };
    let done = Value::from(format!("{done} {}", operation["avd"].as_str().unwrap()));
    let with_done = |it: &Value| [events(it), vec![done.clone()]].concat();
    if is_named("the Mac's boot cannot be read")
        && old_code == "ADB_QUERY_FAILED"
        && new["result"] == json!({ "ok": { "done": true } })
        && with_done(old) == events(new)
        && new["records"] == old["records"]
    {
        return Some("a change of an AVD files no record, so the Mac's boot does not matter");
    }
    if new_code == "AVD_FOLDER_SHARED" {
        if old_code == "INVALID_ARGUMENT" && old["events"] == new["events"] {
            return Some("a folder that another AVD uses has its own error");
        }
        if is_named("the AVD has a second name")
            && old_code.is_null()
            && events(old) == with_done(new)
        {
            return Some("an AVD is not deleted if another one uses its folder");
        }
    }
    let recorded = scenario["records"].as_object().unwrap();
    if done.as_str().unwrap().starts_with("delete")
        && old_code.is_null()
        && new_code == "LEASE_RESERVED"
        && events(old) == with_done(new)
        && new["records"] == old["records"]
        && recorded
            .values()
            .any(|it| it["avd"] != operation["avd"] && it["path"] == "/avds/P.avd")
    {
        return Some("a folder that a record of another AVD is about is not deleted");
    }
    let refusals = [
        "ADB_QUERY_FAILED",
        "EMULATOR_ALREADY_RUNNING",
        "LEASE_CONFLICTING_RECORDS",
        "LEASE_HELD",
        "LEASE_RESERVED",
    ];
    let is_refusal = |code: &Value| refusals.iter().any(|refusal| code == refusal);
    if scenario["name"].as_str().unwrap().contains(MOVED)
        && is_refusal(old_code)
        && is_refusal(new_code)
        && old["events"] == new["events"]
        && (keeps_leases(scenario, new) || old["records"] == new["records"])
    {
        return Some("what uses the AVD is named before what is in the way of its new folder");
    }
    None
}

fn explain_beginning(scenario: &Value, old: &Value, new: &Value) -> Option<&'static str> {
    let changed = |path: &str, value: Value| {
        let mut old = old.clone();
        *old.pointer_mut(path)? = value;
        Some(old)
    };
    // Everything but the errors.
    let same_effect = ["records", "events", "markers", "clock"]
        .iter()
        .all(|part| old[part] == new[part]);
    let (old_code, new_code) = (&old["result"]["code"], &new["result"]["code"]);
    if changed("/records/P.json/replaces", Value::Null).as_ref() == Some(new) {
        return Some("a lease that was cleared first is not replaced");
    }
    // So its file does not keep a name in other letters either.
    let mut renamed = old.clone();
    let records = renamed["records"].as_object_mut().unwrap();
    if let Some(mut record) = records.remove("p.json") {
        record["replaces"] = Value::Null;
        if records.insert("P.json".into(), record).is_none() && renamed == *new {
            return Some("a lease that was cleared first is not replaced");
        }
    }
    if changed("/result/ok/reclaimed", LEASE.into()).as_ref() == Some(new)
        && scenario["records"]["P"]["state"] == "stopping"
    {
        return Some("a stopping lease that was cleared is named too");
    }
    if same_effect
        && old_code == "ADB_QUERY_FAILED"
        && new_code == "LEASE_BOOT_UNCONFIRMED"
        && new["result"]["details"]["recover"] == true
    {
        return Some("a stale lease on an emulator that hangs is for recover");
    }
    let excluded = &old["result"]["details"]["excluded"];
    let excludes = *excluded == json!([{ "avd": "P", "code": "ADB_QUERY_FAILED" }]);
    if same_effect
        && scenario["world"]["faults"][0] == "hostBoot"
        && excludes
        && new_code == "ADB_QUERY_FAILED"
    {
        return Some("no AVD is excluded when nothing is known about any");
    }
    if same_effect
        && scenario["records"]["P"]["kind"] == "ordinary"
        && ((old_code == "ADB_QUERY_FAILED" && new_code == "LEASE_RESERVED")
            || (excludes && new["result"]["details"]["excluded"] == json!([])))
    {
        return Some("a reservation is one, whatever its emulator does");
    }
    // What it saw first may have been noted.
    let noted = |record: &Value| {
        let mut record = normalize(record);
        if !record.is_object() {
            return record;
        }
        record["updatedAt"] = Value::Null;
        if record["launch"].is_object() {
            record["launch"]["registered"] = Value::Null;
        }
        record
    };
    let records = |outcome: &Value| outcome["records"].as_object().unwrap().clone();
    let is_new = |record: &Value| record["state"] == "failed" && record["launch"].is_null();
    let unchanged = keeps_leases(scenario, new)
        && records(new).iter().all(|(file, record)| {
            noted(record) == noted(&scenario["records"][file.strip_suffix(".json").unwrap()])
        });
    if old["events"] == new["events"]
        && unchanged
        && (old_code == new_code || old_code == "LEASE_HANDOFF_FAILED")
        && (records(old).values().any(is_new)
            || old_code == "LEASE_HANDOFF_FAILED"
            || scenario["world"]["faults"][0] == "hostBoot")
    {
        return Some("a lease that cannot begin changes nothing");
    }
    None
}

/// What each version did in some situations.
struct Outcomes {
    new: Vec<Value>,
    old: [Vec<Value>; 2],
}

const VERSIONS: [&str; 2] = ["0.4.0", "0.4.1"];

/// Uses half of the computer, whatever the number of tests that call this at once.
fn run_all(batch: &[Value]) -> Vec<Outcomes> {
    static ONE_BATCH: Mutex<()> = Mutex::new(());
    let _turn = ONE_BATCH.lock().unwrap_or_else(PoisonError::into_inner);
    let workers = std::thread::available_parallelism().map_or(2, |count| count.get().div_ceil(2));
    std::thread::scope(|scope| {
        let parts: Vec<_> = batch
            .chunks(batch.len().div_ceil(workers))
            .map(|part| {
                scope.spawn(|| Outcomes {
                    new: part.iter().map(simulation::run).collect(),
                    old: VERSIONS.map(|version| run_old(version, part)),
                })
            })
            .collect();
        let parts = parts.into_iter();
        parts.map(|part| part.join().unwrap()).collect()
    })
}

#[test]
fn deals_with_leases_as_the_published_versions_do() {
    compare(
        |add| scenarios(&operations(), &circumstances(), add),
        [11, 8],
    );
}

#[test]
fn begins_leases_as_the_published_versions_do() {
    compare(|add| beginnings(add), [16, 12]);
}

#[test]
fn reports_as_the_published_versions_do() {
    let mut circumstances = circumstances();
    circumstances.retain(|(name, _)| !name.contains("signals") && !name.contains("SIGTERM"));
    compare(
        |add| scenarios(&[json!({ "name": "status" })], &circumstances, add),
        [1, 1],
    );
}

/// Every record of a phone, with every way it can be connected, for every operation.
fn phone_scenarios(add: Add) {
    const PHONE: &str = "PHONE1";
    const WIFI: &str = "adb-PHONE1-ab cd._adb-tls-connect._tcp";
    let at = |seconds| Time::from_millis(NOW + seconds * 1000).to_string();
    let lease = |id: &str, expires: i64, host: &str| {
        json!({
            "schema": 2, "kind": "phone", "id": id, "phone": PHONE, "model": "Old name",
            "owner": { "label": "someone", "worktree": "/work", "host": host },
            "purpose": "a test", "acquiredAt": at(-60), "expiresAt": at(expires),
        })
    };
    let hold = |note: Value, ended: Value| {
        json!({
            "schema": 2, "kind": "hold", "phone": PHONE, "model": null, "note": note,
            "createdAt": at(-60), "endedLease": ended,
        })
    };
    let mut other = lease("00cc00cc", 600, "test-mac");
    other["phone"] = "phone1".into();
    let records = [
        ("no record", json!({})),
        ("a lease", json!({ PHONE: lease(LEASE, 600, "test-mac") })),
        (
            "an ending lease",
            json!({ PHONE: lease(LEASE, 15, "test-mac") }),
        ),
        (
            "an expired lease",
            json!({ PHONE: lease(LEASE, -1, "test-mac") }),
        ),
        (
            "a lease from another Mac",
            json!({ PHONE: lease(LEASE, 600, "another-mac") }),
        ),
        (
            "another lease",
            json!({ PHONE: lease("00cc00cc", 600, "test-mac") }),
        ),
        (
            "a hold",
            json!({ PHONE: hold(json!("mine"), json!(LEASE)) }),
        ),
        (
            "a hold of a free phone",
            json!({ PHONE: hold(Value::Null, Value::Null) }),
        ),
        ("a corrupt record", json!({ PHONE: "{" })),
        ("a lease in other letters", json!({ "phone1": other })),
    ];
    let phone = |serial: &str, changes: Value| {
        let mut phone = json!({
            "serial": serial, "hardware": PHONE, "model": "Model", "bootId": "phone-boot",
        });
        for (key, value) in changes.as_object().unwrap() {
            phone[key] = value.clone();
        }
        phone
    };
    let usb = |changes: Value| phone(PHONE, changes);
    let wifi = |changes: Value| phone(WIFI, changes);
    let connections = [
        ("nothing", json!([])),
        ("USB", json!([usb(json!({}))])),
        ("Wi-Fi", json!([wifi(json!({}))])),
        ("both", json!([usb(json!({})), wifi(json!({}))])),
        (
            "an offline cable",
            json!([usb(json!({ "state": "offline" }))]),
        ),
        (
            "Wi-Fi and an unauthorized cable",
            json!([usb(json!({ "state": "unauthorized" })), wifi(json!({}))]),
        ),
        (
            "Wi-Fi and a silent cable",
            json!([usb(json!({ "silent": true })), wifi(json!({}))]),
        ),
        ("a silent phone", json!([usb(json!({ "silent": true }))])),
        (
            "a twin",
            json!([usb(json!({})), wifi(json!({ "bootId": "other" }))]),
        ),
        (
            "both without a boot ID",
            json!([usb(json!({ "bootId": "" })), wifi(json!({ "bootId": "" }))]),
        ),
        (
            "one without a boot ID",
            json!([usb(json!({ "bootId": "" }))]),
        ),
        (
            "no hardware serial",
            json!([usb(json!({ "hardware": "" }))]),
        ),
        (
            "a bad hardware serial",
            json!([usb(json!({ "hardware": "../up" }))]),
        ),
        ("an emulator", json!([usb(json!({ "qemu": "1" }))])),
        ("a phone that says 0", json!([usb(json!({ "qemu": "0" }))])),
        ("no model", json!([usb(json!({ "model": "" }))])),
        (
            "a name that is another's serial",
            json!([usb(json!({ "hardware": "PHONE2" })), wifi(json!({}))]),
        ),
        (
            "another phone",
            json!([phone("PHONE2", json!({ "hardware": "PHONE2" }))]),
        ),
    ];
    let operations = [
        json!({ "name": "acquirePhone", "phone": PHONE }),
        json!({ "name": "acquirePhone", "phone": WIFI }),
        json!({ "name": "acquirePhone", "phone": PHONE, "reclaim": true }),
        json!({ "name": "acquirePhone", "phone": PHONE, "waitSeconds": 30 }),
        json!({ "name": "acquirePhone", "phone": PHONE, "waitSeconds": 30, "reclaim": true }),
        json!({ "name": "acquirePhone", "phone": "emulator-5554" }),
        json!({ "name": "checkPhone", "lease": LEASE }),
        json!({ "name": "checkPhone", "lease": LEASE, "serial": PHONE }),
        json!({ "name": "checkPhone", "lease": LEASE, "serial": WIFI }),
        json!({ "name": "renewPhone", "lease": LEASE }),
        json!({ "name": "releasePhone", "lease": LEASE }),
        json!({ "name": "hold", "phone": PHONE }),
        json!({ "name": "hold", "phone": WIFI, "note": "a note" }),
        json!({ "name": "unhold", "phone": PHONE }),
        json!({ "name": "unhold", "phone": WIFI }),
        json!({ "name": "status" }),
    ];
    let circumstances = [
        ("", json!({})),
        ("adb is down", json!({ "faults": ["adb"] })),
        ("the worktree is gone", json!({ "missing": ["/work"] })),
    ];
    let nothing = json!({ "processes": [], "emulators": [] });
    for (record, phones) in &records {
        for (connection, connected) in &connections {
            for (circumstance, changes) in &circumstances {
                for operation in &operations {
                    let mut world = world(&nothing, changes.clone());
                    world["phones"] = connected.clone();
                    add(json!({
                        "name": format!("{record} | {connection} | {circumstance}"),
                        "records": {}, "phones": phones, "world": world, "operation": operation,
                    }));
                }
            }
        }
    }
}

#[test]
fn leases_phones_as_the_published_versions_do() {
    compare(|add| phone_scenarios(add), [1, 1]);
}

/// How one of the older versions differs.
#[derive(Default)]
struct Differences {
    explained: BTreeMap<&'static str, usize>,
    unexplained: BTreeMap<String, Vec<String>>,
}

impl Differences {
    fn note(&mut self, version: &str, scenario: &Value, old: &Value, new: &Value) {
        let mut unexplained = |kind: String| {
            let cases = self.unexplained.entry(kind).or_default();
            cases.push(scenario["name"].to_string());
        };
        let lost = lost_details(scenario, old, new);
        let (old, new) = (essence(old), essence(new));
        if !lost.is_empty() {
            unexplained(format!("{} loses {lost:?}", old["result"]["code"]));
        }
        if old == new {
            return;
        }
        if let Some(reason) = explain(version, scenario, &old, &new) {
            *self.explained.entry(reason).or_default() += 1;
            return;
        }
        let mut found = Vec::new();
        differences("", &old, &new, &mut found);
        unexplained(format!("{} {}", scenario["operation"], found.join("; ")));
    }
}

/// Runs a batch in each version and notes how they differ.
fn compare_batch(batch: &[Value], all: &mut [Differences; 2]) {
    if batch.is_empty() {
        return;
    }
    let mut scenarios = batch.iter();
    for part in run_all(batch) {
        let [first, second] = &part.old;
        assert_eq!([first.len(), second.len()], [part.new.len(); 2]);
        for (index, new) in part.new.iter().enumerate() {
            let scenario = scenarios.next().unwrap();
            for ((differences, version), old) in all.iter_mut().zip(VERSIONS).zip(&part.old) {
                differences.note(version, scenario, &old[index], new);
            }
        }
    }
    assert!(scenarios.next().is_none());
}

/// `reasons` is how many reasons each version has to differ, over all situations.
fn compare(situations: impl FnOnce(Add), reasons: [usize; 2]) {
    let mut all = [Differences::default(), Differences::default()];
    let mut batch = Vec::new();
    let mut total = 0;
    situations(&mut |scenario| {
        batch.push(scenario);
        total += 1;
        if batch.len() == 2000 {
            compare_batch(&batch, &mut all);
            batch.clear();
        }
    });
    compare_batch(&batch, &mut all);
    let mut failures = String::new();
    for ((differences, version), reasons) in all.iter().zip(VERSIONS).zip(reasons) {
        let Differences {
            explained,
            unexplained,
        } = differences;
        let count: usize = unexplained.values().map(Vec::len).sum();
        let mut report = String::new();
        for (kind, cases) in unexplained {
            report += &format!("\n{kind}: {} cases\n", cases.len());
            for case in cases.iter().step_by((cases.len() / 4).max(1)).take(4) {
                report += &format!("  {case}\n");
            }
        }
        if count > 0 {
            failures += &format!("\n{version} differs in {count} of {total} situations:\n{report}");
        }
        println!("{version} differs on purpose: {explained:?}");
        // A reason that no longer occurs has to go. A share may lack a rare one.
        if everything() && explained.len() != reasons {
            failures += &format!("\n{version} has other reasons: {explained:?}\n");
        }
    }
    println!("{total} situations");
    assert!(failures.is_empty(), "{failures}");
}
