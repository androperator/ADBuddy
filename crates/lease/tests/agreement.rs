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

use serde_json::{Value, json};
use situations::*;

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
fn is_asked_for(name: &str) -> bool {
    std::env::var("ADBUDDY_EVERY_SITUATION").is_ok_and(|part| name.contains(&part))
}

fn hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn scenarios() -> Vec<Value> {
    let circumstances = [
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
    ];
    let mut scenarios = Vec::new();
    let singles = records()
        .into_iter()
        .map(|(name, record)| (name, json!({ "P": record })));
    for (record_name, records) in crowds().into_iter().chain(singles) {
        let crowd = records
            .get("P")
            .is_none_or(|record| record["kind"].is_null())
            || records.as_object().unwrap().len() > 1;
        for (device_name, device) in devices() {
            for (circumstance, changes) in &circumstances {
                for operation in operations() {
                    // Only a lease can be named by its ID.
                    if operation["name"] != "recover" && !crowd && records["P"]["kind"] != "lease" {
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
                    scenarios.push(json!({
                        "name": name,
                        "records": records,
                        "world": world(&device, changes.clone()),
                        "operation": operation,
                    }));
                }
            }
        }
    }
    scenarios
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
                    ("file", Value::String(path)) => path.rsplit('/').next().unwrap().into(),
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
        outcome["result"]["details"] =
            json!({ "records": details.get("records"), "recover": recover });
    }
    if let Some(ok) = outcome["result"]["ok"].as_object_mut() {
        // Version 0.4.0 does not return it.
        ok.remove("bootId");
    }
    outcome
}

/// Fields of an error that callers may rely on, which the new one does not have.
fn lost_details(scenario: &Value, old: &Value, new: &Value) -> Vec<String> {
    // With two reasons for the same code, each may name another one.
    let two_reasons = scenario["world"]["faults"][0] == "hostBoot";
    if old["result"]["code"] != new["result"]["code"] || two_reasons {
        return Vec::new();
    }
    let details = |outcome: &Value| outcome["result"]["details"].as_object().cloned();
    let new = details(new).unwrap_or_default();
    let mut lost: Vec<_> = details(old).unwrap_or_default().into_iter().collect();
    // The message has the IDs of the processes.
    lost.retain(|(name, _)| !new.contains_key(name) && name != "listeners");
    lost.into_iter().map(|(name, _)| name).collect()
}

/// What differs, as `path: old -> new`.
fn differences(path: &str, old: &Value, new: &Value, found: &mut Vec<String>) {
    match (old, new) {
        _ if old == new => {}
        (Value::Object(a), Value::Object(b)) => {
            let keys: std::collections::BTreeSet<_> = a.keys().chain(b.keys()).collect();
            for key in keys {
                differences(&format!("{path}/{key}"), &old[key], &new[key], found);
            }
        }
        _ if path.ends_with(".json") => {
            let state = |record: &Value| match record["state"].as_str() {
                Some(state) => state.to_owned(),
                None => "none".into(),
            };
            found.push(format!("{path}: {} -> {}", state(old), state(new)));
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
    let stops = operation["stop"] == true;
    let recovers = operation["name"] == "recover";
    let could_not_tell = old["result"]["code"] == "ADB_QUERY_FAILED";
    let idle_before = old["events"] == json!([]);
    let without_time = |outcome: &Value| {
        let mut outcome = outcome.clone();
        outcome["clock"] = Value::Null;
        for record in outcome["records"].as_object_mut().unwrap().values_mut() {
            if let Some(record) = record.as_object_mut() {
                record.remove("updatedAt");
            }
        }
        outcome
    };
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
    let same_records = without_time(new)["records"] == without_time(old)["records"];
    let is_cleared = new["records"] == json!({}) && !new["result"]["ok"].is_null();
    let is_kept = new["records"]["P.json"]["state"] == "stopping"
        && new["result"]["code"] == "LEASE_NOT_GONE";
    // The lease that was asked for, whatever its file is called and what lies beside it.
    let lease = filed(new, LEASE);
    let is_released = lease.is_none() && !new["result"]["ok"].is_null();
    let is_stopping = lease.is_some_and(|lease| lease["state"] == "stopping")
        && new["result"]["code"] == "LEASE_NOT_GONE";
    if stops
        && fault("clearMarker")
        && could_not_tell
        && idle_before
        && new["events"] == json!(["kill emulator-5554"])
        && (is_released || is_stopping)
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
        && !old["result"]["ok"].is_null()
        && new["events"] == old["events"]
        && is_kept
    {
        return Some("an emulator that adb still lists keeps a deleted AVD's record");
    }
    if named(UNNAMED)
        && scenario["world"]["avdList"][0]["name"] == "Q"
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
    if version == "0.4.0" && scenario["name"].as_str().unwrap().contains(STRANGER) {
        // It takes the emulator for the launch's own, so it may stop it or forget the record.
        let stops_less = new["events"] == json!([]) || new["events"] == old["events"];
        let keeps_record = new["records"] != json!({}) || without_time(old)["records"] == json!({});
        return (stops_less && keeps_record).then_some("0.4.0 trusts a reused process ID");
    }
    None
}

/// The old version takes the AVD for one that nothing runs, and removes its records. So the
/// new one may keep some of them, and say why, or end the launch that is still there.
fn sees_renamed_emulator(scenario: &Value, old: &Value, new: &Value) -> bool {
    let is_launch_ended = scenario["records"]["P"]["launch"]["phase"] == "exec-failed"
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
        return only_keeps_more
            && new["events"] == json!([])
            && codes.iter().any(|code| new["result"]["code"] == *code);
    }
    // Otherwise only the words for how a record went may differ.
    let without_words = |outcome: &Value| {
        let mut result = outcome["result"].clone();
        for part in ["ok", "details"] {
            for entry in result[part]["records"].as_array_mut().into_iter().flatten() {
                if ["removed", "discarded", "stopped"]
                    .iter()
                    .any(|it| entry["action"] == *it)
                {
                    entry["action"] = "gone".into();
                    entry["signaled"] = Value::Null;
                }
            }
        }
        result
    };
    before == after && without_words(old) == without_words(new)
}

/// Splits the work, because there are thousands of situations.
fn in_parallel<T: Send>(scenarios: &[Value], run: impl Fn(&[Value]) -> Vec<T> + Sync) -> Vec<T> {
    let workers = std::thread::available_parallelism().map_or(4, |count| count.get().min(8));
    std::thread::scope(|scope| {
        let parts: Vec<_> = scenarios
            .chunks(scenarios.len().div_ceil(workers))
            .map(|part| scope.spawn(|| run(part)))
            .collect();
        parts
            .into_iter()
            .flat_map(|part| part.join().unwrap())
            .collect()
    })
}

#[test]
fn does_what_the_published_versions_do() {
    let scenarios = scenarios();
    let new = in_parallel(&scenarios, |part| {
        part.iter().map(simulation::run).collect()
    });
    let mut failures = String::new();
    for version in ["0.4.0", "0.4.1"] {
        let old = in_parallel(&scenarios, |part| run_old(version, part));
        assert_eq!(old.len(), scenarios.len());
        let mut explained: BTreeMap<&str, usize> = BTreeMap::new();
        let mut unexplained: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for ((scenario, old), new) in scenarios.iter().zip(&old).zip(&new) {
            let lost = lost_details(scenario, old, new);
            let (old, new) = (essence(old), essence(new));
            if !lost.is_empty() {
                unexplained
                    .entry(format!("{} loses {lost:?}", old["result"]["code"]))
                    .or_default()
                    .push(scenario["name"].to_string());
            }
            if old == new {
                continue;
            }
            if let Some(reason) = explain(version, scenario, &old, &new) {
                *explained.entry(reason).or_default() += 1;
                continue;
            }
            let mut found = Vec::new();
            differences("", &old, &new, &mut found);
            unexplained
                .entry(format!("{} {}", scenario["operation"], found.join("; ")))
                .or_default()
                .push(scenario["name"].to_string());
        }
        let count: usize = unexplained.values().map(Vec::len).sum();
        let mut report = String::new();
        for (kind, cases) in &unexplained {
            report += &format!("\n{kind}: {} cases\n", cases.len());
            for case in cases.iter().step_by((cases.len() / 4).max(1)).take(4) {
                report += &format!("  {case}\n");
            }
        }
        if count > 0 {
            failures += &format!(
                "\n{version} differs in {count} of {} situations:\n{report}",
                scenarios.len()
            );
        }
        // A reason that no longer occurs has to go. A share may lack a rare one.
        let reasons = if version == "0.4.0" { 10 } else { 7 };
        if everything() && explained.len() != reasons {
            failures += &format!("\n{version} has other reasons: {explained:?}\n");
        }
    }
    assert!(failures.is_empty(), "{failures}");
}
