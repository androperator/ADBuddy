//! This crate and the published versions of the older tool, at work on the same leases at
//! the same time, each in a process of its own.
//!
//! The emulator, adb and the phone are stand-ins. They need what `old_engines.rs` needs, and
//! the console password that the first emulator on a Mac leaves in the home folder: the old
//! tool reads it there, and the stand-in accepts any.
#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

mod support;

use std::path::Path;
use std::process::Command;
use std::sync::atomic::Ordering;
use std::sync::mpsc::channel;

use adbuddy_core::avd_files::Built;
use serde_json::{Value, json};
use support::stand_ins::*;
use support::*;

const PHONE: &str = "R5CTEST1";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tool {
    New,
    Old(&'static str),
}

/// Each old version with this one, both ways round.
const PAIRS: [(Tool, Tool); 4] = [
    (Tool::New, Tool::Old("0.4.0")),
    (Tool::Old("0.4.0"), Tool::New),
    (Tool::New, Tool::Old("0.4.1")),
    (Tool::Old("0.4.1"), Tool::New),
];

impl Tool {
    fn begin(self, sdk: &Sdk, name: &str, request: &Value) -> Running {
        let mut command = match self {
            Self::New => driver(),
            Self::Old(version) => {
                let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/old-engines");
                assert!(
                    folder.join("node_modules/engine-0.4.1").exists(),
                    "run: npm ci --ignore-scripts --prefix {}",
                    folder.display()
                );
                let password = std::env::home_dir().unwrap();
                let password = password.join(".emulator_console_auth_token");
                assert!(password.exists(), "start any emulator once");
                let mut command = Command::new("node");
                command.arg(folder.join("engine.mjs")).arg(version);
                command
            }
        };
        Running::start(
            command
                .arg("operate")
                .arg(sdk.root.join("devices"))
                .arg(sdk.root.join("emulator/emulator"))
                .args([name, &request.to_string()])
                .env("ANDROID_AVD_HOME", sdk.root.join("avd"))
                .env("ANDROID_ADB_SERVER_PORT", sdk.adb_port.to_string())
                .env_remove("ADB_SERVER_SOCKET")
                .env_remove("ANDROID_ADB_SERVER_ADDRESS"),
        )
    }

    fn run(self, sdk: &Sdk, name: &str, request: &Value) -> Value {
        self.begin(sdk, name, request).json()
    }

    fn acquire(self, sdk: &Sdk) -> Running {
        self.begin(sdk, "acquire", &wanted(sdk))
    }
}

fn wanted(sdk: &Sdk) -> Value {
    json!({ "avd": sdk.avd, "port": sdk.port, "purpose": "test", "ttlSeconds": 600 })
}

fn lease_of(result: &Value) -> Value {
    assert!(result["ok"]["lease"].is_string(), "{result}");
    json!({ "lease": result["ok"]["lease"] })
}

fn and_stop(lease: &Value) -> Value {
    json!({ "lease": lease["lease"], "stop": true })
}

/// As if the lease's time were over.
fn expire(sdk: &Sdk) {
    let section = sdk.store.lock(LONG, None).unwrap();
    let mut record = sdk.record().unwrap();
    record["expiresAt"] = record["acquiredAt"].clone();
    let file = format!("devices/leases/{}.json", sdk.avd);
    std::fs::write(sdk.root.join(file), record.to_string()).unwrap();
    drop(section);
}

fn launches(sdk: &Sdk) -> usize {
    std::fs::read_dir(sdk.root.join("devices/logs"))
        .unwrap()
        .count()
}

/// What has to be so whenever nobody is at work: one record at most, for whatever runs, a
/// lock that is free, and the same story from every tool.
fn settle(sdk: &Sdk, others: &[Tool]) {
    wait_until_free(&sdk.store);
    let files = std::fs::read_dir(sdk.root.join("devices/leases")).unwrap();
    let files = files.count();
    assert!(files <= 1);
    assert!(sdk.android.emulator().is_none() || files == 1, "nobody's");
    agree(sdk, others);
}

fn agree(sdk: &Sdk, others: &[Tool]) -> Value {
    let brief = |tool: &Tool| {
        let status = tool.run(sdk, "status", &Value::Null)["ok"].clone();
        let avds = status["avds"].as_array().unwrap().iter();
        let avds: Vec<_> = avds
            .map(|avd| {
                json!([
                    avd["name"],
                    avd["state"],
                    avd["serial"],
                    avd["holder"]["lease"]
                ])
            })
            .collect();
        let phones = status["phones"].as_array().unwrap().iter();
        let phones: Vec<_> = phones
            .map(|it| {
                json!([
                    it["phone"],
                    it["state"],
                    it["serial"],
                    it["holder"]["lease"]
                ])
            })
            .collect();
        json!([avds, phones, status["orphans"], status["maintenance"]])
    };
    let mine = brief(&Tool::New);
    assert_eq!(mine[0].as_array().unwrap().len(), 1);
    for other in others {
        assert_eq!(brief(other), mine, "{other:?}");
    }
    mine
}

#[test]
fn only_one_of_two_gets_the_avd() {
    for (a, b) in PAIRS {
        let sdk = Sdk::new(BECOMES);
        for round in 1..=3 {
            let mut both = [a.acquire(&sdk), b.acquire(&sdk)];
            let results = both.each_mut().map(Running::json);
            let (won, lost): (Vec<_>, Vec<_>) =
                results.iter().partition(|result| result["code"].is_null());
            assert_eq!((won.len(), lost.len()), (1, 1), "{results:?}");
            assert_eq!(lost[0]["code"], "LEASE_HELD", "{results:?}");
            assert_eq!(launches(&sdk), round);
            settle(&sdk, &[a, b]);

            let lease = lease_of(won[0]);
            for tool in [a, b] {
                let checked = tool.run(&sdk, "check", &lease);
                assert_eq!(checked["ok"]["serial"], won[0]["ok"]["serial"], "{checked}");
            }
            let released = b.run(&sdk, "release", &and_stop(&lease));
            assert!(released["code"].is_null(), "{released}");
            assert_eq!(sdk.android.emulator(), None);
            settle(&sdk, &[a, b]);
        }
    }
}

#[test]
fn a_lease_that_the_other_releases_during_its_boot_is_gone() {
    for (a, b) in PAIRS {
        let sdk = Sdk::new(BECOMES);
        sdk.android.is_booted.store(false, Ordering::SeqCst);
        // 0.4.0 does not notice that its emulator has ended before this time is over.
        let mut request = wanted(&sdk);
        request["bootTimeoutSeconds"] = json!(30);
        let mut boots = a.begin(&sdk, "acquire", &request);
        wait_until("it runs", || sdk.android.emulator().is_some());
        let refused = b.run(&sdk, "acquire", &wanted(&sdk));
        assert_eq!(refused["code"], "LEASE_HELD", "{refused}");

        let lease = json!({ "lease": sdk.record().unwrap()["id"] });
        let released = b.run(&sdk, "release", &and_stop(&lease));
        assert!(released["code"].is_null(), "{released}");
        let ended = boots.json();
        assert_eq!(ended["code"], "LEASE_NOT_FOUND", "{a:?}: {ended}");
        assert_eq!(sdk.android.emulator(), None);
        assert_eq!(sdk.record(), None);
        settle(&sdk, &[a, b]);
    }
}

#[test]
fn what_a_killed_one_leaves_can_be_recovered_by_the_other() {
    for (a, b) in PAIRS {
        let sdk = Sdk::new(BECOMES);
        sdk.android.is_booted.store(false, Ordering::SeqCst);
        let mut boots = a.acquire(&sdk);
        wait_until("it runs", || sdk.android.emulator().is_some());
        boots.kill();
        let avd = json!({ "avd": sdk.avd });
        let refused = b.run(&sdk, "recover", &avd);
        assert_eq!(refused["code"], "LEASE_HELD", "{b:?}: {refused}");
        assert!(sdk.android.emulator().is_some());

        expire(&sdk);
        let recovered = b.run(&sdk, "recover", &avd);
        assert!(recovered["code"].is_null(), "{b:?}: {recovered}");
        assert_eq!(sdk.android.emulator(), None);
        assert_eq!(sdk.record(), None);
        settle(&sdk, &[a, b]);

        // Its port is free again too.
        sdk.android.is_booted.store(true, Ordering::SeqCst);
        let lease = lease_of(&b.run(&sdk, "acquire", &wanted(&sdk)));
        let released = a.run(&sdk, "release", &and_stop(&lease));
        assert!(released["code"].is_null(), "{released}");
    }
}

#[test]
fn a_lease_whose_maker_died_before_it_was_ready_never_looks_ready() {
    for (a, b) in PAIRS {
        let sdk = Sdk::new(BECOMES);
        let (heard, hears) = channel();
        *sdk.android.silence.lock().unwrap() = Some(("echo ", heard));
        let mut half_made = a.acquire(&sdk);
        hears.recv_timeout(LONG).expect("it writes a marker");
        // It holds the lock, and the other one waits for that.
        let mut waits = b.acquire(&sdk);
        waits.waits();
        assert!(is_locked(&sdk.store));
        half_made.kill();
        let refused = waits.json();
        assert_eq!(refused["code"], "LEASE_HELD", "{b:?}: {refused}");

        let record = sdk.record().unwrap();
        assert_eq!(record["state"], "booting");
        let lease = json!({ "lease": record["id"] });
        let checked = b.run(&sdk, "check", &lease);
        assert_eq!(checked["code"], "LEASE_NOT_READY", "{checked}");
        settle(&sdk, &[a, b]);
        let released = b.run(&sdk, "release", &and_stop(&lease));
        assert!(released["code"].is_null(), "{released}");
        assert_eq!(sdk.android.emulator(), None);
    }
}

#[test]
fn an_emulator_goes_from_one_to_the_other() {
    for (a, b) in PAIRS {
        let sdk = Sdk::new(BECOMES);
        let first = lease_of(&a.run(&sdk, "acquire", &wanted(&sdk)));
        let running = sdk.android.emulator();
        let released = a.run(&sdk, "release", &first);
        assert!(released["code"].is_null(), "{released}");
        settle(&sdk, &[a, b]);

        let adopted = b.run(&sdk, "acquire", &wanted(&sdk));
        let second = lease_of(&adopted);
        assert_eq!(adopted["ok"]["adopted"], true);
        assert_eq!(sdk.android.emulator(), running);
        let old = a.run(&sdk, "check", &first);
        assert_eq!(old["code"], "LEASE_NOT_FOUND", "{old}");
        let checked = b.run(&sdk, "check", &second);
        assert!(checked["code"].is_null(), "{checked}");
        settle(&sdk, &[a, b]);

        // Whoever did not make the lease can start its emulator again too.
        let restarted = a.run(&sdk, "restart", &second);
        assert!(restarted["code"].is_null(), "{restarted}");
        assert_ne!(sdk.android.emulator(), running);
        let checked = b.run(&sdk, "check", &second);
        assert!(checked["code"].is_null(), "{checked}");
        settle(&sdk, &[a, b]);
    }
}

#[test]
fn a_start_without_a_lease_keeps_the_other_away() {
    // Such a start takes the first port that is free, so for a moment this uses a port that
    // real emulators use too.
    let turn = turn("first-port");
    turn.lock().unwrap();
    for (a, b) in PAIRS {
        let sdk = Sdk::new(BECOMES);
        sdk.android.is_booted.store(false, Ordering::SeqCst);
        let mut starts = a.begin(
            &sdk,
            "startOrdinary",
            &json!({ "name": sdk.avd, "headless": true }),
        );
        wait_until("it runs", || sdk.android.emulator().is_some());
        let refused = b.run(&sdk, "acquire", &wanted(&sdk));
        let codes = ["LEASE_RESERVED", "LEASE_RUNNING_UNLEASED"];
        assert!(
            codes.iter().any(|code| refused["code"] == *code),
            "{refused}"
        );
        let running = sdk.android.emulator();
        sdk.android.is_booted.store(true, Ordering::SeqCst);
        let started = starts.json();
        assert!(started["code"].is_null(), "{a:?}: {started}");
        assert_eq!(sdk.android.emulator(), running);
        assert_eq!(launches(&sdk), 1);
        assert_eq!(agree(&sdk, &[a, b])[0][0][1], "unleased-running");
    }
}

#[test]
fn a_phone_is_leased_and_held_between_them() {
    for (a, b) in PAIRS {
        let sdk = Sdk::new(BECOMES);
        sdk.android.phones.lock().unwrap().push(PHONE.into());
        let wanted = json!({ "phone": PHONE, "purpose": "test" });
        let lease = lease_of(&a.run(&sdk, "acquirePhone", &wanted));
        let refused = b.run(&sdk, "acquirePhone", &wanted);
        assert_eq!(refused["code"], "LEASE_HELD", "{refused}");
        for tool in [a, b] {
            let checked = tool.run(&sdk, "checkPhone", &lease);
            assert_eq!(checked["ok"]["serial"], PHONE, "{checked}");
        }
        settle(&sdk, &[a, b]);

        let held = b.run(&sdk, "holdPhone", &json!({ "phone": PHONE }));
        assert!(held["code"].is_null(), "{held}");
        let checked = a.run(&sdk, "checkPhone", &lease);
        assert_eq!(checked["code"], "PHONE_ON_HOLD", "{checked}");
        settle(&sdk, &[a, b]);
        let back = a.run(&sdk, "unholdPhone", &json!({ "phone": PHONE }));
        assert!(back["code"].is_null(), "{back}");
        // Both have found the phone before either can take it.
        let section = sdk.store.lock(LONG, None).unwrap();
        let mut both = [
            a.begin(&sdk, "acquirePhone", &wanted),
            b.begin(&sdk, "acquirePhone", &wanted),
        ];
        both.iter_mut().for_each(Running::waits);
        drop(section);
        let results = both.each_mut().map(Running::json);
        let won = results.iter().filter(|it| it["code"].is_null()).count();
        let lost = results.iter().filter(|it| it["code"] == "LEASE_HELD");
        assert_eq!((won, lost.count()), (1, 1), "{results:?}");
        settle(&sdk, &[a, b]);
    }
}

#[test]
fn maintenance_stops_the_other_from_beginning_but_not_from_ending() {
    for (a, b) in PAIRS {
        let sdk = Sdk::new(BECOMES);
        let lease = lease_of(&b.run(&sdk, "acquire", &wanted(&sdk)));
        a.run(&sdk, "maintenance", &json!("on"));
        settle(&sdk, &[a, b]);
        let refused = b.run(&sdk, "acquire", &wanted(&sdk));
        assert_eq!(refused["code"], "LEASE_MAINTENANCE", "{refused}");
        let released = b.run(&sdk, "release", &and_stop(&lease));
        assert!(released["code"].is_null(), "{released}");
        b.run(&sdk, "maintenance", &json!("off"));
        lease_of(&a.run(&sdk, "acquire", &wanted(&sdk)));
    }
}

#[test]
fn a_lease_that_the_other_renews_during_its_boot_stays_renewed() {
    for (a, b) in PAIRS {
        let sdk = Sdk::new(BECOMES);
        sdk.android.is_booted.store(false, Ordering::SeqCst);
        let mut boots = a.acquire(&sdk);
        wait_until("it runs", || sdk.android.emulator().is_some());
        let lease = sdk.record().unwrap()["id"].clone();
        let request = json!({ "lease": lease, "ttlSeconds": 7200 });
        let renewed = b.run(&sdk, "renew", &request);
        assert!(renewed["code"].is_null(), "{renewed}");
        sdk.android.is_booted.store(true, Ordering::SeqCst);
        let acquired = boots.json();
        assert_eq!(lease_of(&acquired)["lease"], lease);
        // It was made for ten minutes.
        let left = acquired["ok"]["expiresInSeconds"].as_i64().unwrap();
        assert!(left > 3600, "{acquired}");
        settle(&sdk, &[a, b]);
    }
}

#[test]
fn an_avd_that_the_old_one_leases_meanwhile_is_not_replaced() {
    for version in ["0.4.0", "0.4.1"] {
        let old = Tool::Old(version);
        let sdk = Sdk::new(BECOMES);
        let config = sdk.root.join(format!("avd/{}.avd/config.ini", sdk.avd));
        let replace = |text: &str, meanwhile: &dyn Fn()| {
            sdk.engine().create_avd(&sdk.avd, true, |home, name| {
                let built = Built::begin(home, name).unwrap();
                let folder = std::fs::read_dir(home).unwrap().find_map(|entry| {
                    let path = entry.unwrap().path();
                    let name = path.file_name().unwrap().to_str().unwrap().to_owned();
                    name.starts_with(".adbuddy-new-").then_some(path)
                });
                let folder = folder.unwrap();
                let content = folder.join(format!("{name}.avd"));
                std::fs::create_dir(&content).unwrap();
                std::fs::write(content.join("config.ini"), text).unwrap();
                std::fs::write(folder.join(format!("{name}.ini")), "a=new").unwrap();
                meanwhile();
                Ok(built)
            })
        };
        replace("new=1", &|| ()).unwrap();
        assert_eq!(std::fs::read_to_string(&config).unwrap(), "new=1");

        let refused = replace("new=2", &|| {
            lease_of(&old.run(&sdk, "acquire", &wanted(&sdk)));
        });
        assert_eq!(refused.unwrap_err().code(), adbuddy_lease::Code::LeaseHeld);
        assert_eq!(std::fs::read_to_string(&config).unwrap(), "new=1");
        let left = std::fs::read_dir(sdk.root.join("avd")).unwrap().count();
        assert_eq!(left, 2, "only the AVD and its `.ini`");
        settle(&sdk, &[old]);
    }
}
