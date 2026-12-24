//! Records, and the emulators they may meet, for both sides of a comparison.

#![allow(dead_code, reason = "each test file uses part of this")]

use adbuddy_lease::records::Record;
use serde_json::{Value, json};

pub const NOW: i64 = 1_796_601_600_000; // 2026-12-07T00:00:00.000Z
pub const AT: &str = "2026-12-06T23:00:00.000Z";
pub const RECENT: &str = "2026-12-06T23:59:00.000Z";
pub const LATER: &str = "2026-12-07T01:00:00.000Z";
pub const QEMU: &str = "/sdk/emulator/qemu/darwin-aarch64/qemu-system-aarch64-headless";
pub const LEASE: &str = "00aa00aa";
/// The launcher ended and another process got its ID.
pub const SHARED: &str = "an emulator that shares its port";
pub const UNNAMED: &str = "an emulator that only adb knows by name";
pub const STRANGER: &str = "an emulator in a stranger's group";
/// As the Mac app starts emulators, so that each has its own name in the Dock.
pub const REPLACED_LAUNCHER: &str = "a launcher that became the emulator";

pub const LAUNCHER: u64 = 2000;
/// The emulator process of the launch, and one that something else started.
pub const LAUNCHED: u64 = 2001;
pub const ADOPTED: u64 = 3000;

pub fn identity(pid: u64) -> Value {
    json!({ "pid": pid, "startSec": 1_796_590_000, "startUsec": pid })
}

pub fn boot(number: u32) -> String {
    format!("0000000{number}-0000-4000-8000-000000000000")
}

pub fn session(pid: u64) -> Value {
    json!({ "bootId": boot(1), "process": identity(pid) })
}

pub fn process(pid: u64, pgid: u64, args: &str, path: &str) -> Value {
    let mut process = identity(pid);
    process["pgid"] = pgid.into();
    process["args"] = args.into();
    process["path"] = path.into();
    process
}

pub fn emulator(pid: u64) -> Value {
    json!({
        "serial": "emulator-5554", "avd": "P", "pid": pid, "bootId": boot(1), "marker": LEASE,
        "listed": true, "offline": false, "consoleDead": false, "guestHangs": false,
        "ignoresKill": false, "lingers": 0,
    })
}

pub fn launches() -> Vec<(&'static str, Value)> {
    let listed: Value =
        serde_json::from_str(include_str!("../../src/containment-allowlist.json")).unwrap();
    let listed = &listed["entries"][0];
    let seen = json!({
        "id": "00bb00bb", "mode": "lease", "pid": LAUNCHER, "pgid": LAUNCHER,
        "startSec": 1_796_590_000, "startUsec": LAUNCHER, "hostBoot": "BOOT",
        "launcher": { "path": "/sdk/emulator/emulator", "sha256": listed["launcherSha256"] },
        "qemu": { "path": QEMU, "sha256": listed["qemuSha256"] },
        "options": ["-no-snapshot"], "log": "/logs/P.log",
        "phase": "possibly-launched", "registered": true,
    });
    let with = |changes: Value| {
        let mut launch = seen.clone();
        for (key, value) in changes.as_object().unwrap() {
            launch[key] = value.clone();
        }
        launch
    };
    vec![
        ("adopted", Value::Null),
        ("seen launch", seen.clone()),
        ("unseen launch", with(json!({ "registered": false }))),
        (
            "contained launch",
            with(json!({ "registered": false, "options": listed["launchOptions"] })),
        ),
        (
            "changed launch",
            with(json!({
                "registered": false, "options": listed["launchOptions"],
                "qemu": { "path": "/changed", "sha256": listed["qemuSha256"] },
            })),
        ),
        (
            "launch before a restart of the Mac",
            with(json!({ "registered": false, "hostBoot": "OLD" })),
        ),
        (
            "refused launch",
            with(json!({ "registered": false, "phase": "identified" })),
        ),
        (
            "failed launch",
            with(json!({ "registered": false, "phase": "exec-failed" })),
        ),
        (
            "planned launch",
            with(json!({
                "registered": false, "phase": "intent",
                "pid": null, "pgid": null, "startSec": null, "startUsec": null,
            })),
        ),
    ]
}

/// Every kind and state of record, by a name that tells them apart.
pub fn records() -> Vec<(String, Value)> {
    let base = json!({
        "schema": 2, "avd": "P", "path": "/avds/P.avd", "endpoint": "tcp:127.0.0.1:5037",
        "note": null, "createdAt": AT, "updatedAt": AT,
    });
    let with = |parts: &[Value]| {
        let mut record = base.clone();
        for part in parts {
            for (key, value) in part.as_object().unwrap() {
                record[key] = value.clone();
            }
        }
        record
    };
    let place = json!({ "serial": "emulator-5554", "port": 5554 });
    let mut records = Vec::new();
    for (launch_name, launch) in launches() {
        let own = session(if launch.is_null() { ADOPTED } else { LAUNCHED });
        for (expiry_name, expires) in [("", LATER), ("expired ", RECENT)] {
            let lease = json!({
                "kind": "lease", "id": LEASE, "launch": launch, "purpose": "test",
                "owner": { "label": null, "worktree": "/work", "host": "test-mac" },
                "acquiredAt": AT, "expiresAt": expires, "pinned": false, "replaces": null,
            });
            for (name, state) in [
                (
                    "booting",
                    json!({ "state": "booting", "session": null, "expected": null }),
                ),
                ("ready", json!({ "state": "ready", "session": own })),
                (
                    "stopping",
                    json!({ "state": "stopping", "session": own, "stoppingSince": RECENT }),
                ),
                (
                    "unconfirmed stopping",
                    json!({ "state": "stopping", "session": null, "stoppingSince": AT }),
                ),
                ("failed", json!({ "state": "failed", "session": own })),
                (
                    "unconfirmed failed",
                    json!({ "state": "failed", "session": null }),
                ),
            ] {
                records.push((
                    format!("{expiry_name}{name} lease, {launch_name}"),
                    with(&[lease.clone(), place.clone(), state]),
                ));
            }
        }
        let ordinary = json!({ "kind": "ordinary", "id": "res-00aa00aa", "replaces": null });
        if launch.is_null() {
            for (name, boot_id) in [("", json!(boot(1))), ("hung ", Value::Null)] {
                let session = json!({ "bootId": boot_id, "process": identity(ADOPTED) });
                let state = json!({
                    "state": "stopping", "session": session, "launch": null,
                    "stoppingSince": RECENT,
                });
                records.push((
                    format!("{name}stopping reservation, {launch_name}"),
                    with(&[ordinary.clone(), place.clone(), state]),
                ));
            }
        } else {
            for (name, state) in [
                (
                    "fresh booting",
                    json!({ "state": "booting", "deadline": LATER }),
                ),
                (
                    "late booting",
                    json!({ "state": "booting", "deadline": RECENT }),
                ),
                ("failed", json!({ "state": "failed", "deadline": RECENT })),
                (
                    "stopping",
                    json!({ "state": "stopping", "deadline": RECENT, "stoppingSince": RECENT }),
                ),
            ] {
                let launch = json!({ "session": null, "launch": launch });
                records.push((
                    format!("{name} reservation, {launch_name}"),
                    with(&[ordinary.clone(), place.clone(), state, launch]),
                ));
            }
        }
    }
    let idle = json!({
        "kind": "idle", "id": "idle-00aa00aa", "state": "idle", "releasedBy": LEASE,
        "session": session(ADOPTED),
    });
    records.push(("idle".into(), with(&[idle, place])));
    for operation in ["create", "delete"] {
        for (name, helper, child) in [
            ("ended", 9001, 9002),
            ("running", ADOPTED, 9002),
            ("orphaned", 9001, ADOPTED),
        ] {
            let sdk = json!({
                "kind": "sdk", "id": "res-00aa00aa", "state": "writing",
                "operation": operation, "name": "P", "helper": identity(helper),
                "child": identity(child), "pgid": helper, "hostBoot": "BOOT",
            });
            records.push((format!("{name} SDK {operation}"), with(&[sdk])));
        }
    }
    // Some combinations are not records at all.
    records.retain(|(_, record)| Record::parse(record.to_string().as_bytes(), "P").is_ok());
    records
}

/// What runs. `pid` is the emulator process, which decides whose it is.
pub fn devices() -> Vec<(String, Value)> {
    let nothing = json!({ "processes": [], "emulators": [] });
    let launcher = process(
        LAUNCHER,
        LAUNCHER,
        "/sdk/emulator/emulator -avd P -port 5554",
        "/sdk/emulator/emulator",
    );
    let quiet = process(
        LAUNCHER,
        LAUNCHER,
        "/sdk/emulator/emulator",
        "/sdk/emulator/emulator",
    );
    let left = process(
        2002,
        LAUNCHER,
        "/sdk/emulator/helper",
        "/sdk/emulator/helper",
    );
    let mut devices = vec![
        ("nothing".into(), nothing.clone()),
        (
            "only the launcher".into(),
            json!({ "processes": [launcher], "emulators": [] }),
        ),
        (
            "only the launcher, without a name".into(),
            json!({ "processes": [quiet], "emulators": [] }),
        ),
        (
            "only something the launch left".into(),
            json!({ "processes": [left], "emulators": [] }),
        ),
    ];
    for (owner, pid) in [("launched", LAUNCHED), ("other", ADOPTED)] {
        let processes = if pid == LAUNCHED {
            json!([
                launcher,
                process(pid, LAUNCHER, &format!("{QEMU} -avd P -port 5554"), QEMU)
            ])
        } else {
            json!([process(pid, pid, &format!("{QEMU} @P"), QEMU)])
        };
        for (name, changes) in [
            ("", json!({})),
            ("rebooted ", json!({ "bootId": boot(2) })),
            ("hung ", json!({ "guestHangs": true })),
            ("offline ", json!({ "offline": true })),
            ("unlisted ", json!({ "listed": false })),
            ("mute ", json!({ "consoleDead": true })),
            ("stubborn ", json!({ "ignoresKill": true })),
            ("slow ", json!({ "lingers": 5_000 })),
            ("very slow ", json!({ "lingers": 60_000 })),
            ("unmarked ", json!({ "marker": "" })),
            ("moved ", json!({ "serial": "emulator-5556" })),
            ("renamed ", json!({ "avd": "Other" })),
        ] {
            let mut emulator = emulator(pid);
            for (key, value) in changes.as_object().unwrap() {
                emulator[key] = value.clone();
            }
            devices.push((
                format!("{name}{owner} emulator"),
                json!({ "processes": processes, "emulators": [emulator] }),
            ));
        }
    }
    // Process IDs are reused, and a group's ID with them.
    let mut stranger = process(LAUNCHER, LAUNCHER, "/bin/other", "/bin/other");
    stranger["startSec"] = 1_796_599_000.into();
    let member = process(
        LAUNCHED,
        LAUNCHER,
        &format!("{QEMU} -avd P -port 5554"),
        QEMU,
    );
    let mut moved = launcher.clone();
    moved["path"] = "/Applications/Named.app/qemu-system-aarch64".into();
    let mut adbuddy = emulator(LAUNCHER);
    adbuddy["pid"] = LAUNCHER.into();
    let mut second = emulator(ADOPTED);
    second["serial"] = "emulator-5556".into();
    let other = process(ADOPTED, ADOPTED, &format!("{QEMU} -avd P"), QEMU);
    let mut lookalike = emulator(4000);
    lookalike["consoleDead"] = true.into();
    let droidsim = process(
        4000,
        4000,
        "/Applications/DroidSim",
        "/Applications/DroidSim",
    );
    let mut unnamed = member.clone();
    unnamed["args"] = QEMU.into();
    let mut shared = emulator(LAUNCHED);
    shared["sharedWith"] = 4000.into();
    let mut hidden = member.clone();
    hidden["path"] = "/elsewhere/qemu-system-aarch64".into();
    for (name, processes, emulators) in [
        (
            "a stranger with the launcher's ID",
            json!([stranger]),
            json!([]),
        ),
        (
            STRANGER,
            json!([stranger, member]),
            json!([emulator(LAUNCHED)]),
        ),
        (
            "the emulator without its launcher",
            json!([member]),
            json!([emulator(LAUNCHED)]),
        ),
        (REPLACED_LAUNCHER, json!([moved]), json!([adbuddy])),
        (
            "an unexpected program from the launch",
            json!([launcher, hidden]),
            json!([emulator(LAUNCHED)]),
        ),
        (
            "two emulators of one AVD",
            json!([launcher, member, other]),
            json!([emulator(LAUNCHED), second]),
        ),
        (
            UNNAMED,
            json!([quiet, unnamed]),
            json!([emulator(LAUNCHED)]),
        ),
        (SHARED, json!([launcher, member, droidsim]), json!([shared])),
        (
            "a program that looks like an emulator",
            json!([droidsim]),
            json!([lookalike]),
        ),
    ] {
        devices.push((
            name.into(),
            json!({ "processes": processes, "emulators": emulators }),
        ));
    }
    devices
}

/// Several records or corrupt ones, which `records` has no place for.
pub fn crowds() -> Vec<(String, Value)> {
    let all = records();
    let find = |name: &str| all.iter().find(|(it, _)| it == name).unwrap().1.clone();
    let named = |mut record: Value, avd: &str, id: &str, replaces: Value| {
        record["avd"] = avd.into();
        record["id"] = id.into();
        if record["kind"] != "idle" {
            record["replaces"] = replaces;
        }
        record
    };
    let ready = find("ready lease, adopted");
    let old = find("expired ready lease, adopted");
    let idle = find("idle");
    let mut elsewhere = ready.clone();
    elsewhere["endpoint"] = "tcp:127.0.0.1:5038".into();
    let mut old_elsewhere = old.clone();
    old_elsewhere["endpoint"] = "tcp:127.0.0.1:5038".into();
    let mut moved = ready.clone();
    moved["path"] = "/avds/Moved.avd".into();
    let stopping = find("unconfirmed stopping lease, adopted");
    let mut foreign = find("ready lease, adopted");
    foreign["owner"]["host"] = "another-mac".into();
    let q = |record: &Value, replaces: Value| named(record.clone(), "Q", "00cc00cc", replaces);
    let idle_id = "idle-00aa00aa";
    vec![
        ("no record", json!({})),
        ("a corrupt record", json!({ "P": "{" })),
        (
            "a corrupt record under another name",
            json!({ "P": ready, "Q": "{" }),
        ),
        (
            "a corrupt record of another AVD",
            json!({ "P": ready, "Z": "{" }),
        ),
        (
            "two leases",
            json!({ "P": ready, "Q": q(&ready, Value::Null) }),
        ),
        (
            "a lease that replaced an old one",
            json!({ "P": old, "Q": q(&ready, json!(LEASE)) }),
        ),
        (
            "a lease that replaced a stopping one",
            json!({ "P": stopping, "Q": q(&ready, json!(LEASE)) }),
        ),
        ("a lease from another Mac", json!({ "P": foreign })),
        (
            "an old lease that replaced one",
            json!({ "P": ready, "Q": q(&old, json!(LEASE)) }),
        ),
        (
            "a lease that replaced an idle one",
            json!({ "P": idle, "Q": q(&ready, json!(idle_id)) }),
        ),
        (
            "another lease after an idle one",
            json!({ "P": idle, "Q": q(&ready, Value::Null) }),
        ),
        (
            "a lease under another name",
            json!({ "Q": named(ready.clone(), "Q", LEASE, Value::Null) }),
        ),
        (
            "a lease in other letters",
            json!({ "p": named(ready.clone(), "p", LEASE, Value::Null) }),
        ),
        ("a lease of another adb server", json!({ "P": elsewhere })),
        (
            "an old lease of another adb server",
            json!({ "P": old_elsewhere }),
        ),
        ("a lease of a folder that moved", json!({ "P": moved })),
    ]
    .into_iter()
    .map(|(name, records)| (name.to_owned(), records))
    .collect()
}

/// What becomes of an emulator that is started. Without changes, it boots in 20 seconds.
pub fn launch_plan(changes: &Value) -> Value {
    let mut started = emulator(0);
    started["marker"] = "".into();
    let mut plan = json!({
        "refused": false, "execFails": false, "becomes": false, "leaves": false,
        "listedAfter": 5_000, "bootedAfter": 20_000, "exitsAfter": null,
    });
    for (key, value) in changes.as_object().unwrap() {
        let place = if started.get(key).is_some() || key == "restartsAs" {
            &mut started
        } else {
            &mut plan
        };
        place[key] = value.clone();
    }
    plan["emulator"] = started;
    plan
}

pub fn world(device: &Value, changes: Value) -> Value {
    let listed: Value =
        serde_json::from_str(include_str!("../../src/containment-allowlist.json")).unwrap();
    let listed = &listed["entries"][0];
    let mut world = json!({
        "clock": NOW, "faults": [], "ignored": [], "missing": [], "sdkFilesWhole": false,
        "avdList": [{ "name": "P", "path": "/avds/P.avd", "api": 35, "form": "phone", "playStore": false }],
        "hashes": { "/sdk/emulator/emulator": listed["launcherSha256"], QEMU: listed["qemuSha256"] },
        "processes": device["processes"], "emulators": device["emulators"],
        "busyPorts": [], "launchPlan": launch_plan(&json!({})),
    });
    for (key, value) in changes.as_object().unwrap() {
        world[key] = value.clone();
    }
    world
}
