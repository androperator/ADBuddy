//! What the records alone say has to agree with what `status` and `recover` find out.
#![cfg(target_os = "macos")]

#[path = "support/simulation.rs"]
mod simulation;
#[path = "support/situations.rs"]
mod situations;

use serde_json::{Value, json};
use situations::{crowds, devices, records, world};

fn run(records: &Value, device: &Value, changes: &Value, operation: Value) -> Value {
    let outcome = simulation::run(&json!({
        "records": records, "world": world(device, changes.clone()), "operation": operation,
    }));
    outcome["result"].clone()
}

/// Each run has a folder of its own.
fn names(entry: &Value) -> Vec<String> {
    let files = entry["recordFiles"].as_array().unwrap().iter();
    let name = |file: &Value| {
        file.as_str()
            .unwrap()
            .rsplit('/')
            .next()
            .unwrap()
            .to_owned()
    };
    files.map(name).collect()
}

#[test]
fn agrees_with_status_and_recover() {
    let circumstances = [
        json!({}),
        json!({ "missing": ["/work"] }),
        json!({ "avdList": [
            { "name": "P", "path": "/avds/P.avd", "api": 35, "form": "phone", "playStore": false },
            { "name": "Q", "path": "/avds/P.avd", "api": 35, "form": "phone", "playStore": false },
        ] }),
        json!({ "avdList": [{ "name": "Q", "path": "/avds/P.avd", "api": 35, "form": "phone", "playStore": false }] }),
    ];
    let singles = records().into_iter();
    let singles = singles.map(|(name, record)| (name, json!({ "P": record })));
    let mut seen = std::collections::BTreeSet::new();
    for (name, records) in singles.chain(crowds()) {
        for (device_name, device) in devices().iter().take(3) {
            for changes in &circumstances {
                let about = format!("{name} | {device_name} | {changes}");
                let ask = |operation| run(&records, device, changes, operation);
                let marks = ask(json!({ "name": "marks" }))["ok"].clone();
                let status = ask(json!({ "name": "status" }))["ok"].clone();
                assert_eq!(
                    marks.as_array().map(Vec::len),
                    status["avds"].as_array().map(Vec::len),
                    "{about}"
                );
                for (mark, avd) in marks.as_array().unwrap().iter().zip(
                    status["avds"]
                        .as_array()
                        .unwrap_or_else(|| panic!("{about}: {status}")),
                ) {
                    if mark.is_null() {
                        let free = ["free", "idle", "unleased-running"];
                        assert!(
                            free.contains(&avd["state"].as_str().unwrap()),
                            "{about}: {avd}"
                        );
                        continue;
                    }
                    assert_eq!(mark["state"], avd["state"], "{about}");
                    assert_eq!(names(mark), names(avd), "{about}");
                    for part in ["owner", "purpose", "expiresAt", "staleReason"] {
                        let expected = &avd["holder"][part];
                        if avd["holder"]["kind"] == "lease" {
                            assert_eq!(mark["holder"][part], *expected, "{about}");
                        }
                    }
                    let recover = ask(json!({ "name": "recover", "avd": avd["name"] }));
                    let entries = recover["ok"]["records"].as_array();
                    let entries = entries.or(recover["details"]["records"].as_array());
                    let entries = entries.unwrap_or_else(|| panic!("{about}: {recover}"));
                    let is_recoverable = mark["recoverable"] == true;
                    let left_alone = ["LEASE_HELD", "LEASE_RESERVED", "LEASE_CORRUPT_RECORD"];
                    let is_as_told = |entry: &Value| {
                        let is_left =
                            left_alone.contains(&entry["code"].as_str().unwrap_or_default());
                        // What has ended by itself goes in any case. Records cannot tell.
                        let was_over =
                            entry["action"] == "removed" && entry["signaled"] == json!([]);
                        if is_recoverable {
                            !is_left
                        } else {
                            is_left || was_over
                        }
                    };
                    let agrees = if is_recoverable {
                        entries.iter().any(is_as_told)
                    } else {
                        entries.iter().all(is_as_told)
                    };
                    assert!(agrees, "{about}: {mark} {recover}");
                    seen.insert(format!(
                        "{} {is_recoverable}",
                        mark["state"].as_str().unwrap()
                    ));
                }
            }
        }
    }
    let expected = [
        "corrupt false",
        "corrupt true",
        "leased false",
        "reserved false",
        "reserved true",
        "stale true",
        "stopping false",
        "stopping true",
    ];
    assert_eq!(seen.into_iter().collect::<Vec<_>>(), expected);
}
