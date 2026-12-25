//! Runs `adbuddy lease` with its own folder and adb server.
#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// A folder with one AVD, and an adb server that lists phones.
struct Fixture {
    folder: tempfile::TempDir,
    adb_port: u16,
    /// Serial, hardware serial and boot ID of each.
    phones: Arc<Mutex<Vec<[&'static str; 3]>>>,
}

impl Fixture {
    fn new() -> Self {
        // A released program could use the real leases.
        const { assert!(cfg!(debug_assertions), "run these without --release") };
        let folder = tempfile::tempdir().unwrap();
        let avds = folder.path().join("avd");
        std::fs::create_dir_all(avds.join("Pixel.avd")).unwrap();
        std::fs::write(avds.join("Pixel.ini"), "a=b").unwrap();
        std::fs::write(avds.join("Pixel.avd/config.ini"), "a=b").unwrap();
        let phones = Arc::new(Mutex::new(vec![["PHONE1", "PHONE1", "boot"]]));
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let adb_port = listener.local_addr().unwrap().port();
        let served = phones.clone();
        std::thread::spawn(move || {
            // Whoever connects may be gone before this accepts it.
            for stream in listener.incoming().flatten() {
                answer(stream, &served.lock().unwrap());
            }
        });
        // Without this it is refused.
        let root = folder.path().join("devices");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("made-for-tests"), "").unwrap();
        Self {
            folder,
            adb_port,
            phones,
        }
    }

    fn root(&self) -> PathBuf {
        self.folder.path().join("devices")
    }

    fn command(&self, args: &str) -> Command {
        self.command_of("lease", args)
    }

    fn command_of(&self, group: &str, args: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_adbuddy"));
        command
            .arg(group)
            .args(args.split(' '))
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.folder.path())
            .env("ANDROID_AVD_HOME", self.folder.path().join("avd"))
            .env("ANDROID_ADB_SERVER_PORT", self.adb_port.to_string())
            .env("ADBUDDY_TEST_LEASE_ROOT", self.root())
            .current_dir(self.folder.path());
        command
    }

    fn run(&self, args: &str) -> Value {
        reply(&mut self.command(args))
    }

    #[track_caller]
    fn data(&self, args: &str) -> Value {
        let reply = self.run(args);
        assert_eq!(reply["ok"], true, "{reply}");
        reply["data"].clone()
    }

    #[track_caller]
    fn fails(&self, args: &str, code: &str) -> Value {
        let reply = self.run(args);
        assert_eq!(reply["error"]["code"], code, "{reply}");
        reply["error"].clone()
    }
}

fn reply(command: &mut Command) -> Value {
    let output = command.output().unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    let exit = match (&reply["ok"], &reply["error"]["code"]) {
        (Value::Bool(true), _) => 0,
        (_, code) if code == "USAGE" => 2,
        _ => 1,
    };
    assert_eq!(output.status.code(), Some(exit), "{reply}");
    reply
}

fn answer(mut stream: TcpStream, phones: &[[&str; 3]]) {
    let mut request = || {
        let mut length = [0; 4];
        stream.read_exact(&mut length).ok()?;
        let length = usize::from_str_radix(std::str::from_utf8(&length).ok()?, 16).ok()?;
        let mut text = vec![0; length];
        stream.read_exact(&mut text).ok()?;
        stream.write_all(b"OKAY").ok()?;
        if text.starts_with(b"host:tport:") {
            stream.write_all(&1u64.to_le_bytes()).ok()?;
        }
        String::from_utf8(text).ok()
    };
    let Some(first) = request() else {
        return;
    };
    let reply = if first == "host:version" {
        b"00040029".to_vec()
    } else if first == "host:devices" {
        let list = phones
            .iter()
            .map(|[serial, ..]| format!("{serial}\tdevice\n"));
        let list: String = list.collect();
        format!("{:04x}{list}", list.len()).into_bytes()
    } else {
        let serial = first.strip_prefix("host:tport:serial:").unwrap();
        let [_, hardware, boot] = phones.iter().find(|phone| phone[0] == serial).unwrap();
        // Leases only ever read a phone.
        let asked = request().unwrap();
        assert!(
            asked.starts_with("shell,v2,raw:getprop ro.serialno; "),
            "{asked}"
        );
        let output = format!("{hardware}\nModel\n\n\n{boot}\n");
        let length = (output.len() as u32).to_le_bytes();
        [b"\x01", &length[..], output.as_bytes(), b"\x03\x01\0\0\0\0"].concat()
    };
    let _ = stream.write_all(&reply);
}

#[test]
fn leases_a_phone_from_start_to_end() {
    let fixture = Fixture::new();
    let reply = fixture.run("acquire --phone PHONE1 --purpose tests --ttl 2h --owner me");
    let data = &reply["data"];
    let lease = data["lease"].as_str().unwrap().to_owned();
    assert_eq!(
        json!([
            data["phone"],
            data["serial"],
            data["model"],
            data["transports"],
            data["reclaimed"]
        ]),
        json!(["PHONE1", "PHONE1", "Model", ["PHONE1"], null])
    );
    assert_eq!(data["expiresInSeconds"], 7200);
    assert!(data["expiresAt"].as_str().unwrap().ends_with('Z'));
    assert!(
        reply["hint"]
            .as_str()
            .unwrap()
            .contains(&format!("--lease {lease}`"))
    );

    let held = fixture.fails("acquire --phone PHONE1 --purpose others", "LEASE_HELD");
    assert_eq!(held["details"]["holder"]["owner"]["label"], "me");
    let status = fixture.data("status");
    let phone = &status["phones"][0];
    assert_eq!(phone["state"], "leased");
    assert_eq!(phone["holder"]["purpose"], "tests");

    // The cable gives way to Wi-Fi.
    *fixture.phones.lock().unwrap() = vec![["10.0.0.5:5555", "PHONE1", "boot"]];
    let checked = fixture.data(&format!("check --lease {lease} --serial 10.0.0.5:5555"));
    assert_eq!(checked["serial"], "10.0.0.5:5555");
    fixture.fails(
        &format!("check --lease {lease} --device PHONE1"),
        "LEASE_WRONG_DEVICE",
    );
    for command in ["restart", "release --stop", "check --avd Pixel"] {
        let error = fixture.fails(&format!("{command} --lease {lease}"), "LEASE_WRONG_DEVICE");
        assert_eq!(error["details"]["phone"], "PHONE1");
    }

    // Neither needs the phone.
    fixture.phones.lock().unwrap().clear();
    let renewed = fixture.data(&format!("renew --lease {lease}"));
    assert_eq!(renewed["expiresInSeconds"], 3600);
    let released = fixture.data(&format!("release --lease {lease}"));
    assert_eq!(released, json!({ "released": lease, "phone": "PHONE1" }));
    fixture.fails(&format!("renew --lease {lease}"), "LEASE_NOT_FOUND");
}

#[test]
fn a_phones_owner_can_take_it_back() {
    let fixture = Fixture::new();
    let lease = fixture.data("acquire --phone PHONE1 --purpose tests");
    let lease = lease["lease"].as_str().unwrap();
    let held = fixture.data("hold --phone PHONE1 --note mine");
    assert_eq!(held["note"], "mine");
    assert_eq!(held["ended"]["lease"], lease);
    fixture.fails(&format!("check --lease {lease}"), "PHONE_ON_HOLD");
    fixture.fails(
        "acquire --phone PHONE1 --purpose tests --reclaim",
        "PHONE_ON_HOLD",
    );
    assert_eq!(fixture.data("status")["phones"][0]["state"], "hold");
    let ended = fixture.data("unhold --phone PHONE1");
    assert_eq!(ended, json!({ "phone": "PHONE1", "removed": true }));
}

#[test]
fn maintenance_lets_holders_go_on() {
    let fixture = Fixture::new();
    let lease = fixture.data("acquire --phone PHONE1 --purpose tests");
    let lease = lease["lease"].as_str().unwrap();
    assert_eq!(
        fixture.data("maintenance on"),
        json!({ "maintenance": true })
    );
    assert_eq!(fixture.data("status")["maintenance"], true);
    fixture.fails("acquire --avd Pixel --purpose tests", "LEASE_MAINTENANCE");
    fixture.data(&format!("release --lease {lease}"));
    fixture.fails(
        "acquire --phone PHONE1 --purpose tests",
        "LEASE_MAINTENANCE",
    );
    assert_eq!(
        fixture.data("maintenance off"),
        json!({ "maintenance": false })
    );
    fixture.data("acquire --phone PHONE1 --purpose tests");
}

#[test]
fn shows_avds_and_says_what_a_launch_lacks() {
    let fixture = Fixture::new();
    let status = fixture.data("status");
    assert_eq!(status["avds"][0]["name"], "Pixel");
    assert_eq!(status["avds"][0]["state"], "free");
    assert_eq!(status["phones"][0]["state"], "free");
    assert_eq!(
        status["endpoint"],
        format!("tcp:127.0.0.1:{}", fixture.adb_port)
    );
    fixture.fails(
        "acquire --avd Nope --purpose tests",
        "LEASE_NO_MATCHING_AVD",
    );
    fixture.fails("recover --avd Pixel", "LEASE_NOT_FOUND");
    let error = fixture.fails(
        "acquire --purpose tests --sdk nowhere",
        "ANDROID_SDK_TOOL_MISSING",
    );
    // As from a variable with nothing in it.
    let mut blank = fixture.command("acquire --purpose tests");
    let reply = reply(blank.args(["--sdk", " "]));
    assert_eq!(reply["error"]["code"], "ADB_INVALID");

    assert!(
        error["details"]["searched"][0]
            .as_str()
            .unwrap()
            .ends_with("emulator/emulator")
    );
    assert_eq!(fixture.data("status")["avds"][0]["state"], "free");
}

#[test]
fn notes_who_leases_from_where() {
    let fixture = Fixture::new();
    let owner = |command: &mut Command| {
        let acquired = reply(command);
        assert_eq!(acquired["ok"], true, "{acquired}");
        let status = fixture.data("status");
        let owner = status["phones"][0]["holder"]["owner"].clone();
        let lease = acquired["data"]["lease"].as_str().unwrap();
        fixture.data(&format!("release --lease {lease}"));
        owner
    };
    let acquire = "acquire --phone PHONE1 --purpose tests";
    let here = fixture.folder.path().canonicalize().unwrap();
    let mut command = fixture.command(acquire);
    command
        .env("CLAUDE_SESSION_ID", "a session")
        .env("CODEX_THREAD_ID", "a thread");
    let found = owner(&mut command);
    assert_eq!(found["label"], "a session");
    assert_eq!(found["worktree"], here.to_str().unwrap());
    assert_ne!(found["host"], Value::Null);
    let found = owner(command.env("ANDROPERATOR_LEASE_OWNER", "agent 7"));
    assert_eq!(found["label"], "agent 7");

    // Git knows the worktree from any folder in it.
    let git = Command::new("git")
        .arg("init")
        .arg("--quiet")
        .arg(&here)
        .status();
    assert!(git.unwrap().success());
    let found = owner(fixture.command(acquire).current_dir(here.join("avd")));
    assert_eq!(found["worktree"], here.to_str().unwrap());

    // One that is not there would end the lease at once.
    fixture.fails(&format!("{acquire} --worktree avdd"), "USAGE");
    fixture.fails(&format!("{acquire} --worktree /no/such/folder"), "USAGE");
    // Whoever checks later does so from another folder.
    let found = owner(&mut fixture.command(&format!("{acquire} --worktree avd --owner x")));
    assert_eq!(found["worktree"], here.join("avd").to_str().unwrap());
    let found = owner(&mut fixture.command(&format!("{acquire} --owner-host far --worktree /w")));
    assert_eq!(
        found,
        json!({ "label": null, "worktree": "/w", "host": "far" })
    );
    let found = owner(&mut fixture.command(&format!("{acquire} --owner-host far")));
    assert_eq!(found["worktree"], Value::Null);
    fixture.fails(
        &format!("{acquire} --owner-host far --worktree avd"),
        "USAGE",
    );
}

#[test]
fn uses_only_a_folder_made_for_tests() {
    let fixture = Fixture::new();
    // As the real one is.
    let usual = fixture.folder.path().join(".androperator/devices");
    std::fs::create_dir_all(usual.join("leases")).unwrap();
    std::fs::write(usual.join("fleet.lock"), "").unwrap();
    let missing = fixture.folder.path().join("missing");
    for root in [Path::new(""), Path::new("devices"), &usual, &missing] {
        for args in [
            "check --lease 00000000",
            "status",
            "holder --device PHONE1",
            "maintenance on",
        ] {
            let mut command = fixture.command(args);
            let reply = reply(command.env("ADBUDDY_TEST_LEASE_ROOT", root));
            assert_eq!(reply["error"]["code"], "LEASES_NOT_READY", "{root:?}");
        }
    }
    assert_eq!(std::fs::read_dir(&usual).unwrap().count(), 2);
    assert!(!missing.exists());
    let mut command = fixture.command("status");
    let reply = reply(command.env_remove("ADBUDDY_TEST_LEASE_ROOT"));
    assert_eq!(reply["error"]["code"], "LEASES_NOT_READY");
}

#[test]
fn says_that_it_has_leases() {
    let program = || Command::new(env!("CARGO_BIN_EXE_adbuddy"));
    let data = &reply(program().arg("capabilities"))["data"];
    assert_eq!(data["leases"], json!({ "available": true, "reason": null }));
    assert!(
        data["commands"]
            .as_array()
            .unwrap()
            .contains(&json!("lease"))
    );
}

/// The file and what is in it.
fn lease_pixel(fixture: &Fixture, until: &str) -> (PathBuf, Value) {
    let record = json!({
        "schema": 2, "kind": "lease", "avd": "Pixel",
        "path": fixture.folder.path().join("avd/Pixel.avd"),
        "createdAt": "2020-01-01T00:00:00.000Z", "updatedAt": "2020-01-01T00:00:00.000Z",
        "note": null, "id": "0123abcd", "state": "ready", "serial": "emulator-5554",
        "port": 5554, "pinned": false, "endpoint": "tcp:127.0.0.1:1",
        "owner": { "label": null, "worktree": null, "host": null }, "purpose": "tests",
        "acquiredAt": "2020-01-01T00:00:00.000Z", "expiresAt": until,
        "replaces": null, "launch": null,
        "session": {
            "bootId": "boot",
            "process": { "pid": 1, "startSec": 1, "startUsec": 1 },
        },
    });
    let file = fixture.root().join("leases/Pixel.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, record.to_string()).unwrap();
    (file, record)
}

/// Compares with the saved list, as `is_as_the_app_reads_it` does.
#[track_caller]
fn list_is_as_saved(fixture: &Fixture, mut data: Value) {
    for value in ["/diskBytes", "/lease/holder/expiresInSeconds"] {
        let value = data["avds"][0].pointer_mut(value).unwrap();
        assert!(value.is_u64(), "{value}");
        *value = json!(4096);
    }
    let folder = fixture.folder.path().canonicalize().unwrap();
    let answer = json!({ "protocolVersion": 1, "ok": true, "data": data }).to_string();
    let answer = answer.replace(folder.to_str().unwrap(), "/home");
    let answer = answer.replace(fixture.folder.path().to_str().unwrap(), "/home");
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/contract/avds.json");
    let saved = std::fs::read_to_string(&file).unwrap_or_default();
    assert!(
        saved.trim() == answer,
        "{} should be:\n{answer}",
        file.display()
    );
}

#[test]
fn the_list_of_avds_says_who_has_them() {
    let fixture = Fixture::new();
    let run = || {
        let mut command = fixture.command_of("avds", "--storage");
        // It must not even ask which server there is.
        let reply = reply(command.env("ANDROID_ADB_SERVER_PORT", "1"));
        assert_eq!(reply["ok"], true, "{reply}");
        reply["data"].clone()
    };
    let pixel = || {
        let data = run();
        assert_eq!(data["leaseError"], Value::Null, "{data}");
        data["avds"][0]["lease"].clone()
    };
    assert_eq!(pixel(), Value::Null);
    // Looking leaves nothing behind.
    assert_eq!(std::fs::read_dir(fixture.root()).unwrap().count(), 1);

    let (file, _) = lease_pixel(&fixture, "2999-01-01T00:00:00.000Z");
    // Nor does it wait for whoever changes something.
    let lock = std::fs::File::create(fixture.root().join("fleet.lock")).unwrap();
    lock.lock().unwrap();
    let mark = pixel();
    assert_eq!(mark["state"], "leased");
    assert_eq!(mark["recoverable"], false);
    assert_eq!(mark["holder"]["purpose"], "tests");
    assert_eq!(mark["holder"]["staleReason"], Value::Null);
    assert_eq!(mark["recordFiles"], json!([file]));
    // Whoever reads this could use the lease with its ID.
    assert!(!mark.to_string().contains("0123abcd"), "{mark}");
    list_is_as_saved(&fixture, run());

    lease_pixel(&fixture, "2020-01-01T00:10:00.000Z");
    let mark = pixel();
    assert_eq!(mark["state"], "stale");
    assert_eq!(mark["recoverable"], true);
    assert_eq!(mark["holder"]["staleReason"], "expired");

    std::fs::write(&file, "{").unwrap();
    let mark = pixel();
    assert_eq!(mark["state"], "corrupt");
    assert_eq!(mark["recoverable"], false);
    assert_eq!(mark["holder"], Value::Null);

    std::fs::set_permissions(&file, PermissionsExt::from_mode(0o000)).unwrap();
    let data = run();
    assert_eq!(data["leaseError"]["code"], "LEASE_STORE_ERROR");
    assert_eq!(data["avds"][0]["name"], "Pixel");
}

/// As if this very process were the leased emulator, so that it surely runs.
fn lease_running_pixel(fixture: &Fixture) {
    let (file, mut record) = lease_pixel(fixture, "2999-01-01T00:00:00.000Z");
    let own = adbuddy_lease::host::look_up(std::process::id().into());
    let adbuddy_lease::host::Lookup::Running(own) = own else {
        panic!("this runs");
    };
    let own = own.identity;
    record["session"]["process"] =
        json!({ "pid": own.pid, "startSec": own.start_sec, "startUsec": own.start_usec });
    std::fs::write(file, record.to_string()).unwrap();
}

/// Records what the older tool also writes. `terms` are those of a lease or a hold.
fn record_phone(fixture: &Fixture, phone: &str, terms: Value) {
    let mut record = json!({ "schema": 2, "phone": phone, "model": "Model" });
    for (name, value) in terms.as_object().unwrap() {
        record[name] = value.clone();
    }
    let folder = fixture.root().join("phones");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(format!("{phone}.json")), record.to_string()).unwrap();
}

#[test]
fn the_holder_of_one_device_matches_the_contract() {
    let fixture = Fixture::new();
    lease_running_pixel(&fixture);
    let terms = json!({
        "kind": "phone", "id": "0123abce", "purpose": "tests",
        "owner": { "label": "me", "worktree": null, "host": null },
        "acquiredAt": "2020-01-01T00:00:00.000Z", "expiresAt": "2999-01-01T00:00:00.000Z",
    });
    record_phone(&fixture, "PHONE1", terms);
    let terms = json!({
        "kind": "hold", "note": "mine", "createdAt": "2020-01-01T00:00:00.000Z",
        "endedLease": "0123abcf",
    });
    record_phone(&fixture, "PHONE2", terms);
    *fixture.phones.lock().unwrap() = vec![
        ["10.0.0.5:5555", "PHONE1", "boot"],
        ["10.0.0.6:5555", "PHONE2", "boot"],
        ["PHONE3", "PHONE3", "boot"],
    ];
    let mut answers = String::new();
    for device in ["emulator-5554", "10.0.0.5:5555", "10.0.0.6:5555", "PHONE3"] {
        let mut reply = fixture.run(&format!("holder --device {device}"));
        assert_eq!(reply["ok"], true, "{reply}");
        if let Some(left) = reply["data"]["holder"].get_mut("expiresInSeconds") {
            assert!(left.is_u64(), "{left}");
            *left = json!(3600);
        }
        answers += &format!("{reply}\n");
    }
    let file =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/contract/lease-holder.jsonl");
    let saved = std::fs::read_to_string(&file).unwrap_or_default();
    assert!(saved == answers, "{} should be:\n{answers}", file.display());
}

#[test]
fn the_holder_of_one_device_depends_on_nobody_else() {
    let fixture = Fixture::new();
    let holder = |device: &str| fixture.data(&format!("holder --device {device}"));
    // Without records it does not even ask which devices there are.
    let mut command = fixture.command("holder --device PHONE1 --adb /none");
    let nobody = reply(command.env("ANDROID_ADB_SERVER_PORT", "1"));
    assert_eq!(
        nobody["data"],
        json!({ "device": "PHONE1", "holder": null, "hold": null })
    );
    // Looking leaves nothing behind.
    assert_eq!(std::fs::read_dir(fixture.root()).unwrap().count(), 1);

    lease_running_pixel(&fixture);
    let lock = std::fs::File::create(fixture.root().join("fleet.lock")).unwrap();
    lock.lock().unwrap();
    // This one takes connections, but says nothing. An emulator's adb port is the next one. It
    // has to be free, and ports that programs get by chance are all higher than these.
    let bind = |port: u16| TcpListener::bind((Ipv4Addr::LOCALHOST, port));
    let console = (20_000..30_000).step_by(2).find_map(|port| {
        let console = bind(port).ok()?;
        bind(port + 1).ok().map(|_| console)
    });
    let console = console.expect("two ports are free");
    let hangs = format!("emulator-{}", console.local_addr().unwrap().port());
    let hangs: &'static str = hangs.leak();
    let listed = [hangs, "PHONE1"].map(|serial| [serial, serial, "boot"]);
    *fixture.phones.lock().unwrap() = listed.to_vec();
    assert_eq!(
        holder("emulator-5554")["holder"]["lease"],
        json!("0123abcd")
    );
    // Nothing can listen there.
    assert_eq!(holder("emulator-1")["holder"], Value::Null);
    assert_eq!(holder("PHONE1")["holder"], Value::Null);
    // Nobody even connected to it.
    console.set_nonblocking(true).unwrap();
    let asked = console.accept().map(drop).map_err(|error| error.kind());
    assert_eq!(asked, Err(std::io::ErrorKind::WouldBlock));
    let error = fixture.fails(&format!("holder --device {hangs}"), "ADB_QUERY_FAILED");
    assert_eq!(error["details"]["serial"], hangs);
    assert!(console.accept().is_ok());
    assert!(error["hint"].is_string());

    // The caller's own lease makes no difference.
    let mut command = fixture.command("holder --device emulator-5554");
    command.env("ADBUDDY_LEASE", "0123abcd");
    let own = reply(command.env("EMULATOR_LEASE", "00000000"));
    assert_eq!(own["data"]["holder"]["purpose"], "tests");
}

/// The server has no rules about leases of its own: the commands it runs refuse.
#[test]
fn agents_cannot_use_what_others_have() {
    let fixture = Fixture::new();
    let (file, record) = lease_pixel(&fixture, "2999-01-01T00:00:00.000Z");
    let mut command = fixture.command_of("mcp", "--sdk=/none");
    command.env("ADB_PATH", "/none");
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    for (tool, arguments) in [
        ("start_emulator", json!({ "name": "Pixel" })),
        (
            "start_emulator",
            json!({ "name": "Pixel", "mode": "cold_boot" }),
        ),
    ] {
        let params = json!({ "name": tool, "arguments": arguments });
        let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params });
        writeln!(input, "{call}").unwrap();
        let answer = lines.next().unwrap().unwrap();
        for id in ["0123abcd", "ignore-lease", "adbuddy lease"] {
            assert!(!answer.contains(id), "{answer}");
        }
        let answer: Value = serde_json::from_str(&answer).unwrap();
        let payload = &answer["result"]["structuredContent"];
        assert_eq!(payload["code"], "LEASE_HELD", "{answer}");
        assert_eq!(payload["details"]["holder"]["purpose"], "tests");
        assert!(payload["hint"].is_string());
    }
    drop(input);
    assert!(child.wait().unwrap().success());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), record.to_string());
}

/// Agents often stop a command that takes long, and starting the adb server can.
#[test]
fn a_cancel_while_the_adb_server_starts_changes_nothing() {
    let fixture = Fixture::new();
    let folder = fixture.folder.path();
    let adb = folder.join("adb");
    std::fs::write(&adb, "#!/bin/sh\ntouch \"$0.started\"\nexec sleep 60\n").unwrap();
    std::fs::set_permissions(&adb, PermissionsExt::from_mode(0o755)).unwrap();
    // `recover` may clear it, because its time is over.
    let (file, record) = lease_pixel(&fixture, "2020-01-01T00:10:00.000Z");
    for args in ["status", "acquire --purpose tests", "recover --avd Pixel"] {
        let started = folder.join("adb.started");
        let _ = std::fs::remove_file(&started);
        let mut command = fixture.command(args);
        command
            .env("ANDROID_ADB_SERVER_PORT", "1")
            .arg("--adb")
            .arg(&adb)
            .stdout(Stdio::piped());
        let child = command.spawn().unwrap();
        let give_up = Instant::now() + Duration::from_secs(20);
        while !started.exists() {
            assert!(Instant::now() < give_up, "{args} did not start adb");
            std::thread::sleep(Duration::from_millis(10));
        }
        // Not SIGINT, which a shell has its background jobs ignore, and so these tests too.
        // SAFETY: It only sends a signal, to a child that has not been waited for.
        let sent = unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
        assert_eq!(sent, 0);
        let output = child.wait_with_output().unwrap();
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(reply["error"]["code"], "CANCELED", "{args}: {reply}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), record.to_string());
    }
}

#[test]
fn emulators_start_and_stop_beside_leases() {
    let it = Fixture::new();
    let fails = |args: &str, code: &str| {
        let reply = reply(&mut it.command_of("emulator", args));
        assert_eq!(reply["error"]["code"], code, "{args}: {reply}");
        assert!(reply["error"]["hint"].is_string(), "{args}: {reply}");
    };
    fails("start Missing", "EMULATOR_NOT_FOUND");
    // There is no emulator program in this fixture.
    fails("start Pixel", "ANDROID_SDK_TOOL_MISSING");
    fails("start Pixel --lease 0123abcd", "LEASE_NOT_FOUND");
    fails("stop Pixel", "EMULATOR_NOT_RUNNING");
    fails("stop --device PHONE1", "EMULATOR_NOT_RUNNING");
    it.data("maintenance on");
    fails("start Pixel", "LEASE_MAINTENANCE");
    fails("stop Pixel", "LEASE_MAINTENANCE");
}

/// The Mac app says why by the code, because the message does not.
#[test]
fn a_lease_that_stays_matches_the_contract() {
    let it = Fixture::new();
    lease_pixel(&it, "2020-01-01T00:10:00.000Z");
    let answer = reply(&mut it.command_of("lease", "recover --avd Pixel")).to_string();
    let folder = it.folder.path().canonicalize().unwrap();
    let answer = answer.replace(folder.to_str().unwrap(), "/home");
    let answer = answer.replace(it.folder.path().to_str().unwrap(), "/home");
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/contract/lease-not-cleared.json");
    let saved = std::fs::read_to_string(&file).unwrap_or_default();
    assert!(
        saved.trim() == answer,
        "{} should be:\n{answer}",
        file.display()
    );
}

/// The Mac app decides by this whether to start another copy of the emulator.
#[test]
fn an_early_end_matches_the_contract() {
    let it = Fixture::new();
    let emulator = it.folder.path().join("sdk/emulator/emulator");
    let real = it.folder.path().join("sdk/emulator/qemu/darwin-aarch64");
    std::fs::create_dir_all(&real).unwrap();
    std::fs::write(real.join("qemu-system-aarch64"), "").unwrap();
    std::fs::write(
        &emulator,
        "#!/bin/sh\necho 'ERROR | it cannot run'; exit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&emulator, PermissionsExt::from_mode(0o755)).unwrap();
    let mut reply = reply(&mut it.command_of("emulator", "start --sdk=sdk --mode=quick -- Pixel"));
    let log = reply["error"]["details"]["log"].take();
    assert!(log.is_string(), "{reply}");
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/contract/emulator-start-failed.json");
    let saved = std::fs::read_to_string(&file).unwrap_or_default();
    let answer = reply.to_string();
    assert!(
        saved.trim() == answer,
        "{} should be:\n{answer}",
        file.display()
    );
}

/// An SDK with a stand-in for its `avdmanager`.
fn add_sdk(it: &Fixture) -> PathBuf {
    let sdk = it.folder.path().join("sdk");
    let bin = sdk.join("cmdline-tools/latest/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(sdk.join("system-images/android-36/default/arm64-v8a")).unwrap();
    let real = Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures/avdmanager");
    std::os::unix::fs::symlink(real, bin.join("avdmanager")).unwrap();
    sdk
}

fn create(it: &Fixture, sdk: &Path, name: &str) -> Command {
    let options = "--image system-images;android-36;default;arm64-v8a --profile pixel_9";
    let args = format!("create {name} {options} --sdk {}", sdk.display());
    it.command_of("emulator", &args)
}

fn avd_files(it: &Fixture) -> Vec<String> {
    let entries = std::fs::read_dir(it.folder.path().join("avd")).unwrap();
    let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<_> = names.collect();
    names.sort();
    names
}

#[test]
fn creates_and_deletes_avds_beside_leases() {
    let it = Fixture::new();
    let sdk = add_sdk(&it);
    let made = reply(&mut create(&it, &sdk, "New"));
    assert_eq!(made["data"]["name"], "New", "{made}");
    assert_eq!(
        made["data"]["systemImage"],
        "system-images;android-36;default;arm64-v8a"
    );
    let files = ["New.avd", "New.ini", "Pixel.avd", "Pixel.ini"];
    assert_eq!(avd_files(&it), files);
    let again = reply(&mut create(&it, &sdk, "new"));
    assert_eq!(
        again["error"]["code"], "ANDROID_AVD_ALREADY_EXISTS",
        "{again}"
    );
    let deleted = reply(&mut it.command_of("emulator", "delete new"));
    assert_eq!(deleted["data"], json!({ "avd": "New", "deleted": true }));
    assert_eq!(avd_files(&it), ["Pixel.avd", "Pixel.ini"]);
    let records = std::fs::read_dir(it.root().join("leases")).unwrap();
    assert_eq!(records.count(), 0);
}

#[test]
fn others_go_on_while_an_avd_is_made() {
    let it = Fixture::new();
    let sdk = add_sdk(&it);
    std::fs::write(sdk.join("slow"), "").unwrap();
    let mut first = create(&it, &sdk, "New");
    let mut first = first.stdout(std::process::Stdio::null()).spawn().unwrap();
    while !sdk.join("is-slow").exists() {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    std::fs::remove_file(sdk.join("slow")).unwrap();
    // It holds no lock, and nobody sees what it has so far.
    let status = it.data("status --timeout 5s");
    assert_eq!(status["avds"].as_array().unwrap().len(), 1, "{status}");
    let second = reply(&mut create(&it, &sdk, "New"));
    assert_eq!(second["ok"], true, "{second}");

    // One that is killed leaves the AVDs as they are, and only its own folder.
    first.kill().unwrap();
    first.wait().unwrap();
    let files = avd_files(&it);
    let (left, files): (Vec<_>, Vec<_>) = files
        .into_iter()
        .partition(|name| name.starts_with(".adbuddy-new-"));
    assert_eq!(left.len(), 1);
    assert_eq!(files, ["New.avd", "New.ini", "Pixel.avd", "Pixel.ini"]);
}

#[test]
fn only_one_of_two_makes_an_avd() {
    let it = Fixture::new();
    let sdk = add_sdk(&it);
    let mut codes: Vec<_> = std::thread::scope(|scope| {
        let run = || scope.spawn(|| reply(&mut create(&it, &sdk, "New")));
        let runs = [run(), run(), run()];
        let replies = runs.map(|run| run.join().unwrap());
        replies
            .map(|reply| reply["error"]["code"].to_string())
            .into()
    });
    codes.sort();
    let taken = "\"ANDROID_AVD_ALREADY_EXISTS\"";
    assert_eq!(codes, [taken, taken, "null"]);
    assert_eq!(
        avd_files(&it),
        ["New.avd", "New.ini", "Pixel.avd", "Pixel.ini"]
    );
}

// Changing a device

/// Compares with the saved refusal that the Mac app's tests read. What differs from run to
/// run is taken from there. After an intended change, copy the new text into the file.
#[track_caller]
fn is_as_the_app_reads_it(error: &Value) {
    let file =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/contract/lease-held.json");
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let mut error = error.clone();
    let holder = &mut error["details"]["holder"];
    let saved_holder = &saved["error"]["details"]["holder"];
    for name in ["lease", "expiresAt", "expiresInSeconds", "owner"] {
        assert_eq!(
            holder[name].is_string(),
            saved_holder[name].is_string(),
            "{name}"
        );
        holder[name] = saved_holder[name].clone();
    }
    // Only for people.
    error["hint"] = saved["error"]["hint"].clone();
    let answer = json!({ "protocolVersion": 1, "ok": false, "error": error });
    assert_eq!(answer, saved, "{} should be:\n{answer}", file.display());
}

/// Changing a device, for which `mirror` stands here.
#[test]
fn only_the_holder_may_change_a_leased_device() {
    let fixture = Fixture::new();
    let folder = fixture.folder.path();
    let write = |name: &str, text: &str| {
        let file = folder.join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, text).unwrap();
        std::fs::set_permissions(&file, PermissionsExt::from_mode(0o755)).unwrap();
    };
    write(
        "adb",
        "#!/bin/sh\ncase \"$*\" in *show_touches) echo 0; exit;; *'tcp:0 tcp:5277') echo 5999; exit;; esac
printf 'List of devices attached\\nPHONE1 device model:M transport_id:1\\n\\n'\n",
    );
    write(
        "MacOS/scrcpy-arm64",
        "#!/bin/sh\necho shown >>\"$0.log\"
for argument; do case \"$argument\" in --record=*)
  echo 'ADBuddy recording started'; echo >\"${argument#--record=}.0001.mp4\"
esac; done\n",
    );
    write("Resources/Recording/arm64/scrcpy-server", "");
    write("Helpers/none", "");
    std::fs::hard_link(
        env!("CARGO_BIN_EXE_adbuddy"),
        folder.join("Helpers/adbuddy"),
    )
    .unwrap();
    let command = |args: &[&str]| {
        let like = fixture.command("status");
        let mut command = Command::new(folder.join("Helpers/adbuddy"));
        command.args(args).env_clear();
        command.envs(
            like.get_envs()
                .filter_map(|(name, value)| Some((name, value?))),
        );
        command.env("ADB_PATH", folder.join("adb"));
        command
    };
    let run = |args: &[&str], variables: &[(&str, &str)]| {
        let mut command = command(args);
        command.stdin(Stdio::null());
        command.envs(variables.iter().copied());
        let output = command.output().unwrap();
        let last = output.stdout.split(|byte| *byte == b'\n').rev().nth(1);
        let last: Value = serde_json::from_slice(last.unwrap()).unwrap();
        let log = folder.join("MacOS/scrcpy-arm64.log");
        let was_shown = std::fs::remove_file(log).is_ok();
        assert_eq!(last["ok"], was_shown, "{last}");
        last["error"].clone()
    };
    let mirror_with =
        |args: &[&str], variables: &[(&str, &str)]| run(&[&["mirror"], args].concat(), variables);
    let out = folder.join("out");
    let record = |args: &[&str]| {
        let to_folder = ["record", "--folder", out.to_str().unwrap()];
        run(&[&to_folder, args].concat(), &[])
    };
    let mirror = |args: &[&str], lease: Option<&str>| {
        let variable = lease.map(|lease| ("ADBUDDY_LEASE", lease));
        mirror_with(args, variable.as_slice())
    };
    let records = || {
        let mut files = Vec::new();
        for part in ["leases", "phones"] {
            for file in std::fs::read_dir(fixture.root().join(part)).unwrap() {
                let file = file.unwrap().path();
                files.push((file.clone(), std::fs::read(file).unwrap()));
            }
        }
        files
    };

    assert_eq!(mirror(&[], None), Value::Null);
    // A record that was listed but is gone may have moved, so the device has to be asked, for
    // which there is no server here.
    let gone = fixture.root().join("leases/Gone.json");
    std::fs::create_dir_all(gone.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink("/none", &gone).unwrap();
    let unknown = mirror_with(&[], &[("ANDROID_ADB_SERVER_PORT", "1")]);
    assert_eq!(unknown["code"], "ADB_QUERY_FAILED");
    std::fs::remove_file(&gone).unwrap();
    let lease = fixture.data("acquire --phone PHONE1 --purpose tests")["lease"].clone();
    let lease = lease.as_str().unwrap();
    let before = records();

    let refused = mirror(&[], None);
    assert_eq!(refused["code"], "LEASE_HELD");
    assert_eq!(refused["details"]["holder"]["purpose"], "tests");
    is_as_the_app_reads_it(&refused);
    let hint = refused["hint"].as_str().unwrap();
    assert!(!hint.contains("ignore") && !hint.contains(lease), "{hint}");

    assert_eq!(mirror(&["--lease", lease], None), Value::Null);
    assert_eq!(mirror(&[], Some(lease)), Value::Null);
    assert_eq!(mirror(&["--view-only"], None), Value::Null);
    assert_eq!(mirror(&["--ignore-lease"], None), Value::Null);
    let unknown = mirror(&["--lease", "00000000"], Some(lease));
    assert_eq!(unknown["code"], "LEASE_NOT_FOUND");
    let two = [("ADBUDDY_LEASE", lease), ("EMULATOR_LEASE", "00000000")];
    let conflict = mirror_with(&[], &two);
    assert_eq!(conflict["code"], "USAGE");
    assert_eq!(conflict["hint"], "Set only ADBUDDY_LEASE.");
    let elsewhere = [("ADB_SERVER_SOCKET", "tcp:10.0.0.9:5037")];
    assert_eq!(
        mirror_with(&[], &elsewhere)["code"],
        "LEASE_REMOTE_ENDPOINT"
    );

    // Recording only looks, unless it is to show taps.
    assert_eq!(record(&[]), Value::Null);
    assert_eq!(record(&["--show-taps"])["code"], "LEASE_HELD");
    assert_eq!(record(&["--show-taps", "--lease", lease]), Value::Null);
    assert_eq!(record(&["--show-taps", "--ignore-lease"]), Value::Null);
    let unknown = record(&["--lease", "00000000"]);
    assert_eq!(unknown["code"], "LEASE_NOT_FOUND");

    // The same for agents.
    let ask = |arguments: Value| {
        let mut child = command(&["mcp"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let params = json!({ "name": "start_screen_recording", "arguments": arguments });
        let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params });
        writeln!(child.stdin.as_ref().unwrap(), "{call}").unwrap();
        let mut answer = String::new();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        output.read_line(&mut answer).unwrap();
        assert!(child.wait().unwrap().success());
        let _ = std::fs::remove_file(folder.join("MacOS/scrcpy-arm64.log"));
        answer
    };
    let refused = ask(json!({ "serial": "PHONE1", "showsTaps": true }));
    assert!(refused.contains("\"LEASE_HELD\""), "{refused}");
    assert!(
        !refused.contains(lease) && !refused.contains("ignore"),
        "{refused}"
    );
    for allowed in [
        json!({ "serial": "PHONE1", "showsTaps": false }),
        json!({ "serial": "PHONE1", "showsTaps": true, "lease": lease }),
    ] {
        let answer = ask(allowed);
        assert!(answer.contains("\"isError\":false"), "{answer}");
    }

    // And for Android Auto. The head unit counts as shown if it runs.
    write(
        "sdk/extras/google/auto/desktop-head-unit",
        &format!(
            "#!/bin/sh\necho shown >>'{}/MacOS/scrcpy-arm64.log'\n",
            folder.display()
        ),
    );
    let sdk = folder.join("sdk");
    let start = |args: &[&str]| {
        let variables = [("ANDROID_HOME", sdk.to_str().unwrap())];
        run(&[&["head-unit", "start"], args].concat(), &variables)
    };
    let refused = start(&[]);
    assert_eq!(refused["code"], "LEASE_HELD");
    assert_eq!(start(&["--lease", lease]), Value::Null);
    assert_eq!(start(&["--ignore-lease"]), Value::Null);
    let refused = command(&["head-unit", "open", "store"]).output().unwrap();
    let refused = String::from_utf8(refused.stdout).unwrap();
    assert!(refused.contains("\"LEASE_HELD\""), "{refused}");
    assert_eq!(records(), before);

    // And for apps. This adb leaves a line for each change.
    let log = folder.join("MacOS/scrcpy-arm64.log");
    write(
        "adb",
        &format!(
            "#!/bin/sh\ncase \"$*\" in
*dumpsys*) echo ' mFocusedApp=A{{1 u0 com.front/.Main t1}}'; exit;;
*uimode*) echo changed >>'{0}'; echo 'Night mode: yes'; echo adbuddy:ended:0; exit;;
*install*|*shell*) echo changed >>'{0}'
  echo com.a/.A; echo Success; case \"$*\" in *shell*) echo adbuddy:ended:0;; esac; exit;;
esac
printf 'List of devices attached\\nPHONE1 device model:M transport_id:1\\n\\n'\n",
            log.display()
        ),
    );
    write("a.apk", "");
    let apk = folder.join("a.apk");
    let changes: [&[&str]; 9] = [
        &["install", apk.to_str().unwrap()],
        &["app", "start", "com.a"],
        &["app", "stop", "com.a"],
        &["app", "restart", "com.a"],
        &["app", "clear", "--foreground"],
        &["app", "uninstall", "com.a"],
        &["open-link", "app:x"],
        &["device", "set", "dark-theme", "on"],
        &["device", "open-settings"],
    ];
    for change in changes {
        // `run` makes sure that a refused one changed nothing.
        assert_eq!(run(change, &[])["code"], "LEASE_HELD", "{change:?}");
        let with = |more: &[&str]| run(&[change, more].concat(), &[]);
        assert_eq!(with(&["--lease", lease]), Value::Null, "{change:?}");
        assert_eq!(with(&["--ignore-lease"]), Value::Null, "{change:?}");
    }
    let current = command(&["app", "current"]).output().unwrap();
    assert!(current.status.success() && !log.exists());

    fixture.data("hold --phone PHONE1");
    assert_eq!(mirror(&[], None)["code"], "PHONE_ON_HOLD");
    assert_eq!(mirror(&[], Some(lease))["code"], "PHONE_ON_HOLD");
    assert_eq!(mirror(&["--view-only"], None), Value::Null);
}

// The guard

/// A folder with the guard, and an `adb` that says how it was called.
struct Guard {
    fixture: Fixture,
}

impl Guard {
    /// `version` is what its `adb` says. The server has 41.
    fn new(version: u32) -> Self {
        let fixture = Fixture::new();
        let sdk = fixture.folder.path().join("sdk/platform-tools");
        std::fs::create_dir_all(&sdk).unwrap();
        let text = format!(
            "#!/bin/sh\nif [ \"$1\" = version ]; then echo 'Android Debug Bridge version 1.0.{version}'; exit; fi\n\
             echo \"$ADB_SERVER_SOCKET$ANDROID_ADB_SERVER_ADDRESS$ANDROID_ADB_SERVER_PORT$@\" >> \"$0.calls\"\nprintf 'serial=%s' \"$ANDROID_SERIAL\"\ncat\nexit 7\n"
        );
        std::fs::write(sdk.join("adb"), text).unwrap();
        std::fs::set_permissions(sdk.join("adb"), PermissionsExt::from_mode(0o755)).unwrap();
        let folder = fixture.folder.path().join("guard");
        std::fs::create_dir(&folder).unwrap();
        let program = env!("CARGO_BIN_EXE_adbuddy");
        std::os::unix::fs::symlink(program, folder.join("adb")).unwrap();
        Self { fixture }
    }

    fn lease(&self) -> String {
        let data = self.fixture.data("acquire --phone PHONE1 --purpose tests");
        data["lease"].as_str().unwrap().to_owned()
    }

    fn command(&self, args: &str) -> Command {
        let folder = self.fixture.folder.path();
        let like = self.fixture.command("status");
        let mut command = Command::new(folder.join("guard/adb"));
        command
            .args(args.split_whitespace())
            .env_clear()
            .envs(
                like.get_envs()
                    .filter_map(|(name, value)| Some((name, value?))),
            )
            .env("ANDROID_HOME", folder.join("sdk"))
            .stdin(std::process::Stdio::null());
        command
    }

    /// How the real `adb` was called since the last time.
    fn calls(&self) -> Vec<String> {
        let file = self
            .fixture
            .folder
            .path()
            .join("sdk/platform-tools/adb.calls");
        let calls = std::fs::read_to_string(&file).unwrap_or_default();
        let _ = std::fs::remove_file(file);
        calls.lines().map(str::to_owned).collect()
    }

    #[track_caller]
    fn refuses(&self, command: &mut Command, expected: &str) {
        let output = command.output().unwrap();
        let said = String::from_utf8(output.stderr).unwrap();
        assert!(said.starts_with("adb: refused by adbuddy: "), "{said}");
        assert!(said.contains(expected), "{said}");
        assert!(said.contains("\nhint: "), "{said}");
        assert_eq!((output.stdout, output.status.code()), (vec![], Some(1)));
        assert_eq!(self.calls(), [""; 0]);
    }
}

#[test]
fn the_guard_runs_a_command_on_the_leased_phone() {
    let guard = Guard::new(41);
    let lease = guard.lease();
    let port = guard.fixture.adb_port;
    for (args, serial) in [
        ("shell echo  -s x", None),
        ("-s PHONE1 shell echo -s x", Some("PHONE2")),
        ("shell echo -s x", Some("PHONE1")),
    ] {
        let mut command = guard.command(args);
        command.env("ADBUDDY_LEASE", &lease);
        serial.map(|serial| command.env("ANDROID_SERIAL", serial));
        let mut child = command
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b" input").unwrap();
        let output = child.wait_with_output().unwrap();
        // It became the real one: input, output and exit status are not in between.
        assert_eq!(output.stdout, b"serial= input", "{args}");
        assert_eq!(output.status.code(), Some(7));
        assert_eq!(guard.calls(), [format!("-P {port} -t 1 shell echo -s x")]);
    }
    let mut older = guard.command("reboot");
    assert_eq!(
        older.env("EMULATOR_LEASE", &lease).status().unwrap().code(),
        Some(7)
    );
    assert_eq!(guard.calls(), [format!("-P {port} -t 1 reboot")]);
}

#[test]
fn the_guard_keeps_commands_off_everything_else() {
    let guard = Guard::new(41);
    let lease = guard.lease();
    let with = |args: &str| {
        let mut command = guard.command(args);
        command.env("ADBUDDY_LEASE", &lease);
        command
    };
    guard.refuses(&mut guard.command("shell"), "no lease is named");
    guard.refuses(&mut with("kill-server"), "everyone's devices");
    guard.refuses(&mut with("-s PHONE2 shell"), "LEASE_WRONG_DEVICE");
    guard.refuses(
        with("wait-for-device").env("ANDROID_SERIAL", "emulator-5554"),
        "LEASE_WRONG_DEVICE",
    );
    guard.refuses(
        with("shell").env("EMULATOR_LEASE", "0123abcd"),
        "different leases",
    );
    guard.refuses(
        with("shell").env("ADBUDDY_LEASE", "0123abcd"),
        "LEASE_NOT_FOUND",
    );
    guard.refuses(
        with("shell").env("ANDROID_ADB_SERVER_ADDRESS", "10.0.0.1"),
        "LEASE_REMOTE",
    );
    let other = ["PHONE2", "PHONE2", "boot"];
    guard.fixture.phones.lock().unwrap().push(other);
    guard.refuses(&mut with("-s PHONE2 shell"), "LEASE_WRONG_DEVICE");

    guard.fixture.data(&format!("release --lease {lease}"));
    guard.refuses(&mut with("shell"), "LEASE_NOT_FOUND");
}

#[test]
fn what_touches_no_device_needs_no_lease_but_the_right_version() {
    let guard = Guard::new(41);
    let port = guard.fixture.adb_port;
    assert_eq!(
        guard.command("devices -l").status().unwrap().code(),
        Some(7)
    );
    assert_eq!(guard.command("help").status().unwrap().code(), Some(7));
    // Help asks no server, so its variables are left alone.
    assert_eq!(
        guard.calls(),
        [format!("-P {port} devices -l"), format!("{port}help")]
    );

    // It would end the server that everyone uses.
    let guard = Guard::new(40);
    let lease = guard.lease();
    let expected = "version 40 and the running adb server version 41";
    guard.refuses(&mut guard.command("devices"), expected);
    guard.refuses(
        guard.command("shell").env("ADBUDDY_LEASE", &lease),
        expected,
    );
    assert_eq!(guard.command("help").status().unwrap().code(), Some(7));
    // Without a server there is nothing to end.
    let mut command = guard.command("devices");
    let unused = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = unused.local_addr().unwrap().port();
    drop(unused);
    command.env("ANDROID_ADB_SERVER_PORT", port.to_string());
    assert_eq!(command.status().unwrap().code(), Some(7));
}

#[test]
fn the_guard_never_runs_itself() {
    let guard = Guard::new(41);
    let folder = guard.fixture.folder.path();
    let copy = folder.join("copy");
    std::fs::create_dir(&copy).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_adbuddy"), copy.join("adbuddy")).unwrap();
    std::os::unix::fs::symlink("adbuddy", copy.join("adb")).unwrap();
    let path = std::env::join_paths([folder.join("guard"), copy.clone()]).unwrap();
    let mut command = guard.command("help");
    command.env_remove("ANDROID_HOME").env("PATH", &path);
    guard.refuses(&mut command, "ADB_NOT_FOUND");
    guard.refuses(
        guard.command("help").env("ADB_PATH", copy.join("adb")),
        "ADB_INVALID",
    );

    // Something in between that hides it. It gives up by itself, should the guard not.
    let script = folder.join("wrapper");
    for exec in ["exec", ""] {
        let text = format!(
            "#!/bin/sh\necho >> \"$0.runs\"\n[ $(wc -l < \"$0.runs\") -gt 9 ] && exit\n{exec} '{}' \"$@\"\n",
            copy.join("adb").display()
        );
        std::fs::write(&script, text).unwrap();
        std::fs::set_permissions(&script, PermissionsExt::from_mode(0o755)).unwrap();
        guard.refuses(
            guard.command("help").env("ADB_PATH", &script),
            "leads back to adbuddy",
        );
        let runs = folder.join("wrapper.runs");
        assert_eq!(std::fs::read(&runs).unwrap(), b"\n");
        std::fs::remove_file(runs).unwrap();
    }
}

#[test]
fn the_guard_starts_no_server_beside_one_that_is_busy() {
    let guard = Guard::new(40);
    let lease = guard.lease();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut request = [0; 16];
            // Closes every other request, such as the one for the list of devices.
            if stream.read_exact(&mut request).is_ok() && &request == b"000chost:version" {
                stream.write_all(b"OKAY00040029").unwrap();
            }
        }
    });
    let mut command = guard.command("shell");
    command
        .env("ADBUDDY_LEASE", &lease)
        .env("ANDROID_ADB_SERVER_PORT", port.to_string());
    // An adb of version 40 would end it.
    guard.refuses(&mut command, "running adb server version 41");
}

#[test]
fn the_real_adb_uses_the_server_that_was_checked() {
    let guard = Guard::new(41);
    let lease = guard.lease();
    let port = guard.fixture.adb_port;
    for (args, expected) in [("shell", "-t 1 shell"), ("devices", "devices")] {
        let mut command = guard.command(args);
        command
            .env("ADBUDDY_LEASE", &lease)
            .env("ADB_SERVER_SOCKET", format!("tcp:{port}"))
            .env("ANDROID_ADB_SERVER_ADDRESS", "10.0.0.1");
        assert_eq!(command.status().unwrap().code(), Some(7));
        assert_eq!(guard.calls(), [format!("-P {port} {expected}")]);
    }
}

#[test]
fn a_server_that_was_replaced_meanwhile_is_noticed() {
    let guard = Guard::new(41);
    let lease = guard.lease();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let successor = std::thread::spawn(move || {
        let phones = [["PHONE1", "PHONE1", "boot"]];
        for stream in listener.incoming().flatten() {
            let mut start = [0; 14];
            while stream.peek(&mut start).unwrap() < start.len() {}
            if start.ends_with(b"host:tport") {
                // The answer comes from the old server, and another one is there by then.
                drop(listener);
                let mut next = Command::new("/usr/bin/nc");
                let port = port.to_string();
                let next = next.args(["-l", "127.0.0.1", &port]);
                let next = next
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                let mut next = next.spawn().unwrap();
                while !adbuddy_lease::host::listeners(port.parse().unwrap())
                    .unwrap()
                    .contains(&next.id().into())
                {
                    assert!(next.try_wait().unwrap().is_none(), "nc ended");
                }
                answer(stream, &phones);
                return next;
            }
            answer(stream, &phones);
        }
        unreachable!()
    });
    let mut command = guard.command("shell");
    command
        .env("ADBUDDY_LEASE", &lease)
        .env("ANDROID_ADB_SERVER_PORT", port.to_string());
    let output = command.output().unwrap();
    let mut next = successor.join().unwrap();
    next.kill().unwrap();
    next.wait().unwrap();
    let said = String::from_utf8(output.stderr).unwrap();
    assert!(said.contains("restarted meanwhile"), "{said}");
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(guard.calls(), [""; 0]);
}

#[test]
fn waits_for_a_phone_that_restarts() {
    let guard = Guard::new(41);
    let lease = guard.lease();
    guard.fixture.phones.lock().unwrap().clear();
    let mut command = guard.command("wait-for-device");
    let mut waiting = command.env("ADBUDDY_LEASE", &lease).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert!(waiting.try_wait().unwrap().is_none());
    let back = ["PHONE1", "PHONE1", "another boot"];
    guard.fixture.phones.lock().unwrap().push(back);
    let deadline = Instant::now() + Duration::from_secs(60);
    let ended = loop {
        if let Some(ended) = waiting.try_wait().unwrap() {
            break ended;
        }
        if Instant::now() > deadline {
            waiting.kill().unwrap();
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(ended.success());
    assert_eq!(guard.calls(), [""; 0]);
}

#[test]
fn sets_up_the_guard_beside_the_program() {
    let guard = Guard::new(41);
    let folder = guard.fixture.folder.path();
    let program = folder.join("bin/adbuddy");
    std::fs::create_dir(folder.join("bin")).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_adbuddy"), &program).unwrap();
    let run = |args: &str, path: &std::path::Path| {
        let mut command = guard.command(args);
        let envs: Vec<_> = command
            .get_envs()
            .filter_map(|(name, value)| Some((name.to_owned(), value?.to_owned())))
            .collect();
        command = Command::new(&program);
        let command = command.args(["guard", args]).env_clear().envs(envs);
        reply(command.env("PATH", path))["data"].clone()
    };
    let real = folder.join("sdk/platform-tools");
    let status = run("status", &real);
    assert_eq!(status["active"], false);
    assert_eq!(status["folder"], Value::Null);
    let made = folder.canonicalize().unwrap().join("bin/guard");
    for _ in 0..2 {
        assert_eq!(run("path", &real), json!({ "folder": made }));
    }
    let status = run("status", &made);
    assert_eq!(status["active"], true, "{status}");
    assert_eq!(status["adb"], json!(made.join("adb")));
    assert_eq!(status["folder"], json!(made));
    assert_eq!(status["real"]["path"], json!(real.join("adb")));

    // What is there already may be needed.
    std::fs::remove_file(made.join("adb")).unwrap();
    std::fs::write(made.join("adb"), "mine").unwrap();
    let mut command = Command::new(&program);
    let failed = reply(command.args(["guard", "path"]).env_clear());
    assert_eq!(failed["error"]["code"], "OUTPUT_FAILED");
    assert_eq!(std::fs::read(made.join("adb")).unwrap(), b"mine");
}

#[test]
fn leaves_an_app_as_it_was_signed() {
    let guard = Guard::new(41);
    let folder = guard.fixture.folder.path();
    let helpers = folder.join("My.app/Contents/Helpers");
    std::fs::create_dir_all(&helpers).unwrap();
    let program = helpers.join("adbuddy");
    std::fs::copy(env!("CARGO_BIN_EXE_adbuddy"), &program).unwrap();
    // It is the same through a link from elsewhere.
    let link = folder.join("adbuddy");
    std::os::unix::fs::symlink(&program, &link).unwrap();
    for program in [&program, &link] {
        let mut command = Command::new(program);
        let refused = reply(command.args(["guard", "path"]).env_clear());
        assert_eq!(refused["error"]["code"], "OUTPUT_FAILED");
        let message = refused["error"]["message"].as_str().unwrap();
        assert!(message.contains("part of an app"), "{message}");
    }
    assert_eq!(std::fs::read_dir(&helpers).unwrap().count(), 1);
}
