//! Runs `adbuddy lease` in the build that offers it, with its own folder and adb server.
#![cfg(all(target_os = "macos", target_arch = "aarch64", feature = "test-leases"))]

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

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
            for stream in listener.incoming() {
                answer(stream.unwrap(), &served.lock().unwrap());
            }
        });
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
        let mut command = Command::new(env!("CARGO_BIN_EXE_adbuddy"));
        command
            .arg("lease")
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
        String::from_utf8(text).ok()
    };
    let Some(first) = request() else {
        return;
    };
    let reply = if first == "host:devices" {
        let list = phones
            .iter()
            .map(|[serial, ..]| format!("{serial}\tdevice\n"));
        let list: String = list.collect();
        format!("{:04x}{list}", list.len()).into_bytes()
    } else {
        let serial = first.strip_prefix("host:transport:").unwrap();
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
fn never_uses_the_real_leases() {
    let fixture = Fixture::new();
    let real = std::env::home_dir().unwrap().join(".androperator/devices");
    let link = fixture.folder.path().join("link");
    std::os::unix::fs::symlink(real.ancestors().nth(2).unwrap(), &link).unwrap();
    let home = real.ancestors().nth(2).unwrap();
    for root in [
        Path::new(""),
        Path::new("devices"),
        &real,
        &home.join(".Androperator/Devices"),
        &real.join("leases"),
        home,
        &link.join(".androperator/devices"),
        // Another name for the same folder, and one that only leads there once made.
        &Path::new("/System/Volumes/Data").join(real.strip_prefix("/").unwrap()),
        &home.join("missing/../.androperator/devices"),
        // The disk takes these for the same letters, once the folder is there.
        &home.join(".androperator/device\u{17f}"),
        &fixture.folder.path().join("device\u{17f}"),
    ] {
        // It only reads, in case this ever fails.
        let mut command = fixture.command("check --lease 00000000");
        let reply = reply(command.env("ADBUDDY_TEST_LEASE_ROOT", root));
        assert_eq!(reply["error"]["code"], "LEASES_NOT_READY", "{root:?}");
    }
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
