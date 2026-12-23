//! Runs beside the published versions of the tool that shares the lease files.
//!
//! They need Node, Apple silicon, and once: `npm ci` in `tests/old-engines`.
#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

mod support;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use adbuddy_lease::host;
use adbuddy_lease::records::{PhoneRecord, Record};
use adbuddy_lease::store::{LOCK_WAIT, Store};
use base64::Engine;
use serde_json::{Map, Value, json};
use support::*;

const VERSIONS: [&str; 2] = ["0.4.0", "0.4.1"];

fn engine(version: &str) -> Command {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/old-engines");
    assert!(
        folder.join("node_modules/engine-0.4.1").exists(),
        "run: npm ci --ignore-scripts --prefix {}",
        folder.display()
    );
    let mut command = Command::new("node");
    command.arg(folder.join("engine.mjs")).arg(version);
    command
}

/// Runs an old engine to its end, and returns the line it printed, if any.
fn ask(version: &str, args: &[&str], input: &Value) -> Value {
    let mut child = engine(version)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let input = input.to_string();
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let output = child.wait_with_output().unwrap();
    let _ = writer.join().unwrap();
    assert!(output.status.success(), "{version} {args:?} failed");
    if output.stdout.is_empty() {
        return Value::Null;
    }
    serde_json::from_slice(&output.stdout).unwrap()
}

fn try_lock(version: &str, root: &Path) -> String {
    let answer = ask(version, &["try", root.to_str().unwrap()], &Value::Null);
    answer.as_str().unwrap().to_owned()
}

/// One valid record of every kind and state, with whether it is a phone's.
fn samples() -> Vec<(bool, Value)> {
    let samples = ask("0.4.1", &["samples"], &Value::Null);
    let of = |kind: &str| samples[kind].as_array().unwrap().clone();
    of("avd")
        .into_iter()
        .map(|record| (false, record))
        .chain(of("phone").into_iter().map(|record| (true, record)))
        .collect()
}

fn name(phone: bool) -> &'static str {
    if phone { "R5CTEST1" } else { "Pixel_9" }
}

/// What this crate makes of a file: the record as it would write it, or why it is corrupt.
fn judge(phone: bool, name: &str, text: &[u8]) -> Result<Value, String> {
    if phone {
        PhoneRecord::parse(text, name).map(|record| record.to_json())
    } else {
        Record::parse(text, name).map(|record| record.to_json())
    }
}

struct Case {
    phone: bool,
    name: String,
    text: Vec<u8>,
}

/// What each old version makes of the files, in the same form as [`judge`].
fn judge_old(version: &str, cases: &[Case]) -> Vec<Result<Value, String>> {
    let input = cases
        .iter()
        .map(|case| {
            json!({
                "phone": case.phone,
                "name": case.name,
                "text": base64::engine::general_purpose::STANDARD.encode(&case.text),
            })
        })
        .collect();
    let verdicts = ask(version, &["judge"], &Value::Array(input));
    let verdicts = verdicts.as_array().unwrap();
    assert_eq!(verdicts.len(), cases.len());
    verdicts
        .iter()
        .map(|verdict| match verdict["valid"].as_bool() {
            Some(true) => Ok(verdict["record"].clone()),
            _ => Err(verdict["reason"].as_str().unwrap().to_owned()),
        })
        .collect()
}

/// Every record that differs from `value` in one place.
fn variations(value: &Value) -> Vec<Value> {
    let replacements = [
        Value::Null,
        json!(true),
        json!(false),
        json!(0),
        json!(1),
        json!(-1),
        json!(1.5),
        json!(999_999),
        json!(1_000_000),
        json!((1u64 << 53) - 1),
        json!(1u64 << 53),
        json!(""),
        json!("x"),
        json!("0"),
        json!("0123abcd"),
        json!("0123ABCD"),
        json!("0123abcd0"),
        json!("res-0123abcd"),
        json!("idle-0123abcd"),
        json!("/x"),
        json!("emulator-"),
        json!("emulator-5556"),
        json!("emulator-5556x"),
        json!("pIXEL_9"),
        json!("r5CTEST1"),
        json!("c".repeat(64)),
        json!("C".repeat(64)),
        json!("2026-12-24T01:02:03.004+00:00"),
        json!([]),
        json!(["a", 1]),
        json!({}),
        // Every word that means something in some record.
        json!("lease"),
        json!("idle"),
        json!("ordinary"),
        json!("sdk"),
        json!("phone"),
        json!("hold"),
        json!("booting"),
        json!("ready"),
        json!("stopping"),
        json!("failed"),
        json!("writing"),
        json!("create"),
        json!("replace"),
        json!("delete"),
        json!("intent"),
        json!("identified"),
        json!("granted"),
        json!("exec-failed"),
        json!("possibly-launched"),
    ];
    let mut out: Vec<Value> = replacements.to_vec();
    match value {
        Value::Object(fields) => {
            let mut extra = fields.clone();
            extra.insert("extra".into(), Value::Null);
            out.push(extra.into());
            for (key, field) in fields {
                let mut without = fields.clone();
                without.remove(key);
                out.push(without.into());
                for changed in variations(field) {
                    let mut fields: Map<String, Value> = fields.clone();
                    fields.insert(key.clone(), changed);
                    out.push(fields.into());
                }
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                for changed in variations(item) {
                    let mut items = items.clone();
                    items[index] = changed;
                    out.push(items.into());
                }
            }
        }
        _ => {}
    }
    out
}

#[test]
fn every_kind_of_record_is_valid_here_and_there() {
    let samples = samples();
    assert_eq!(samples.len(), 18);
    let cases: Vec<Case> = samples
        .iter()
        .map(|(phone, record)| Case {
            phone: *phone,
            name: name(*phone).into(),
            // As this crate would write it.
            text: judge(*phone, name(*phone), record.to_string().as_bytes())
                .unwrap()
                .to_string()
                .into(),
        })
        .collect();
    for version in VERSIONS {
        for ((_, sample), verdict) in samples.iter().zip(judge_old(version, &cases)) {
            assert_eq!(verdict.as_ref(), Ok(sample), "{version}");
        }
    }
}

#[test]
fn changed_records_get_the_same_verdict_here_and_there() {
    let mut cases = Vec::new();
    for (phone, sample) in samples() {
        for changed in variations(&sample) {
            cases.push(Case {
                phone,
                name: name(phone).into(),
                text: changed.to_string().into(),
            });
        }
        let text = sample.to_string();
        for name in ["pixel_9", "Other", "r5ctest1", "a b", "", &"a".repeat(65)] {
            cases.push(Case {
                phone,
                name: name.into(),
                text: text.clone().into(),
            });
        }
    }
    let ours: Vec<_> = cases
        .iter()
        .map(|case| judge(case.phone, &case.name, &case.text))
        .collect();
    let valid = ours.iter().filter(|verdict| verdict.is_ok()).count();
    // Neither answer may win by never being tested.
    assert!(cases.len() > 10_000, "{}", cases.len());
    assert!(valid > 500, "{valid}");
    for version in VERSIONS {
        for ((case, ours), old) in cases.iter().zip(&ours).zip(judge_old(version, &cases)) {
            let same = match (ours, &old) {
                (Ok(ours), Ok(old)) => ours == old,
                (Err(_), Err(_)) => true,
                _ => false,
            };
            let text = String::from_utf8_lossy(&case.text);
            assert!(
                same,
                "{version}, {}: {text}\nhere {ours:?}\nthere {old:?}",
                case.name
            );
        }
    }
}

/// The only files on which they differ. No tool writes any of these, and refusing them
/// blocks a device instead of guessing.
#[test]
fn known_differences_are_only_refusals() {
    let sample = samples()[3].1.to_string();
    let with = |from: &str, to: &str| {
        let text = sample.replacen(from, to, 1);
        assert_ne!(text, sample, "{from} is not there");
        text.into_bytes()
    };
    let at = "\"createdAt\":\"2026-12-24T01:02:03.004Z\"";
    let mut invalid_utf8 = with("a \\\"test", "@");
    let position = invalid_utf8.iter().position(|byte| *byte == b'@').unwrap();
    invalid_utf8[position] = 0xff;
    let refused_here = [
        with(at, "\"createdAt\":\"2026-12-24T01:02:03Z\""),
        with(at, "\"createdAt\":\"24 Dec 2026 Z\""),
        with("\"port\":5554", "\"port\":5554.0"),
        with("\"port\":5554", "\"port\":5.554e3"),
        with("a \\\"test", "\\ud83d"),
        invalid_utf8,
    ];
    let same = [
        (true, with("\"port\":5554", "\"port\":1,\"port\":5554")),
        (true, with("\"port\":5554", "\"port\":70000")),
        (false, [b"\xef\xbb\xbf", sample.as_bytes()].concat()),
        (false, [sample.as_bytes(), b"x"].concat()),
        (false, Vec::new()),
    ];
    let cases = |texts: Vec<Vec<u8>>| -> Vec<Case> {
        texts
            .into_iter()
            .map(|text| Case {
                phone: false,
                name: "Pixel_9".into(),
                text,
            })
            .collect()
    };
    for text in &refused_here {
        assert!(judge(false, "Pixel_9", text).is_err());
    }
    for (valid, text) in &same {
        assert_eq!(judge(false, "Pixel_9", text).is_ok(), *valid);
    }
    let refused_here = cases(refused_here.into());
    let expected: Vec<bool> = same.iter().map(|(valid, _)| *valid).collect();
    let same = cases(same.into_iter().map(|(_, text)| text).collect());
    for version in VERSIONS {
        assert!(judge_old(version, &refused_here).iter().all(Result::is_ok));
        let verdicts: Vec<bool> = judge_old(version, &same)
            .iter()
            .map(Result::is_ok)
            .collect();
        assert_eq!(verdicts, expected, "{version}");
    }
}

#[test]
fn each_finds_and_replaces_what_the_other_wrote() {
    for version in VERSIONS {
        let (_folder, root) = folder();
        let at = root.to_str().unwrap();
        let store = Store::new(&root);
        for (phone, sample) in samples() {
            let kind = if phone { "phone" } else { "avd" };
            ask(version, &["write", at], &json!({ kind: [sample] }));
            let written_there = if phone {
                let mut read = store.read_phones().unwrap();
                assert!(read.corrupt.is_empty());
                let stored = read.valid.remove(0);
                let section = store.lock(LOCK_WAIT, None).unwrap();
                section.remove(&stored).unwrap();
                section.write_phone(&stored.record).unwrap();
                stored.record.to_json()
            } else {
                let mut read = store.read().unwrap();
                assert!(read.corrupt.is_empty());
                let stored = read.valid.remove(0);
                let section = store.lock(LOCK_WAIT, None).unwrap();
                section.remove(&stored).unwrap();
                // The same file under a name that only APFS takes for the same.
                let mut renamed = stored.record.clone();
                renamed.avd = "PIXEL_9".into();
                section.write(&renamed).unwrap();
                section.write(&stored.record).unwrap();
                stored.record.to_json()
            };
            assert_eq!(written_there, sample);
            let read = ask(version, &["read", at], &Value::Null);
            assert_eq!(read[kind]["records"].as_array().unwrap().len(), 1);
            assert_eq!(read[kind]["records"][0]["record"], sample);
            assert_eq!(read[kind]["corrupt"], json!([]));
        }
        assert_eq!(
            ask(version, &["read", at], &Value::Null)["maintenance"],
            false
        );
        let section = store.lock(LOCK_WAIT, None).unwrap();
        section.set_maintenance(true).unwrap();
        assert_eq!(
            ask(version, &["read", at], &Value::Null)["maintenance"],
            true
        );
    }
}

#[test]
fn both_sides_agree_where_the_leases_are() {
    let script = "import { userInfo } from 'node:os'; console.log(userInfo().homedir)";
    let output = Command::new("node")
        .args(["--input-type=module", "-e", script])
        .env("HOME", "/somewhere/else")
        .output()
        .unwrap();
    let home = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        Store::default_root(),
        Some(PathBuf::from(home.trim()).join(".androperator/devices"))
    );
}

#[test]
fn only_one_side_holds_the_lock_at_a_time() {
    for version in VERSIONS {
        let (_folder, root) = folder();
        let store = Store::new(&root);

        let mut there = Running::start(engine(version).arg("hold").arg(&root));
        there.expect("\"locked\"");
        assert!(is_locked(&store), "{version}");
        there.kill();
        assert!(!is_locked(&store), "{version}");

        let mut here = Running::start(driver().arg("hold").arg(&root));
        here.expect("locked");
        assert_eq!(try_lock(version, &root), "LEASE_LOCK_TIMEOUT");
        here.kill();
        assert_eq!(try_lock(version, &root), "free");
    }
}

#[test]
fn no_change_is_lost_when_everyone_wants_the_lock() {
    const TIMES: usize = 20;
    let (folder, root) = folder();
    let count = folder.path().join("count");
    std::fs::write(&count, "0").unwrap();
    let mut contenders: Vec<_> = VERSIONS
        .iter()
        .map(|version| engine(version))
        .chain([driver(), driver(), driver()])
        .map(|mut command| {
            command
                .arg("count")
                .arg(&root)
                .arg(&count)
                .arg(TIMES.to_string())
                .spawn()
                .unwrap()
        })
        .collect();
    let total = contenders.len() * TIMES;
    for contender in &mut contenders {
        assert!(contender.wait().unwrap().success());
    }
    assert_eq!(std::fs::read_to_string(&count).unwrap(), total.to_string());
}

/// Asks an old engine about a process that was launched, by the identity on record.
fn observe(version: &str, process: &Value) -> Value {
    let field = |name: &str| process[name].as_u64().unwrap().to_string();
    ask(
        version,
        &[
            "observe",
            &field("pid"),
            &field("pgid"),
            &field("startSec"),
            &field("startUsec"),
        ],
        &Value::Null,
    )
}

#[test]
fn a_launch_here_is_understood_there() {
    for version in VERSIONS {
        let (_folder, root) = folder();
        let mut caller = Running::start(
            driver()
                .arg("launch")
                .args([&root, &root.join("log")])
                .args(["granted", "/bin/sleep", "600"]),
        );
        let process = caller.json();
        let program = Leftover(process["pid"].as_u64().unwrap());
        // Its record is saved here, so it has to hold from here on.
        assert_eq!(observe(version, &process)["alive"], true);
        assert_eq!(try_lock(version, &root), "LEASE_LOCK_TIMEOUT");
        caller.expect("identified");
        caller.expect("granted");
        caller.go_on();
        caller.expect("launched");
        assert_eq!(try_lock(version, &root), "free");

        let seen = observe(version, &process);
        assert_eq!(seen["alive"], true);
        assert_eq!(seen["info"]["path"], "/bin/sleep");
        assert_eq!(seen["info"]["startUsec"], process["startUsec"]);
        assert_eq!(seen["hostBoot"], host::boot_id().unwrap());

        // Its caller has not collected it, but it has ended.
        signal(program.0, libc::SIGKILL);
        wait_until("the program ends", || !is_running(program.0));
        assert_eq!(observe(version, &process)["alive"], false);
    }
}

#[test]
fn a_launch_there_is_understood_here() {
    for version in VERSIONS {
        let (_folder, root) = folder();
        let store = Store::new(&root);
        drop(store.lock(LOCK_WAIT, None).unwrap());
        let mut caller = Running::start(
            engine(version)
                .arg("launch")
                .args([&root, &root.join("log")])
                .args(["/bin/sleep", "600"]),
        );
        let launched = caller.json();
        let program = Leftover(launched["pid"].as_u64().unwrap());
        assert_eq!(launched["outcome"], "possibly-launched");
        let host::Lookup::Running(process) = host::look_up(program.0) else {
            panic!("{version}: it is not running");
        };
        assert_eq!(launched["pgid"], process.pgid);
        assert_eq!(launched["startSec"], process.identity.start_sec);
        assert_eq!(launched["startUsec"], process.identity.start_usec);
        assert_eq!(process.path, Some("/bin/sleep".into()));
        assert!(!is_locked(&store));
    }
}
