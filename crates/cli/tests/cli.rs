//! Runs the real program against a stand-in for adb.

mod apps;
mod device;
mod droidsim;
mod logcat;
mod mcp;

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const PROGRAM: &str = env!("CARGO_BIN_EXE_adbuddy");
const PHONE: &str = "PHONE1 device usb:1-1 product:p model:Pixel_9 device:tokay transport_id:7";

/// A temporary home folder with a fake adb in it.
struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(scenario: &str) -> Self {
        // A released program could use this Mac's real leases.
        const { assert!(cfg!(debug_assertions), "run these without --release") };
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("out")).unwrap();
        let fixture = Self {
            root: root.canonicalize().unwrap(),
        };
        fixture.add_adb("adb");
        fs::write(fixture.path("scenario"), scenario).unwrap();
        fixture
    }

    /// A fake adb that lists `devices` and otherwise runs `scenario`.
    fn listing(devices: &[&str], scenario: &str) -> Self {
        let list = devices.join("\n");
        Self::new(&format!(
            "if [ \"$1\" = devices ]; then cat <<'END'\nList of devices attached\n{list}\n\nEND\nexit; fi\n{scenario}"
        ))
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn write(&self, name: &str, contents: impl AsRef<[u8]>) {
        fs::create_dir_all(self.path(name).parent().unwrap()).unwrap();
        fs::write(self.path(name), contents).unwrap();
    }

    fn add_adb(&self, name: &str) {
        self.link("adb", name);
    }

    fn link(&self, script: &str, name: &str) {
        fs::create_dir_all(self.path(name).parent().unwrap()).unwrap();
        let real = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(script);
        symlink(real, self.path(name)).unwrap();
    }

    /// Puts a program that draws on images beside a program of our own.
    fn add_media(&self, scenario: &str) {
        self.link("media", "bin/adbuddy-media");
        fs::hard_link(PROGRAM, self.path("bin/adbuddy")).unwrap();
        self.write("media", scenario);
    }

    /// The program with nothing inherited from whoever runs the tests.
    fn bare(&self, args: &[&str]) -> Command {
        let own = self.path("bin/adbuddy");
        let mut command = Command::new(if own.exists() { own } else { PROGRAM.into() });
        command
            .args(args)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &self.root)
            .current_dir(&self.root)
            .stdin(Stdio::null());
        // A shell starts background jobs with Ctrl-C ignored, which programs inherit.
        // SAFETY: `signal` may be called between fork and exec.
        unsafe {
            command.pre_exec(|| {
                for number in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
                    libc::signal(number, libc::SIG_DFL);
                }
                Ok(())
            });
        }
        command
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.bare(args);
        command.env("ADB_PATH", self.path("adb"));
        command
    }

    fn run(&self, args: &[&str]) -> Reply {
        Reply::from(self.command(args).output().unwrap())
    }

    fn lines(&self, name: &str) -> Vec<String> {
        let text = fs::read_to_string(self.path(name)).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }

    /// Files in the output folder.
    fn outputs(&self) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(self.path("out"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn wait_for(&self, name: &str) -> String {
        let give_up = Instant::now() + Duration::from_secs(20);
        loop {
            match fs::read_to_string(self.path(name)) {
                Ok(text) if text.ends_with('\n') => return text.trim().to_owned(),
                _ if Instant::now() > give_up => panic!("{name} was never written"),
                _ => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::set_permissions(self.path("locked"), fs::Permissions::from_mode(0o755));
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[derive(Debug)]
struct Reply {
    exit: Option<i32>,
    json: Value,
}

impl From<Output> for Reply {
    fn from(output: Output) -> Self {
        assert_eq!(output.status.signal(), None);
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "",
            "wrote to stderr"
        );
        Self {
            exit: output.status.code(),
            json: one_object(&output.stdout),
        }
    }
}

fn one_object(bytes: &[u8]) -> Value {
    let text = std::str::from_utf8(bytes).unwrap();
    assert_eq!(text.matches('\n').count(), 1, "not one line: {text}");
    let json: Value = serde_json::from_str(text).unwrap();
    assert_eq!(json["protocolVersion"], 1);
    json
}

impl Reply {
    #[track_caller]
    fn data(&self) -> &Value {
        assert_eq!(
            (self.exit, &self.json["ok"]),
            (Some(0), &json!(true)),
            "{self:?}"
        );
        &self.json["data"]
    }

    #[track_caller]
    fn error(&self, code: &str) -> &Value {
        assert_eq!(
            (self.exit, &self.json["ok"]),
            (Some(1), &json!(false)),
            "{self:?}"
        );
        assert_eq!(self.json["error"]["code"], code, "{self:?}");
        &self.json["error"]
    }
}

fn is_gone(pid: &str) -> bool {
    let pid: i32 = pid.parse().unwrap();
    (0..300).any(|_| {
        std::thread::sleep(Duration::from_millis(10));
        // SAFETY: signal 0 only checks that the process exists.
        unsafe { libc::kill(pid, 0) != 0 }
    })
}

fn signal(child: &Child, signal: i32) {
    // SAFETY: the child has not been waited for, so its ID is still its own.
    assert_eq!(unsafe { libc::kill(child.id() as i32, signal) }, 0);
}

/// A complete 2 × 3 image. The checksums are not real; nothing here decodes it.
fn png() -> Vec<u8> {
    png_of(2, 3)
}

fn png_of(width: u8, height: u8) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    bytes.extend([0, 0, 0, width, 0, 0, 0, height]);
    bytes.extend(b"\x08\x06\0\0\0crc!");
    bytes.extend(b"\0\0\0\x04IDATdatacrc!");
    bytes.extend(b"\0\0\0\0IENDcrc!");
    bytes
}

/// One connected phone whose `screencap` runs `scenario`, with the image in `image.png`.
fn phone(scenario: &str) -> Fixture {
    let fixture = Fixture::listing(&[PHONE], scenario);
    fixture.write("image.png", png());
    fixture
}

const SEND_IMAGE: &str = "cat \"$folder/image.png\"";
const SAVE: [&str; 3] = ["screenshot", "--output", "out/shot.png"];

// Contract

#[test]
fn reports_wrong_usage_as_json() {
    const ID: &str = "0123abcd";
    let fixture = Fixture::new("");
    for args in [
        &[][..],
        &["nope"],
        &["devices", "--nope"],
        &["devices", "--timeout", "5"],
        &["devices", "--watch", "--timeout", "5s"],
        &["screenshot"],
        &["screenshot", "--output", "a", "--display", "x; reboot"],
        &["screenshot", "--output", "a", "--folder", "b"],
        &["screenshot", "--output", "a", "--label"],
        &["screenshot", "--folder", "a", "--original"],
        &["screenshot", "--folder", "a", "--overwrite"],
        &["emulator"],
        &["emulator", "start"],
        &["emulator", "start", "A", "B"],
        &["emulator", "start", "A", "--mode", "warm"],
        &["emulator", "start", "A", "--reuse", "--mode", "wipe"],
        &["emulator", "start", "A", "--reuse", "--mode", "cold"],
        &["emulator", "start", "A", "--lease", ID, "--mode", "quick"],
        &["emulator", "start", "A", "--lease", "XYZ"],
        &["emulator", "stop"],
        &["emulator", "stop", "A", "--device", "emulator-5554"],
        &["lease"],
        &["lease", "extend"],
        &["lease", "status", "--stop"],
        &["lease", "holder"],
        &["lease", "holder", "--device", " "],
        &["lease", "check"],
        &["lease", "check", "--lease", "XYZ"],
        &["lease", "check", "--lease", ID, "--device", " "],
        &["lease", "check", "--lease", ID, "--avd", ""],
        &["lease", "acquire"],
        &["lease", "acquire", "--purpose", " "],
        &[
            "lease",
            "acquire",
            "--purpose",
            "p",
            "--avd",
            "A",
            "--api",
            "35",
        ],
        &[
            "lease",
            "acquire",
            "--purpose",
            "p",
            "--avd",
            "A",
            "--avd",
            "B",
        ],
        &["lease", "acquire", "--purpose", "p", "--take-running"],
        &["lease", "acquire", "--purpose", "p", "--reclaim"],
        &[
            "lease",
            "acquire",
            "--purpose",
            "p",
            "--phone",
            "A",
            "--avd",
            "B",
        ],
        &[
            "lease",
            "acquire",
            "--purpose",
            "p",
            "--phone",
            "A",
            "--take-running",
        ],
        &[
            "lease",
            "acquire",
            "--purpose",
            "p",
            "--phone",
            "A",
            "--boot-timeout",
            "5m",
        ],
        &[
            "lease",
            "acquire",
            "--purpose",
            "p",
            "--phone",
            "A",
            "--window",
        ],
        &["lease", "acquire", "--purpose", "p", "--port", "5555"],
        &["lease", "acquire", "--purpose", "p", "--port", "5586"],
        &["lease", "acquire", "--purpose", "p", "--api", "0"],
        &["lease", "acquire", "--purpose", "p", "--form", "watch"],
        &["lease", "acquire", "--purpose", "p", "--ttl", "3600"],
        &["lease", "acquire", "--purpose", "p", "--ttl", "99999h"],
        &["lease", "renew", "--lease", ID, "--stop"],
        &["lease", "release"],
        &["lease", "recover"],
        &["lease", "hold", "--phone", "A", "--note", ""],
        &["lease", "unhold", "--phone", "A", "--note", "n"],
        &["lease", "maintenance"],
        &["lease", "maintenance", "maybe"],
    ] {
        let reply = fixture.run(args);
        assert_eq!(reply.exit, Some(2), "{args:?}");
        assert_eq!(reply.json["error"]["code"], "USAGE", "{args:?}");
        assert_ne!(reply.json["error"]["message"], "", "{args:?}");
    }
    assert!(fixture.lines("calls").is_empty(), "ran adb");
}

#[test]
fn describes_itself() {
    let fixture = Fixture::new("");
    let version = fixture.run(&["version"]);
    assert_eq!(version.data()["version"], env!("CARGO_PKG_VERSION"));
    let capabilities = fixture.run(&["capabilities"]);
    assert_eq!(
        capabilities.data()["commands"],
        json!([
            "devices",
            "avds",
            "screenshot",
            "mirror",
            "record",
            "install",
            "app",
            "open-link",
            "device",
            "logcat",
            "emulator",
            "droidsim",
            "head-unit",
            "lease",
            "guard",
            "settings",
            "mcp",
            "version",
            "capabilities"
        ])
    );
    let is_supported = cfg!(all(target_os = "macos", target_arch = "aarch64"));
    assert_eq!(capabilities.data()["leases"]["available"], is_supported);
    let droidsim = &capabilities.data()["droidsim"];
    assert_eq!(droidsim["available"], false);
    let is_missing = droidsim["reason"] == "DroidSim is not set up on this Mac.";
    assert_eq!(is_missing, is_supported);
    let help = fixture.command(&["--help"]).output().unwrap();
    assert!(help.status.success() && help.stdout.starts_with(b"Work with"));
}

#[test]
fn an_undelivered_answer_is_a_failure() {
    let fixture = Fixture::new("");
    let mut command = fixture.command(&["version"]);
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let output = command.stdout(writer).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stderr, b"");
}

#[test]
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn offers_leases_only_on_apple_silicon() {
    let fixture = Fixture::new("");
    // Not even if someone knows how the tests get them.
    fixture.write("devices/made-for-tests", "");
    for args in [
        &["lease", "status"][..],
        &["lease", "holder", "--device", "PHONE1"],
    ] {
        let mut command = fixture.command(args);
        command.env("ADBUDDY_TEST_LEASE_ROOT", fixture.path("devices"));
        let reply = Reply::from(command.output().unwrap());
        assert!(reply.error("LEASE_UNSUPPORTED_PLATFORM")["hint"].is_string());
    }
    let left = std::fs::read_dir(fixture.path("devices")).unwrap();
    assert_eq!(left.count(), 1);
    let capabilities = fixture.run(&["capabilities"]);
    let leases = json!({ "available": false, "reason": "unsupportedPlatform" });
    assert_eq!(capabilities.data()["leases"], leases);
}

#[test]
fn starts_no_emulator_where_that_needs_leases() {
    let is_supported = cfg!(all(target_os = "macos", target_arch = "aarch64"));
    let fixture = Fixture::listing(&[], "exit 1");
    for args in [
        &["emulator", "start", "None"][..],
        &["emulator", "stop", "None"],
    ] {
        let code = if is_supported {
            // This is a debug build, and no folder for tests is named.
            "LEASES_NOT_READY"
        } else {
            "EMULATOR_NOT_FOUND"
        };
        assert!(fixture.run(args).error(code)["hint"].is_string());
    }
    if !is_supported {
        let args = ["emulator", "start", "None", "--lease", "0123abcd"];
        fixture.run(&args).error("LEASE_UNSUPPORTED_PLATFORM");
    }
}

// Finding adb

#[test]
fn finds_adb_in_order() {
    let fixture = Fixture::listing(&[], "");
    for place in [
        "option/adb",
        "sdk/platform-tools/adb",
        "variable/adb",
        "home/platform-tools/adb",
        "root/platform-tools/adb",
        "path/adb",
        "Library/Android/sdk/platform-tools/adb",
    ] {
        fixture.add_adb(place);
        let folder = fixture.path(place);
        fs::copy(
            fixture.path("scenario"),
            folder.parent().unwrap().join("scenario"),
        )
        .unwrap();
    }
    let in_fixture = |name: &str| fixture.path(name).into_os_string();
    let mut path = in_fixture("path");
    path.push(":/usr/bin:/bin");
    let mut variables = vec![
        ("ADB_PATH", in_fixture("variable/adb")),
        ("ANDROID_HOME", in_fixture("home")),
        ("ANDROID_SDK_ROOT", in_fixture("root")),
        ("PATH", path),
    ];
    let run = |options: &[&str], variables: &[(&str, std::ffi::OsString)]| {
        let mut command = fixture.bare(&[&["devices"], options].concat());
        command.envs(variables.iter().cloned());
        let reply = Reply::from(command.output().unwrap());
        let adb = &reply.data()["adb"];
        let path = Path::new(adb["path"].as_str().unwrap());
        let place = path.strip_prefix(&fixture.root).unwrap();
        (
            adb["source"].as_str().unwrap().to_owned(),
            place.to_str().unwrap().to_owned(),
        )
    };
    let found = |source: &str, place: &str| (source.to_owned(), place.to_owned());

    assert_eq!(
        run(&["--adb", "option/adb"], &variables),
        found("--adb", "option/adb")
    );
    assert_eq!(
        run(&["--sdk", "sdk"], &variables),
        found("--sdk", "sdk/platform-tools/adb")
    );
    for (source, place) in [
        ("ADB_PATH", "variable/adb"),
        ("ANDROID_HOME", "home/platform-tools/adb"),
        ("ANDROID_SDK_ROOT", "root/platform-tools/adb"),
        ("PATH", "path/adb"),
    ] {
        assert_eq!(run(&[], &variables), found(source, place));
        variables.remove(0);
    }
    // As when a Mac app is opened from Finder.
    assert_eq!(
        run(&[], &[]),
        found("standardLocation", "Library/Android/sdk/platform-tools/adb")
    );
}

#[test]
fn never_replaces_an_explicit_choice() {
    let fixture = Fixture::listing(&[], "");
    fixture.add_adb("good/platform-tools/adb");
    fixture.write("plain", "not a program");
    symlink(PROGRAM, fixture.path("ourselves")).unwrap();
    for (path, problem) in [
        ("missing", "does not exist"),
        ("plain", "is not a program"),
        ("out", "is not a program"),
        ("ourselves", "is adbuddy itself"),
        ("", "blank"),
    ] {
        let mut command = fixture.bare(&["devices"]);
        command.env("ANDROID_HOME", fixture.path("good"));
        command.env(
            "ADB_PATH",
            if path.is_empty() {
                PathBuf::new()
            } else {
                fixture.path(path)
            },
        );
        let reply = Reply::from(command.output().unwrap());
        let message = reply.error("ADB_INVALID")["message"].as_str().unwrap();
        assert!(message.contains(problem), "{path}: {message}");
    }
    // A blank folder must not mean the current one.
    fixture.add_adb("platform-tools/adb");
    fixture.write("platform-tools/scenario", "echo List of devices attached");
    for sdk in ["nowhere", " "] {
        fixture.run(&["devices", "--sdk", sdk]).error("ADB_INVALID");
    }
}

#[test]
fn skips_unusable_places_and_ourselves() {
    let fixture = Fixture::listing(&[], "");
    fs::create_dir(fixture.path("guard")).unwrap();
    symlink(PROGRAM, fixture.path("guard/adb")).unwrap();
    let path = format!("guard:{0}/guard:{0}", fixture.root.display());
    let output = fixture
        .bare(&["devices"])
        .env("ANDROID_HOME", " ")
        .env("ANDROID_SDK_ROOT", fixture.path("nowhere"))
        .env("PATH", path + ":/usr/bin:/bin")
        .output()
        .unwrap();
    let reply = Reply::from(output);
    assert_eq!(reply.data()["adb"]["source"], "PATH");
    assert_eq!(
        reply.data()["adb"]["path"],
        fixture.path("adb").to_str().unwrap()
    );
}

#[test]
fn says_where_it_looked_for_adb() {
    let fixture = Fixture::new("");
    let mut command = fixture.bare(&["devices"]);
    command.env("PATH", fixture.path("empty"));
    let reply = Reply::from(command.output().unwrap());
    let searched = reply.error("ADB_NOT_FOUND")["details"]["searched"].clone();
    let expected = [
        "empty/adb",
        "Library/Android/sdk/platform-tools/adb",
        "Android/Sdk/platform-tools/adb",
    ]
    .map(|place| fixture.path(place).to_str().unwrap().to_owned());
    assert_eq!(searched, json!(expected));
}

// Devices

const EMULATOR: &str =
    "emulator-5554 device product:s model:sdk_gphone device:emu64a transport_id:4";

#[test]
fn lists_devices_with_their_identity() {
    let fixture = Fixture::listing(
        &[
            PHONE,
            EMULATOR,
            "emulator-5585 device model:x device:droidsim transport_id:9",
            "PHONE2 unauthorized usb:1-2 transport_id:11",
        ],
        r#"case "$*" in
        "-s emulator-5554 emu avd name") printf 'Pixel_9\r\nOK\r\n';;
        "-s emulator-5554 emu avd path") printf '%s\r\nOK\r\n' "$folder/link.avd";;
        "-s emulator-5585 shell getprop ro.droidsim.instance") echo my-app;;
        *) exit 9;;
        esac"#,
    );
    fs::create_dir(fixture.path("real.avd")).unwrap();
    symlink(fixture.path("real.avd"), fixture.path("link.avd")).unwrap();
    let reply = fixture.run(&["devices"]);
    let devices = &reply.data()["devices"];
    assert_eq!(
        devices[0],
        json!({
            "serial": "PHONE1", "state": "device", "adbState": "device", "kind": "physical",
            "name": "Pixel 9", "model": "Pixel_9", "product": "p", "device": "tokay",
            "transportId": "7", "avd": null, "droidsim": null, "identityError": null,
        })
    );
    assert_eq!(devices[1]["name"], "Pixel_9");
    assert_eq!(devices[1]["kind"], "emulator");
    assert_eq!(
        devices[1]["avd"],
        json!({ "name": "Pixel_9", "path": fixture.path("real.avd") })
    );
    assert_eq!(devices[2]["kind"], "droidsim");
    assert_eq!(devices[2]["droidsim"], json!({ "instance": "my-app" }));
    assert_eq!(devices[3]["state"], "unauthorized");
    assert_eq!(devices.as_array().unwrap().len(), 4);
}

#[test]
fn nothing_connected_is_not_an_error() {
    let reply = Fixture::listing(&[], "").run(&["devices"]);
    assert_eq!(reply.data()["devices"], json!([]));
    assert!(reply.json["hint"].is_string());
}

#[test]
fn a_stuck_emulator_does_not_hide_the_others() {
    let other = EMULATOR.replace("5554", "5556");
    let fixture = Fixture::listing(
        &[EMULATOR, &other],
        r#"case "$*" in
        *5554*) exec sleep 60;;
        *name) printf 'Tablet\nOK\n';;
        *path) printf '/avds/Tablet.avd\nOK\n';;
        esac"#,
    );
    let start = Instant::now();
    let reply = fixture.run(&["devices", "--timeout", "50s"]);
    assert!(start.elapsed() < Duration::from_secs(40), "waited for it");
    let devices = &reply.data()["devices"];
    assert_eq!(devices[0]["avd"], Value::Null);
    assert_eq!(devices[0]["name"], "emulator-5554");
    assert!(devices[0]["identityError"].is_string());
    assert_eq!(devices[1]["avd"]["name"], "Tablet");
}

#[test]
fn reports_adb_failures() {
    let reply = Fixture::new("echo 'cannot connect to daemon' >&2; exit 1").run(&["devices"]);
    let error = reply.error("ADB_FAILED");
    assert_eq!(error["details"]["adbOutput"], "cannot connect to daemon");
    assert_eq!(error["details"]["exitCode"], 1);

    let start = Instant::now();
    let fixture = Fixture::new("echo $$ >\"$folder/pid\"; exec sleep 60");
    fixture
        .run(&["devices", "--timeout", "1s"])
        .error("TIMEOUT");
    assert!(start.elapsed() < Duration::from_secs(20));
    assert!(is_gone(&fixture.wait_for("pid")));
}

#[test]
fn stops_cleanly_when_asked() {
    for number in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        let fixture =
            Fixture::new("trap '' INT TERM HUP; echo $$ >\"$folder/pid\"; sleep 60; sleep 60");
        let child = fixture
            .command(&["devices", "--timeout", "50s"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let pid = fixture.wait_for("pid");
        signal(&child, number);
        Reply::from(child.wait_with_output().unwrap()).error("CANCELED");
        assert!(is_gone(&pid));
    }
}

#[test]
fn works_when_started_with_child_signals_ignored() {
    let fixture = Fixture::listing(&[PHONE], "");
    let mut command = fixture.command(&["devices"]);
    // SAFETY: `signal` may be called between fork and exec.
    unsafe {
        command.pre_exec(|| {
            libc::signal(libc::SIGCHLD, libc::SIG_IGN);
            Ok(())
        });
    }
    Reply::from(command.output().unwrap()).data();
}

#[test]
fn keeps_an_ignored_hangup_ignored() {
    let fixture = Fixture::listing(
        &[EMULATOR],
        "echo $$ >\"$folder/pid\"; sleep 1; printf 'Tablet\\nOK\\n'",
    );
    let mut command = Command::new("/usr/bin/nohup");
    command
        .args([PROGRAM, "devices"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("ADB_PATH", fixture.path("adb"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let child = command.spawn().unwrap();
    fixture.wait_for("pid");
    signal(&child, libc::SIGHUP);
    let output = child.wait_with_output().unwrap();
    assert_eq!(one_object(&output.stdout)["ok"], true);
}

// AVDs

#[test]
fn lists_avds_and_says_what_is_wrong_with_broken_ones() {
    let fixture = Fixture::new("");
    let avd = |name: &str, pointer: &str, config: &str| {
        fixture.write(&format!(".android/avd/{name}.ini"), pointer);
        fixture.write(&format!(".android/avd/{name}.avd/config.ini"), config);
    };
    let home = fixture.path(".android/avd");
    avd(
        "Fold",
        &format!(
            "path = {}/Fold.avd\npath.rel=avd/Fold.avd\ntarget=android-35\n",
            home.display()
        ),
        "# comment\nPlayStore.enabled = no\nabi.type=arm64-v8a\nhw.device.name=pixel_fold\nhw.lcd.width=2076\nhw.lcd.height = 2152\nhw.lcd.density=390\nimage.sysdir.1 = system-images/android-37.2/google_apis_playstore/arm64-v8a/\n",
    );
    avd(
        "Beta",
        "path=/moved/Beta.avd\npath.rel=avd/Beta.avd\n",
        "image.sysdir.1=system-images/android-Baklava/google_apis/x86_64/\n",
    );
    avd("Old", "target=android-25\n", "tag.id=google_apis\n");
    avd("Empty", "", "");
    let sdk = "share/android-commandlinetools/system-images/android-35/google_apis/arm64-v8a/";
    avd("PrefixA", "", &format!("image.sysdir.1={sdk}\n"));
    avd(
        "PrefixB",
        "",
        "image.sysdir.1=/opt/android-sdk/system-images/android-30/default/x86_64\n",
    );
    avd(
        "PrefixC",
        "target=android-34\n",
        "image.sysdir.1=/opt/android-images/mine/\n",
    );
    avd(
        "Extension",
        "",
        "image.sysdir.1=system-images/android-35-ext15/google_apis/arm64-v8a/\n",
    );
    fixture.write(".android/avd/Gone.ini", "path=/moved/Gone.avd\n");
    fs::create_dir(home.join("NoConfig.avd")).unwrap();
    fixture.write(".android/avd/NoConfig.ini", "");
    fs::create_dir(home.join("NoPointer.avd")).unwrap();
    fixture.write(
        ".android/avd/Alias.ini",
        format!("path={}/Fold.avd\n", home.display()),
    );

    // Needs no adb.
    let reply = Reply::from(fixture.bare(&["avds"]).output().unwrap());
    let data = reply.data();
    assert_eq!(
        data["avdHome"],
        json!({ "path": home, "source": "standardLocation", "exists": true })
    );
    let avds = data["avds"].as_array().unwrap();
    let find = |name: &str| avds.iter().find(|avd| avd["name"] == name).unwrap();
    let names: Vec<_> = avds
        .iter()
        .map(|avd| avd["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "Alias",
            "Beta",
            "Empty",
            "Extension",
            "Fold",
            "Gone",
            "NoConfig",
            "Old",
            "PrefixA",
            "PrefixB",
            "PrefixC"
        ]
    );
    assert_eq!(
        *find("Fold"),
        json!({
            "name": "Fold", "path": home.join("Fold.avd"), "apiLevel": "37.2",
            "abi": "arm64-v8a", "playStore": true, "deviceProfile": "pixel_fold",
            "systemImage": "system-images;android-37.2;google_apis_playstore;arm64-v8a",
            "screen": { "width": 2076, "height": 2152, "densityDpi": 390 },
            "problem": null, "lease": null,
        })
    );
    assert_eq!(find("Beta")["screen"], Value::Null);
    // This debug build may not look, which is no reason to leave out the AVDs.
    let has_leases = cfg!(all(target_os = "macos", target_arch = "aarch64"));
    let code = has_leases.then_some("LEASES_NOT_READY");
    assert_eq!(data["leaseError"]["code"], json!(code));
    assert_eq!(find("Alias")["path"], find("Fold")["path"]);
    assert_eq!(find("Beta")["apiLevel"], "Baklava");
    assert_eq!(find("Beta")["path"], json!(home.join("Beta.avd")));
    assert_eq!(find("Beta")["playStore"], false);
    assert_eq!(find("Old")["apiLevel"], "25");
    assert_eq!(find("Old")["problem"], Value::Null);
    assert_eq!(find("Empty")["problem"], "missingConfig");
    assert_eq!(find("NoConfig")["problem"], "missingConfig");
    assert_eq!(find("Gone")["problem"], "missingFolder");
    // Not known, rather than known to be missing.
    assert_eq!(find("Gone")["playStore"], Value::Null);
    assert_eq!(find("Empty")["playStore"], Value::Null);
    assert_eq!(find("Extension")["apiLevel"], "35");
    // The setting can start with the SDK's own folder, whose name can look like a level.
    let image =
        |name: &str| [&find(name)["apiLevel"], &find(name)["systemImage"]].map(Value::clone);
    assert_eq!(
        image("PrefixA"),
        ["35", "system-images;android-35;google_apis;arm64-v8a"].map(Value::from)
    );
    assert_eq!(
        image("PrefixB"),
        ["30", "system-images;android-30;default;x86_64"].map(Value::from)
    );
    assert_eq!(image("PrefixC"), [json!("34"), Value::Null]);
}

#[test]
fn says_how_much_room_avds_take() {
    let fixture = Fixture::new("");
    fixture.write(".android/avd/Pixel.ini", "");
    fixture.write(".android/avd/Pixel.avd/config.ini", "a=b");
    fixture.write(".android/avd/Gone.ini", "path=/moved/Gone.avd\n");
    let folder = fixture.path(".android/avd/Pixel.avd");
    let bytes = || {
        let reply = Reply::from(fixture.bare(&["avds", "--storage"]).output().unwrap());
        assert_eq!(reply.data()["avds"][0]["diskBytes"], Value::Null);
        reply.data()["avds"][1]["diskBytes"].as_u64().unwrap()
    };
    let before = bytes();
    fixture.write(
        ".android/avd/Pixel.avd/snapshots/one/ram.bin",
        "x".repeat(1_000_000),
    );
    let after = bytes();
    assert!(
        (1_000_000..1_200_000).contains(&(after - before)),
        "{before} {after}"
    );
    // Another name takes no room, nor does what a link leads to, nor a file's empty parts.
    fs::hard_link(folder.join("snapshots/one/ram.bin"), folder.join("again")).unwrap();
    fs::write(fixture.path("elsewhere"), "x".repeat(1_000_000)).unwrap();
    symlink(fixture.path("elsewhere"), folder.join("link")).unwrap();
    File::create(folder.join("sparse"))
        .unwrap()
        .set_len(1 << 30)
        .unwrap();
    assert!(bytes() - after < 100_000);

    let reply = Reply::from(fixture.bare(&["avds"]).output().unwrap());
    assert!(reply.data()["avds"][1].get("diskBytes").is_none());
}

#[test]
fn chooses_the_avd_folder() {
    let fixture = Fixture::new("");
    let run = |variables: &[(&str, &str)]| {
        let mut command = fixture.bare(&["avds"]);
        for (name, folder) in variables {
            command.env(name, fixture.path(folder));
        }
        Reply::from(command.output().unwrap())
    };
    let user = ("ANDROID_USER_HOME", "user");
    let reply = run(&[user, ("ANDROID_AVD_HOME", "avds")]);
    assert_eq!(
        reply.data()["avdHome"],
        json!({ "path": fixture.path("avds"), "source": "ANDROID_AVD_HOME", "exists": false })
    );
    assert_eq!(reply.data()["avds"], json!([]));
    assert!(reply.json["hint"].is_string());
    let reply = run(&[user]);
    assert_eq!(
        reply.data()["avdHome"]["path"],
        json!(fixture.path("user/avd"))
    );
    fixture.write("file", "");
    run(&[("ANDROID_AVD_HOME", "file")]).error("AVD_HOME_UNREADABLE");
}

#[test]
fn an_unreadable_avd_folder_is_not_an_empty_one() {
    // SAFETY: takes no arguments.
    if unsafe { libc::geteuid() } == 0 {
        return; // Root can read everything.
    }
    let fixture = Fixture::new("");
    fs::create_dir(fixture.path("locked")).unwrap();
    fs::set_permissions(fixture.path("locked"), fs::Permissions::from_mode(0o000)).unwrap();
    let mut command = fixture.bare(&["avds"]);
    command.env("ANDROID_AVD_HOME", fixture.path("locked"));
    Reply::from(command.output().unwrap()).error("AVD_HOME_UNREADABLE");
}

// Screenshots

#[test]
fn saves_a_screenshot() {
    let fixture = phone(&format!("echo SECRET1 >&2; {SEND_IMAGE}"));
    let reply = fixture.run(&SAVE);
    assert_eq!(
        *reply.data(),
        json!({
            "device": { "serial": "PHONE1", "kind": "physical" },
            "output": fixture.path("out/shot.png"), "display": null,
            "width": 2, "height": 3, "bytes": png().len(), "diagnosticBytes": 8,
            "original": null, "halfSize": null, "frame": null,
        })
    );
    assert_eq!(fs::read(fixture.path("out/shot.png")).unwrap(), png());
    assert_eq!(fixture.outputs(), ["shot.png"]);
    assert_eq!(
        fixture.lines("calls"),
        ["devices -l", "-t 7 shell -T screencap -p"]
    );
    // An ordinary file, unlike an incomplete one.
    fixture.write("out/ordinary", "");
    let mode = |name: &str| fixture.path(name).metadata().unwrap().permissions().mode();
    assert_eq!(mode("out/shot.png"), mode("out/ordinary"));
}

#[test]
fn captures_the_display_asked_for() {
    let fixture = phone(SEND_IMAGE);
    // Larger than many JSON readers can hold as a number.
    let display = "4619827677550801152";
    let reply = fixture.run(&[&SAVE[..], &["--display", display]].concat());
    assert_eq!(reply.data()["display"], display);
    assert_eq!(
        fixture.lines("calls")[1],
        format!("-t 7 shell -T screencap -p -d {display}")
    );
}

#[test]
fn chooses_the_device() {
    let second = "PHONE2 device model:B transport_id:8";
    let locked = "PHONE3 unauthorized transport_id:9";
    let run = |devices: &[&str], option: Option<&str>, variable: Option<&str>| {
        let fixture = Fixture::listing(devices, SEND_IMAGE);
        fixture.write("image.png", png());
        let mut args = SAVE.to_vec();
        args.extend(option.iter().flat_map(|serial| ["--device", serial]));
        let mut command = fixture.command(&args);
        if let Some(serial) = variable {
            command.env("ANDROID_SERIAL", serial);
        }
        let reply = Reply::from(command.output().unwrap());
        assert!(fixture.lines("serials").iter().all(|line| line == "unset"));
        reply
    };
    let chosen = |reply: Reply| reply.data()["device"]["serial"].clone();

    assert_eq!(chosen(run(&[PHONE, locked], None, None)), "PHONE1");
    assert_eq!(
        chosen(run(&[PHONE, second], None, Some("PHONE2"))),
        "PHONE2"
    );
    assert_eq!(
        chosen(run(&[PHONE, second], Some("PHONE1"), Some("PHONE2"))),
        "PHONE1"
    );
    let reply = run(&[PHONE, second, locked], None, None);
    assert_eq!(
        reply.error("DEVICE_AMBIGUOUS")["details"]["ready"],
        json!(["PHONE1", "PHONE2"])
    );
    let reply = run(&[locked], None, None);
    assert_eq!(
        reply.error("NO_DEVICE")["details"]["connected"],
        json!(["PHONE3"])
    );
    run(&[], None, None).error("NO_DEVICE");
    run(&[PHONE], Some("PHONE2"), None).error("DEVICE_NOT_FOUND");
    let reply = run(&[PHONE, locked], Some("PHONE3"), None);
    assert_eq!(
        reply.error("DEVICE_NOT_READY")["details"]["state"],
        "unauthorized"
    );
}

#[test]
fn keeps_incomplete_images_apart_and_private() {
    let whole = png();
    for (scenario, code) in [
        ("head -c 30 \"$folder/image.png\"", "INVALID_IMAGE"),
        ("cat \"$folder/image.png\"; echo extra", "INVALID_IMAGE"),
        (
            "cat \"$folder/image.png\"; echo SECRET1 >&2; exit 1",
            "CAPTURE_FAILED",
        ),
        ("cat \"$folder/image.png\"; kill -9 $$", "CAPTURE_FAILED"),
        ("cat \"$folder/image.png\"; exec sleep 60", "TIMEOUT"),
    ] {
        let fixture = phone(scenario);
        // Long enough to receive the image on a busy computer.
        let timeout = if code == "TIMEOUT" { "5s" } else { "50s" };
        let reply = fixture.run(&[&SAVE[..], &["--timeout", timeout]].concat());
        let details = &reply.error(code)["details"];
        assert!(!reply.json.to_string().contains("SECRET1"));
        let partial = PathBuf::from(details["partialPath"].as_str().unwrap());
        assert_eq!(partial.parent(), Some(&*fixture.path("out")));
        assert_eq!(partial.extension().unwrap(), "partial");
        assert_eq!(
            partial.metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
        let bytes = fs::read(&partial).unwrap();
        assert_eq!(details["receivedBytes"], bytes.len());
        assert!(bytes.starts_with(&whole) || whole.starts_with(&bytes));
        assert_eq!(fixture.outputs().len(), 1, "{:?}", fixture.outputs());
    }
}

#[test]
fn leaves_nothing_behind_when_nothing_was_received() {
    for (scenario, code) in [
        ("exit 1", "CAPTURE_FAILED"),
        ("true", "INVALID_IMAGE"),
        (
            "echo \"error: no device with transport id '7'\" >&2; exit 1",
            "DEVICE_NOT_READY",
        ),
    ] {
        let fixture = phone(scenario);
        fixture.run(&SAVE).error(code);
        assert!(fixture.outputs().is_empty(), "{scenario}");
    }
}

#[test]
fn asks_old_android_in_another_way() {
    // In the words of adb 37, and of older ones.
    for refusal in [
        "device only supports allocating a pty",
        "target doesn't support PTY args -Tt",
    ] {
        asks_again_after(&format!("echo \"error: {refusal}\" >&2; exit 1"));
    }
}

fn asks_again_after(refusal: &str) {
    let fixture = phone(&format!(
        "case \"$*\" in *exec-out*) {SEND_IMAGE};; *) {refusal};; esac"
    ));
    fixture
        .run(&[&SAVE[..], &["--display", "7"]].concat())
        .data();
    assert_eq!(fs::read(fixture.path("out/shot.png")).unwrap(), png());
    assert_eq!(
        fixture.lines("calls")[1..],
        [
            "-t 7 shell -T screencap -p -d 7",
            "-t 7 exec-out screencap -p -d 7"
        ]
    );
    // Messages that are mixed into the image are not cut out of it.
    let fixture = phone(&format!(
        "case \"$*\" in *exec-out*) echo note; {SEND_IMAGE};; *) {refusal};; esac"
    ));
    fixture.run(&SAVE).error("INVALID_IMAGE");
}

#[test]
fn keeps_what_it_received_when_interrupted() {
    let fixture = phone(&format!(
        "{SEND_IMAGE}; echo $$ >\"$folder/pid\"; exec sleep 60"
    ));
    let child = fixture
        .command(&SAVE)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let pid = fixture.wait_for("pid");
    std::thread::sleep(Duration::from_millis(200));
    signal(&child, libc::SIGTERM);
    let reply = Reply::from(child.wait_with_output().unwrap());
    let partial = reply.error("CANCELED")["details"]["partialPath"].clone();
    assert_eq!(fs::read(partial.as_str().unwrap()).unwrap(), png());
    assert!(is_gone(&pid));
}

#[test]
fn never_replaces_a_file_unless_asked() {
    let fixture = phone(SEND_IMAGE);
    fixture.write("out/shot.png", "mine");
    fixture.run(&SAVE).error("OUTPUT_EXISTS");
    assert!(fixture.lines("calls").is_empty(), "captured for nothing");
    assert_eq!(fs::read(fixture.path("out/shot.png")).unwrap(), b"mine");
    fixture.run(&[&SAVE[..], &["--overwrite"]].concat()).data();
    assert_eq!(fs::read(fixture.path("out/shot.png")).unwrap(), png());

    // Something else saves there during the capture.
    let fixture = phone(&format!(
        "echo mine >\"$folder/out/shot.png\"; {SEND_IMAGE}"
    ));
    let reply = fixture.run(&SAVE);
    let details = &reply.error("OUTPUT_EXISTS")["details"];
    assert_eq!(fs::read(fixture.path("out/shot.png")).unwrap(), b"mine\n");
    let partial = details["partialPath"].as_str().unwrap();
    assert_eq!(fs::read(partial).unwrap(), png());
    assert_eq!(fixture.outputs().len(), 2);
}

#[test]
fn refuses_an_impossible_output_before_capturing() {
    let fixture = phone(SEND_IMAGE);
    for output in ["nowhere/shot.png", "out", "/", "new/"] {
        fixture
            .run(&["screenshot", "--output", output])
            .error("OUTPUT_FAILED");
    }
    assert!(fixture.lines("calls").is_empty());
}

#[test]
fn writes_only_a_whole_image_to_stdout() {
    let args = ["screenshot", "--stdout"];
    let output = phone(SEND_IMAGE).command(&args).output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stdout, png());
    let reply = one_object(&output.stderr);
    assert_eq!(reply["data"]["output"], Value::Null);
    assert_eq!(reply["data"]["width"], 2);

    let fixture = phone(&format!("{SEND_IMAGE}; exit 1"));
    let output = fixture.command(&args).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout, b"");
    let reply = one_object(&output.stderr);
    assert_eq!(reply["error"]["code"], "CAPTURE_FAILED");
    assert_eq!(reply["error"]["details"]["receivedBytes"], png().len());

    for wrong in [
        ["--output", "a"],
        ["--timeout", "0s"],
        ["--frame", "--label"],
        ["--overwrite", "--timeout=9s"],
    ] {
        let output = fixture
            .command(&[&args[..], &wrong].concat())
            .output()
            .unwrap();
        assert_eq!((output.status.code(), output.stdout), (Some(2), vec![]));
        assert_eq!(one_object(&output.stderr)["error"]["code"], "USAGE");
    }
}

/// An image larger than any pipe holds.
fn large_png() -> Vec<u8> {
    let small = png();
    let (start, end) = small.split_at(small.len() - 12);
    let mut bytes = start.to_vec();
    bytes.extend(500_000u32.to_be_bytes());
    bytes.extend(b"IDAT");
    bytes.extend(vec![7; 500_000]);
    bytes.extend(b"crc!");
    bytes.extend(end);
    bytes
}

#[test]
fn an_unread_image_does_not_hang() {
    let run = |timeout: &str, number: Option<i32>| {
        let fixture = phone(&format!("{SEND_IMAGE}; touch \"$folder/sent\""));
        fixture.write("image.png", large_png());
        // Nothing reads from this pipe.
        let (reader, writer) = std::io::pipe().unwrap();
        let mut child = fixture
            .command(&["screenshot", "--stdout", "--timeout", timeout])
            .stdout(writer)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if let Some(number) = number {
            while !fixture.path("sent").exists() {
                std::thread::sleep(Duration::from_millis(10));
            }
            std::thread::sleep(Duration::from_millis(300));
            signal(&child, number);
        }
        let give_up = Instant::now() + Duration::from_secs(30);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() > give_up {
                child.kill().unwrap();
                panic!("still running");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let output = child.wait_with_output().unwrap();
        drop(reader);
        assert_eq!(output.status.code(), Some(1));
        one_object(&output.stderr)["error"]["code"].clone()
    };
    assert_eq!(run("4s", None), "TIMEOUT");
    assert_eq!(run("50s", Some(libc::SIGTERM)), "CANCELED");
    assert_eq!(run("50s", Some(libc::SIGINT)), "CANCELED");
}

#[test]
fn writes_a_large_image_to_stdout() {
    let fixture = phone(SEND_IMAGE);
    fixture.write("image.png", large_png());
    let output = fixture
        .command(&["screenshot", "--stdout"])
        .output()
        .unwrap();
    assert_eq!(output.stdout, large_png());
    let file = fs::File::create(fixture.path("out/redirected.png")).unwrap();
    let status = fixture
        .command(&["screenshot", "--stdout"])
        .stdout(file)
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(
        fs::read(fixture.path("out/redirected.png")).unwrap(),
        large_png()
    );
}

#[test]
fn refuses_a_serial_that_two_devices_share() {
    let twins = [
        "0123456789ABCDEF device model:A transport_id:1",
        "0123456789ABCDEF device model:B transport_id:2",
    ];
    let fixture = Fixture::listing(&twins, SEND_IMAGE);
    fixture.write("image.png", png());
    let reply = fixture.run(&[&SAVE[..], &["--device", "0123456789ABCDEF"]].concat());
    let error = reply.error("DEVICE_AMBIGUOUS");
    assert_eq!(error["details"]["transportIds"], json!(["1", "2"]));
    assert_eq!(fixture.lines("calls"), ["devices -l"]);
}

/// Emulators use the same serials again, and a person can take long to answer.
#[test]
fn acts_only_on_the_connection_that_was_chosen() {
    let fixture = app(
        &["emulator-5554 device model:x device:emu64a transport_id:9"],
        "echo $$ >\"$folder/window\"",
    );
    fixture.write("a.apk", "an app");
    let program = "sdk/extras/google/auto/desktop-head-unit";
    fixture.write(program, "#!/bin/sh\nexit 9");
    fs::set_permissions(fixture.path(program), fs::Permissions::from_mode(0o755)).unwrap();
    for command in [
        "screenshot --output new.png",
        "mirror",
        "record --folder out",
        "install a.apk",
        "app current",
        "app start com.a",
        "app stop com.a",
        "app restart com.a",
        "app clear com.a",
        "app uninstall com.a",
        "open-link app:x",
        "device show",
        "device set dark-theme on",
        "device set navigation buttons",
        "device set layout-bounds on",
        "device set gpu-bars on",
        "device open-settings",
        "head-unit status",
        "head-unit open settings",
        "head-unit start",
    ] {
        if command.starts_with("head-unit") && !cfg!(target_os = "macos") {
            continue;
        }
        let _ = fs::remove_file(fixture.path("calls"));
        let mut args: Vec<_> = command.split(' ').collect();
        args.extend(["--device", "emulator-5554", "--transport-id", "4"]);
        let mut run = fixture.in_app(&args);
        run.env("ANDROID_HOME", fixture.path("sdk"));
        let reply = Reply::from(run.output().unwrap());
        let error = reply.error("DEVICE_REPLACED");
        assert_eq!(error["details"]["serial"], "emulator-5554", "{command}");
        assert_eq!(error["details"]["transportIds"], json!(["9"]), "{command}");
        assert_eq!(fixture.lines("calls"), ["devices -l"], "{command}");
    }
}

#[test]
fn a_connection_tells_devices_apart_that_share_a_serial() {
    let twins = [
        "0123456789ABCDEF device model:A transport_id:1",
        "0123456789ABCDEF device model:B transport_id:2",
    ];
    let fixture = Fixture::listing(&twins, SEND_IMAGE);
    fixture.write("image.png", png());
    let twin = ["--device", "0123456789ABCDEF", "--transport-id", "2"];
    fixture.run(&[&SAVE[..], &twin].concat()).data();
    assert!(
        fixture
            .lines("calls")
            .iter()
            .any(|it| it.starts_with("-t 2 "))
    );
    // A connection alone names no device.
    let reply = fixture.run(&[&SAVE[..], &["--transport-id", "2"]].concat());
    assert_eq!(reply.json["error"]["code"], "USAGE");
    let gone = ["--device", "PHONE1", "--transport-id", "2", "--overwrite"];
    let reply = fixture.run(&[&SAVE[..], &gone].concat());
    reply.error("DEVICE_NOT_FOUND");
}

// Screenshots in a folder

const PROPERTIES: &str = "case \"$*\" in
*screencap*) cat \"$folder/image.png\"; exit;;
*version.release*) echo 16; exit;;
*version.sdk*) echo 36; exit;;
*'avd name'*) printf 'My_Tablet\\r\\nOK\\r\\n'; exit;;
*'avd path'*) printf '/avds/My_Tablet.avd\\r\\nOK\\r\\n'; exit;;
esac";
const EVERYTHING: [&str; 7] = [
    "screenshot",
    "--folder",
    "out",
    "--frame",
    "--original",
    "--label",
    "--half-size",
];
const DRAW: &str =
    "cp \"$folder/labeled.png\" \"$folder/output.png\" \"$folder/half.png\" \"$made\"
echo '{\"version\":1,\"ok\":true,\"frame\":\"skin\"}'";

/// One device, and a program that draws on images. Temporary files go to `tmp`.
fn studio(device: &str, media: &str) -> Fixture {
    let fixture = Fixture::listing(&[device], PROPERTIES);
    fixture.add_media(media);
    fixture.write("image.png", png());
    fixture.write("labeled.png", png_of(2, 4));
    fixture.write("output.png", png_of(8, 9));
    fixture.write("half.png", png_of(4, 5));
    fs::create_dir(fixture.path("tmp")).unwrap();
    fixture
}

impl Fixture {
    fn studio_command(&self, args: &[&str]) -> Command {
        let mut command = self.command(args);
        command.env("TMPDIR", self.path("tmp"));
        command
    }

    #[track_caller]
    fn shoot(&self, args: &[&str]) -> Reply {
        let reply = Reply::from(self.studio_command(args).output().unwrap());
        let left = fs::read_dir(self.path("tmp")).unwrap().count();
        assert_eq!(left, 0, "temporary files are left");
        reply
    }
}

/// What `time` is in `name`, once everything around it is right.
#[track_caller]
fn time_in<'a>(name: &'a str, start: &str, end: &str) -> &'a str {
    let time = name.strip_prefix(start).and_then(|it| it.strip_suffix(end));
    let time = time.unwrap_or_else(|| panic!("{name}"));
    let shape: String = time
        .chars()
        .map(|it| if it.is_ascii_digit() { '0' } else { it })
        .collect();
    assert_eq!(shape, "0000-00-00_000000_000", "{name}");
    time
}

#[test]
fn names_a_screenshot_itself() {
    let fixture = Fixture::listing(&[PHONE], PROPERTIES);
    fixture.write("image.png", png());
    // The time zone is not this computer's, so that a mistake shows.
    let before = Command::new("date")
        .arg("+%Y-%m-%d_%H%M%S")
        .env("TZ", "Asia/Kolkata")
        .output()
        .unwrap();
    let output = fixture
        .command(&["screenshot", "--folder", "out/new/deep"])
        .env("TZ", "Asia/Kolkata")
        .output()
        .unwrap();
    let reply = Reply::from(output);
    let data = reply.data();
    let path = PathBuf::from(data["output"].as_str().unwrap());
    assert_eq!(path.parent(), Some(&*fixture.path("out/new/deep")));
    let name = path.file_name().unwrap().to_str().unwrap();
    let time = time_in(name, "Pixel-9_", ".png");
    let before = String::from_utf8(before.stdout).unwrap();
    assert!(
        time >= before.trim() && time[..10] == before[..10],
        "{time} {before}"
    );
    // Without anything to draw, it is what the device sent, and needs no other program.
    assert_eq!(fs::read(&path).unwrap(), png());
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    assert_eq!(
        *data,
        json!({
            "device": { "serial": "PHONE1", "kind": "physical" },
            "output": path, "display": null,
            "width": 2, "height": 3, "bytes": png().len(), "diagnosticBytes": 0,
            "original": null, "halfSize": null, "frame": null,
        })
    );
}

#[test]
fn saves_every_image_it_was_asked_for() {
    let fixture = studio(EMULATOR, DRAW);
    fixture.add_adb("sdk/platform-tools/adb");
    fs::copy(
        fixture.path("scenario"),
        fixture.path("sdk/platform-tools/scenario"),
    )
    .unwrap();
    fixture.write("sdk/platform-tools/image.png", png());
    let reply = fixture.shoot(&[&EVERYTHING[..], &["--sdk", "sdk"]].concat());
    let data = reply.data();
    let names = fixture.outputs();
    let time = time_in(&names[0], "My-Tablet_", ".png");
    let name = |end: &str| format!("My-Tablet_{time}{end}.png");
    assert_eq!(names, [name(""), name("_framed"), name("_framed_50")]);
    for (field, name, image) in [
        ("original", &names[0], png_of(2, 4)),
        ("output", &names[1], png_of(8, 9)),
        ("halfSize", &names[2], png_of(4, 5)),
    ] {
        let path = fixture.path("out").join(name);
        assert_eq!(data[field], json!(path), "{field}");
        assert_eq!(fs::read(path).unwrap(), image, "{field}");
    }
    assert_eq!((&data["width"], &data["height"]), (&json!(8), &json!(9)));
    assert_eq!(data["frame"], "skin");
    let request: Value = serde_json::from_str(&fixture.lines("requests")[0]).unwrap();
    let folder = Path::new(request["folder"].as_str().unwrap());
    assert_eq!(folder.parent(), Some(&*fixture.path("tmp")));
    assert_eq!(
        request,
        json!({
            "version": 1, "folder": folder, "label": "Android 16 / API 36", "halfSize": true,
            "frame": { "skins": fixture.path("sdk/skins"), "avd": "/avds/My_Tablet.avd" },
        })
    );
}

#[test]
fn draws_only_what_it_was_asked_for() {
    // A phone has no skin of its own.
    let generic = DRAW.replace("skin", "generic");
    let fixture = studio(PHONE, &generic);
    let reply = fixture.shoot(&["screenshot", "--folder", "out", "--frame"]);
    assert_eq!(reply.data()["frame"], "generic");
    assert_eq!(reply.data()["original"], Value::Null);
    let request: Value = serde_json::from_str(&fixture.lines("requests")[0]).unwrap();
    assert_eq!(request["frame"], json!({ "skins": null, "avd": null }));
    assert_eq!(
        (&request["label"], &request["halfSize"]),
        (&json!(null), &json!(false))
    );
    assert_eq!(fixture.outputs().len(), 1);

    let plain = DRAW.replace("\"skin\"", "null");
    let fixture = studio(PHONE, &plain);
    let reply = fixture.shoot(&["screenshot", "--folder", "out", "--label", "--half-size"]);
    assert_eq!(reply.data()["frame"], Value::Null);
    let names = fixture.outputs();
    let time = time_in(&names[0], "Pixel-9_", ".png");
    assert_eq!(names[1], format!("Pixel-9_{time}_50.png"));
    assert_eq!(names.len(), 2);
}

#[test]
fn a_failed_drawing_leaves_nothing() {
    let refuses =
        "echo '{\"version\":1,\"ok\":false,\"step\":\"label\",\"message\":\"No font.\"}'; exit 1";
    let cut = format!(
        "head -c 30 \"$folder/output.png\" >\"$folder/cut\"; mv \"$folder/cut\" \"$folder/output.png\"; {DRAW}"
    );
    for (media, step) in [
        (refuses, "label"),
        ("true", "helper"),
        ("echo nonsense", "helper"),
        ("kill -9 $$", "helper"),
        (&*DRAW.replace("\"version\":1", "\"version\":2"), "helper"),
        (&*format!("{DRAW}; exit 1"), "helper"),
        // It says that it drew what is not there, not whole, or not what was wanted.
        (&*format!("{DRAW}; rm \"$made/half.png\""), "helper"),
        (&*cut, "helper"),
        (&*DRAW.replace("\"skin\"", "null"), "helper"),
    ] {
        let fixture = studio(EMULATOR, media);
        let reply = fixture.shoot(&EVERYTHING);
        let error = reply.error("IMAGE_PROCESSING_FAILED");
        assert_eq!(error["details"]["step"], step, "{media}");
        assert_eq!(fixture.outputs(), [""; 0], "{media}");
    }
}

#[test]
fn a_failed_capture_leaves_nothing_in_the_folder() {
    let fixture = studio(EMULATOR, DRAW);
    fixture.write("image.png", &png()[..30]);
    let reply = fixture.shoot(&EVERYTHING);
    let details = &reply.error("INVALID_IMAGE")["details"];
    assert_eq!(details.get("partialPath"), None);
    assert!(fixture.lines("requests").is_empty());
    assert_eq!(fixture.outputs(), [""; 0]);

    let fixture = studio(PHONE, DRAW);
    fixture.write(
        "scenario",
        fs::read_to_string(fixture.path("scenario"))
            .unwrap()
            .replace("echo 36", "echo"),
    );
    let reply = fixture.shoot(&["screenshot", "--folder", "new", "--label"]);
    let error = reply.error("IMAGE_PROCESSING_FAILED");
    assert_eq!(error["details"]["step"], "label");
    assert!(!fixture.path("new").exists());
}

#[test]
fn says_first_that_it_cannot_draw() {
    let fixture = studio(PHONE, DRAW);
    let framing = |fixture: &Fixture| fixture.run(&["capabilities"]).data()["framing"].clone();
    assert_eq!(
        framing(&fixture),
        json!({ "available": true, "reason": null })
    );
    fs::remove_file(fixture.path("bin/adbuddy-media")).unwrap();
    for option in ["--frame", "--label", "--half-size"] {
        let reply = fixture.shoot(&["screenshot", "--folder", "out", option]);
        reply.error("MEDIA_HELPER_MISSING");
    }
    assert!(fixture.lines("calls").is_empty());
    let framing = framing(&fixture);
    assert_eq!(framing["available"], false);
    assert_ne!(framing["reason"], Value::Null);
}

#[test]
fn ends_with_nothing_left_at_any_step() {
    let hang = "echo $$ >\"$folder/pid\"; exec sleep 60";
    // At the same time, so that each can have a limit that a slow computer keeps.
    std::thread::scope(|scope| {
        for (what, in_adb) in [
            ("*version.sdk*", true),
            ("*screencap*", true),
            ("drawing", false),
        ] {
            for cancels in [true, false] {
                scope.spawn(move || {
                    let fixture = studio(PHONE, if in_adb { DRAW } else { hang });
                    if in_adb {
                        let scenario = fs::read_to_string(fixture.path("scenario")).unwrap();
                        let first = format!(
                            "case \"$*\" in {what}) {hang};; esac\ncase \"$*\" in\n*screencap*"
                        );
                        let scenario = scenario.replacen("case \"$*\" in\n*screencap*", &first, 1);
                        assert!(scenario.contains(hang));
                        fixture.write("scenario", scenario);
                    }
                    let timeout = if cancels { "50s" } else { "12s" };
                    let child = fixture
                        .studio_command(&[&EVERYTHING[..], &["--timeout", timeout]].concat())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::piped())
                        .spawn()
                        .unwrap();
                    if cancels {
                        fixture.wait_for("pid");
                        signal(&child, libc::SIGTERM);
                    }
                    let reply = Reply::from(child.wait_with_output().unwrap());
                    reply.error(if cancels { "CANCELED" } else { "TIMEOUT" });
                    assert!(is_gone(&fixture.wait_for("pid")), "{what}");
                    assert_eq!(fixture.outputs(), [""; 0], "{what}");
                    let left = fs::read_dir(fixture.path("tmp")).unwrap().count();
                    assert_eq!(left, 0, "{what}");
                });
            }
        }
    });
}

#[test]
fn an_interrupted_question_is_not_a_fault_of_the_device() {
    const SIM: &str = "emulator-5585 device model:x device:droidsim transport_id:9";
    for args in [&SAVE[..], &["screenshot", "--folder", "out"]] {
        let fixture = Fixture::listing(&[SIM], "echo $$ >\"$folder/pid\"; exec sleep 60");
        let reply = fixture.run(&[args, &["--timeout", "1s"]].concat());
        reply.error("TIMEOUT");
        assert_eq!(fixture.outputs(), [""; 0]);

        let _ = fs::remove_file(fixture.path("pid"));
        let child = fixture
            .command(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let pid = fixture.wait_for("pid");
        signal(&child, libc::SIGTERM);
        Reply::from(child.wait_with_output().unwrap()).error("CANCELED");
        assert!(is_gone(&pid));
        assert_eq!(fixture.outputs(), [""; 0]);
    }
}

#[test]
fn reports_a_folder_it_cannot_use() {
    let fixture = studio(PHONE, DRAW);
    fixture.write("file", "");
    fs::create_dir(fixture.path("locked")).unwrap();
    fs::set_permissions(fixture.path("locked"), fs::Permissions::from_mode(0o555)).unwrap();
    // The administrator, as in some containers, can write anywhere.
    let is_admin = fs::write(fixture.path("locked/try"), "").is_ok();
    for folder in ["file", "file/deep", "locked", "locked/deep"] {
        if is_admin && folder.starts_with("locked") {
            continue;
        }
        let reply = fixture.shoot(&["screenshot", "--folder", folder]);
        reply.error("OUTPUT_FAILED");
    }
    assert!(fs::read(fixture.path("file")).unwrap().is_empty());
}

#[test]
fn several_can_save_in_one_folder() {
    let fixture = studio(PHONE, &DRAW.replace("skin", "generic"));
    let children: Vec<_> = (0..6)
        .map(|_| {
            let mut command = fixture.studio_command(&EVERYTHING);
            command.stdout(Stdio::piped()).stderr(Stdio::piped());
            command.spawn().unwrap()
        })
        .collect();
    let mut paths: Vec<_> = children
        .into_iter()
        .flat_map(|child| {
            let reply = Reply::from(child.wait_with_output().unwrap());
            ["original", "output", "halfSize"].map(|it| reply.data()[it].to_string())
        })
        .collect();
    paths.sort();
    paths.dedup();
    assert_eq!((paths.len(), fixture.outputs().len()), (18, 18));
}

#[test]
fn captures_a_droidsim_window() {
    const SIM: &str = "emulator-5585 device model:x device:droidsim transport_id:9";
    let sim = |scenario: &str| {
        let properties = "case \"$*\" in *droidsim.instance*) echo adbuddy-com.example-tablet;; *) exit 9;; esac";
        let fixture = Fixture::listing(&[SIM], properties);
        fixture.write("image.png", png());
        fixture.link("android-cli", ".android/bin/android-cli");
        fixture.write("droidsim", scenario);
        fixture.link("android-cli", ".android/cli/packs/1.2/apksim/bin/apksim");
        fixture
    };
    let fixture = sim(SEND_IMAGE);
    let reply = fixture.run(&["screenshot", "--folder", "out"]);
    assert_eq!(reply.data()["device"]["kind"], "droidsim");
    // The mark of the Mac app is not a part of the name.
    time_in(&fixture.outputs()[0], "com-example-tablet_", ".png");
    fixture.run(&SAVE).data();
    assert_eq!(fs::read(fixture.path("out/shot.png")).unwrap(), png());
    let call = "1 apksim -- screenshot --instance adbuddy-com.example-tablet -";
    assert_eq!(fixture.lines("droidsim-calls"), [call, call]);
    fixture
        .run(&["screenshot", "--folder", "out", "--display", "1"])
        .error("UNSUPPORTED_DEVICE");

    sim("exit 3").run(&SAVE).error("DEVICE_NOT_READY");
    let reply = sim("echo SECRET1 >&2; exit 1").run(&SAVE);
    assert_eq!(reply.error("CAPTURE_FAILED")["details"]["exitCode"], 1);
    assert!(!reply.json.to_string().contains("SECRET1"));
    let reply = sim("echo SECRET1 >&2; echo 'droidsim ctl: no window' >&2; exit 1").run(&SAVE);
    assert_eq!(reply.error("CAPTURE_FAILED")["message"], "no window");
    assert!(!reply.json.to_string().contains("SECRET1"));
    sim("echo text").run(&SAVE).error("INVALID_IMAGE");

    // Without a pack, the Android CLI could begin a download.
    let fixture = sim(SEND_IMAGE);
    fs::remove_dir_all(fixture.path(".android/cli/packs/1.2/apksim")).unwrap();
    fixture.run(&SAVE).error("UNSUPPORTED_DEVICE");
    assert!(fixture.lines("droidsim-calls").is_empty());
}

#[test]
fn names_that_are_not_text_still_give_an_answer() {
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::OsStr::from_bytes(b"/nowhere/\xff");
    let fixture = Fixture::listing(&[], "");
    let mut command = fixture.bare(&["avds"]);
    command.env("ANDROID_AVD_HOME", name);
    let reply = Reply::from(command.output().unwrap());
    assert_eq!(reply.data()["avdHome"]["path"], "/nowhere/\u{fffd}");
    let mut command = fixture.bare(&["devices"]);
    command.env("ADB_PATH", name);
    Reply::from(command.output().unwrap()).error("ADB_INVALID");

    // Macs do not allow such file names.
    if cfg!(target_os = "linux") {
        let folder = fixture.root.join(std::ffi::OsStr::from_bytes(b"\xff"));
        fs::create_dir(&folder).unwrap();
        symlink(fixture.path("adb"), folder.join("adb")).unwrap();
        fs::copy(fixture.path("scenario"), folder.join("scenario")).unwrap();
        let mut command = fixture.bare(&["devices"]);
        command.env("ADB_PATH", folder.join("adb"));
        Reply::from(command.output().unwrap()).data();
    }
}

#[test]
fn refuses_a_program_that_is_not_adb() {
    Fixture::new("echo hello")
        .run(&["devices"])
        .error("ADB_FAILED");
}

// Showing a device in a window

#[cfg(target_arch = "aarch64")]
const RECORDER: &str = "arm64";
#[cfg(not(target_arch = "aarch64"))]
const RECORDER: &str = std::env::consts::ARCH;

/// Has a window, and sleeps through signals as the real one can.
const WINDOW: &str = "trap '' TERM INT HUP
sleep 60 & echo $! >\"$folder/helper\"
echo $$ >\"$folder/window\"
wait";

/// The command inside an app, whose scrcpy runs `scenario`. Nobody has leased anything.
fn app(devices: &[&str], scenario: &str) -> Fixture {
    let fixture = Fixture::listing(devices, CONTRACT_IDENTITIES);
    fs::create_dir(fixture.path("bin")).unwrap();
    fs::hard_link(PROGRAM, fixture.path("bin/adbuddy")).unwrap();
    fixture.link("scrcpy", &format!("MacOS/scrcpy-{RECORDER}"));
    let server = format!("Resources/Recording/{RECORDER}/scrcpy-server");
    fixture.write(&server, "");
    fixture.write("scrcpy", scenario);
    fixture.write("leases/made-for-tests", "");
    fixture
}

impl Fixture {
    fn mirror(&self, args: &[&str]) -> Command {
        self.in_app(&[&["mirror"], args].concat())
    }

    fn in_app(&self, args: &[&str]) -> Command {
        let mut command = self.command(args);
        command
            .env("ADBUDDY_TEST_LEASE_ROOT", self.path("leases"))
            .env("ANDROID_AVD_HOME", self.path("avd"))
            // Nothing answers there, and with no leases nobody asks.
            .env("ANDROID_ADB_SERVER_PORT", "1")
            .env("ADBUDDY_RECORDING_SEGMENTS", "1");
        command
    }

    #[track_caller]
    fn never_showed(&self) {
        assert_eq!(self.lines("shown"), Vec::<String>::new());
    }
}

/// The lines of a mirror, once it and all it started have ended.
#[track_caller]
fn said(output: Output) -> (Option<i32>, Vec<Value>) {
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    let text = String::from_utf8(output.stdout).unwrap();
    let lines = text
        .lines()
        .map(|line| one_object(format!("{line}\n").as_bytes()));
    (output.status.code(), lines.collect())
}

#[test]
fn mirror_shows_a_device_until_its_window_closes() {
    let fixture = app(&[PHONE], "echo $$ >\"$folder/window\"; exit 0");
    let mut command = fixture.mirror(&[]);
    let (exit, lines) = said(command.env("ANDROID_SERIAL", "PHONE1").output().unwrap());
    let pid: u32 = fixture.wait_for("window").parse().unwrap();
    let device = json!({ "serial": "PHONE1", "kind": "physical" });
    let started = json!({ "protocolVersion": 1, "event": "started",
        "data": { "device": device, "pid": pid } });
    let ended = json!({ "protocolVersion": 1, "ok": true, "data": { "ended": "closed" } });
    assert_eq!((exit, lines), (Some(0), vec![started, ended]));
    assert_eq!(
        fixture.lines("shown"),
        [
            "--serial=PHONE1",
            "--window-title=Pixel 9 — ADBuddy",
            "--no-audio",
            "--video-codec=h264",
            "--no-clipboard-autosync",
        ]
    );
    let root = fixture.root.to_str().unwrap();
    let resources = format!("{root}/Resources/Recording/{RECORDER}");
    assert_eq!(
        fixture.lines("environment"),
        [format!(
            "{root}/adb|{resources}/scrcpy-server|{resources}|unset|unset"
        )]
    );
}

#[test]
fn mirror_can_only_show_an_emulator() {
    let fixture = app(&CONTRACT_DEVICES, "exit 0");
    let args = ["--device", "emulator-5554", "--view-only"];
    let (exit, _) = said(fixture.mirror(&args).output().unwrap());
    assert_eq!(exit, Some(0));
    let shown = fixture.lines("shown");
    assert!(shown.contains(&"--no-control".into()), "{shown:?}");
    assert!(
        shown.contains(&"--window-title=Tablet — ADBuddy".into()),
        "{shown:?}"
    );
}

#[test]
fn mirror_closes_its_window_when_it_is_asked_to_end() {
    for how in ["input", "SIGTERM", "SIGINT"] {
        let fixture = app(&[PHONE], WINDOW);
        let mut command = fixture.mirror(&[]);
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let window = fixture.wait_for("window");
        let asked = Instant::now();
        match how {
            "SIGTERM" => signal(&child, libc::SIGTERM),
            "SIGINT" => signal(&child, libc::SIGINT),
            _ => drop(child.stdin.take()),
        }
        let input = child.stdin.take();
        let (exit, lines) = said(child.wait_with_output().unwrap());
        drop(input);
        assert_eq!(exit, Some(0), "{how}");
        assert_eq!(lines[1]["data"], json!({ "ended": "requested" }), "{how}");
        assert!(asked.elapsed() < Duration::from_secs(3), "{how}");
        assert!(is_gone(&window) && is_gone(&fixture.wait_for("helper")));
    }
}

#[test]
fn mirror_goes_on_without_any_input() {
    // `/dev/null` is what a script or an agent gives it.
    let fixture = app(&[PHONE], "sleep 1; exit 0");
    let (_, lines) = said(fixture.mirror(&[]).output().unwrap());
    assert_eq!(lines[1]["data"], json!({ "ended": "closed" }));
}

#[test]
fn mirror_closes_its_window_if_nobody_reads() {
    let fixture = app(&[PHONE], WINDOW);
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let output = fixture.mirror(&[]).stdout(writer).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    // It may have been too early to say its ID.
    fixture.has_ended();
}

#[test]
fn mirror_can_be_canceled_before_it_shows_anything() {
    let fixture = app(&[PHONE], "exit 0");
    fixture.write("scenario", "echo $$ >\"$folder/looking\"; exec sleep 60");
    let mut command = fixture.mirror(&[]);
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let adb = fixture.wait_for("looking");
    drop(child.stdin.take());
    Reply::from(child.wait_with_output().unwrap()).error("CANCELED");
    assert!(is_gone(&adb));
    fixture.never_showed();
}

#[test]
fn mirror_says_why_it_ended() {
    // The status and the words are those of scrcpy 4.1's `scrcpy.h` and `scrcpy.c`.
    for (scenario, code, said_there) in [
        (
            "echo 'WARN: Device disconnected' >&2; exit 2",
            "DEVICE_NOT_READY",
            json!("WARN: Device disconnected"),
        ),
        (
            "echo 'ERROR: Demuxer error' >&2; exit 1",
            "MIRROR_FAILED",
            json!("ERROR: Demuxer error"),
        ),
        ("kill -9 $$", "MIRROR_FAILED", Value::Null),
    ] {
        let fixture = app(&[PHONE], scenario);
        let (exit, lines) = said(fixture.mirror(&[]).output().unwrap());
        assert_eq!((exit, lines.len()), (Some(1), 2), "{lines:?}");
        let error = &lines[1]["error"];
        assert_eq!(error["code"], code);
        assert_eq!(error["details"]["recorderOutput"], said_there);
    }
}

#[test]
fn mirror_refuses_before_it_shows_anything() {
    let refused = |fixture: &Fixture, args: &[&str], code: &str| {
        Reply::from(fixture.mirror(args).output().unwrap()).error(code);
        fixture.never_showed();
    };
    let fixture = app(&CONTRACT_DEVICES, "exit 0");
    refused(&fixture, &["--device", "PHONE2"], "DEVICE_NOT_READY");
    refused(&fixture, &["--device", "PHONE3"], "DEVICE_NOT_FOUND");
    refused(
        &fixture,
        &["--device", "emulator-5560"],
        "UNSUPPORTED_DEVICE",
    );
    refused(&fixture, &[], "DEVICE_AMBIGUOUS");
    for args in [
        ["--view-only", "--ignore-lease"],
        ["--lease=aa", "--ignore-lease"],
    ] {
        let output = fixture.mirror(&args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}");
    }

    let missing = Fixture::listing(&[PHONE], "");
    refused(&missing, &[], "RECORDER_MISSING");
    assert_eq!(missing.lines("calls"), Vec::<String>::new());
    fixture.write(&format!("Resources/Recording/{RECORDER}/scrcpy-server"), "");
    fs::remove_dir_all(fixture.path("Resources")).unwrap();
    refused(&fixture, &["--device", "PHONE1"], "RECORDER_MISSING");
}

#[test]
fn says_whether_it_can_mirror() {
    let able = app(&[], "").run(&["capabilities"]);
    let yes = json!({ "available": true, "reason": null });
    assert_eq!(able.data()["mirroring"], yes);
    assert_eq!(able.data()["recording"], yes);
    let unable = Fixture::new("").run(&["capabilities"]);
    assert_eq!(unable.data()["mirroring"]["available"], false);
    assert_eq!(unable.data()["recording"]["available"], false);
    assert!(unable.data()["mirroring"]["reason"].is_string());
}

#[test]
fn a_mirror_matches_the_contract() {
    let fixture = app(&[PHONE], "echo $$ >\"$folder/window\"; exit 0");
    let output = fixture.mirror(&[]).output().unwrap();
    let pid = format!("\"pid\":{}", fixture.wait_for("window"));
    let answer = String::from_utf8(output.stdout).unwrap();
    let answer = answer.replace(&pid, "\"pid\":4711");
    matches_contract(&fixture, "mirror.jsonl", &answer);
}

// Android Auto's head unit

/// Has the head unit in an SDK, and an adb that opens a tunnel on port 5999.
#[cfg(target_os = "macos")]
fn car(scenario: &str, tunnel: &str) -> Fixture {
    let fixture = Fixture::listing(
        &[PHONE],
        &format!(
            "case \"$*\" in\n{tunnel}\n*'forward tcp:0 tcp:5277') echo 5999;;\n*'shell am start '*) echo 'Starting: Intent'; echo adbuddy:ended:0;;\nesac"
        ),
    );
    fixture.write("leases/made-for-tests", "");
    fixture.add_head_unit(scenario);
    fixture
}

#[cfg(target_os = "macos")]
impl Fixture {
    fn add_program(&self, name: &str, text: &str) {
        let text = format!("#!/bin/sh\nfolder='{}'\n{text}\n", self.root.display());
        self.write(name, text);
        let program = fs::Permissions::from_mode(0o755);
        fs::set_permissions(self.path(name), program).unwrap();
    }

    fn add_head_unit(&self, scenario: &str) {
        let record =
            "printf '%s\\n' \"$@\" \"$PWD\" >\"$folder/started\"; echo $$ >\"$folder/window\"";
        self.add_program(
            "sdk/extras/google/auto/desktop-head-unit",
            &format!("{record}\n{scenario}"),
        );
    }

    fn head_unit(&self, args: &[&str]) -> Command {
        let mut command = self.in_app(&[&["head-unit"], args].concat());
        command.env("ANDROID_HOME", self.path("sdk"));
        command
    }

    /// Whether the port was given back, and to which phone.
    #[track_caller]
    fn closed_its_tunnel(&self) {
        let removed = "-t 7 forward --remove tcp:5999";
        let calls = self.lines("calls");
        let count = calls.iter().filter(|call| *call == removed).count();
        assert_eq!(count, 1, "{calls:?}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_head_unit_runs_until_its_window_closes() {
    let fixture = car("exit 0", "");
    let output = fixture.head_unit(&["start"]).output().unwrap();
    let pid = fixture.wait_for("window");
    let answer = String::from_utf8(output.stdout).unwrap();
    let answer = answer.replace(&format!("\"pid\":{pid}"), "\"pid\":4711");
    matches_contract(&fixture, "head-unit.jsonl", &answer);
    let folder = fixture.path("sdk/extras/google/auto");
    assert_eq!(
        fixture.lines("started"),
        ["--adb=127.0.0.1:5999", folder.to_str().unwrap()]
    );
    fixture.closed_its_tunnel();

    // Its libraries are where the program is, and not where a link to it is.
    let program = fixture.path("sdk/extras/google/auto/desktop-head-unit");
    let elsewhere = fixture.path("real/desktop-head-unit");
    fs::create_dir(fixture.path("real")).unwrap();
    fs::rename(&program, &elsewhere).unwrap();
    symlink(&elsewhere, &program).unwrap();
    said(fixture.head_unit(&["start"]).output().unwrap());
    let folder = fixture.path("real");
    assert_eq!(fixture.lines("started")[1], folder.to_str().unwrap());
}

/// Asks macOS itself what the running program may do.
#[cfg(target_os = "macos")]
#[test]
fn a_head_unit_cannot_watch_the_keyboard() {
    unsafe extern "C" {
        fn sandbox_check(pid: i32, operation: *const i8, filter: i32, ...) -> i32;
    }
    const GLOBAL_NAME: i32 = 2;
    let refuses = |pid: i32, service: &std::ffi::CStr| {
        // SAFETY: both texts end with a zero, and the filter takes one text.
        unsafe { sandbox_check(pid, c"mach-lookup".as_ptr(), GLOBAL_NAME, service.as_ptr()) != 0 }
    };
    // macOS does not say the same about single kinds of devices.
    // SAFETY: the text ends with a zero, and there is no filter.
    let refuses_control = |pid: i32| unsafe { sandbox_check(pid, c"hid-control".as_ptr(), 0) != 0 };
    let fixture = car("exec sleep 60", "");
    let child = fixture
        .head_unit(&["start"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let window = fixture.wait_for("window").parse().unwrap();
    assert!(refuses(window, c"com.apple.tccd"));
    assert!(refuses(window, c"com.apple.tccd.system"));
    assert!(!refuses(window, c"com.apple.windowserver.active"));
    assert!(!refuses(child.id() as i32, c"com.apple.tccd"));
    assert!(refuses_control(window));
    assert!(!refuses_control(child.id() as i32));
    said(child_ended(child));
}

/// Closes its input and waits for it.
#[cfg(target_os = "macos")]
fn child_ended(mut child: Child) -> Output {
    drop(child.stdin.take());
    child.wait_with_output().unwrap()
}

#[cfg(target_os = "macos")]
#[test]
fn a_head_unit_ends_when_it_is_asked_to() {
    // The second does not listen.
    for scenario in ["exec sleep 60", "trap '' TERM; while :; do sleep 1; done"] {
        for how in ["input", "SIGTERM"] {
            let fixture = car(scenario, "");
            let mut command = fixture.head_unit(&["start"]);
            let child = command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let window = fixture.wait_for("window");
            let asked = Instant::now();
            let output = if how == "input" {
                child_ended(child)
            } else {
                signal(&child, libc::SIGTERM);
                child.wait_with_output().unwrap()
            };
            let (exit, lines) = said(output);
            assert_eq!(exit, Some(0), "{how}");
            let ended = json!({ "ended": "requested", "warning": null });
            assert_eq!(lines[1]["data"], ended, "{how}");
            assert!(asked.elapsed() < Duration::from_secs(8), "{how}");
            assert!(is_gone(&window), "{how}");
            fixture.closed_its_tunnel();
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_head_unit_leaves_no_tunnel_when_it_is_canceled_early() {
    let slow = "*'forward tcp:0 tcp:5277') echo 1 >\"$folder/opening\"; sleep 1; echo 5999;;";
    let fixture = car("exit 0", slow);
    let child = fixture
        .head_unit(&["start"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    fixture.wait_for("opening");
    Reply::from(child_ended(child)).error("CANCELED");
    assert!(!fixture.path("window").exists());
    fixture.closed_its_tunnel();
}

#[cfg(target_os = "macos")]
#[test]
fn a_head_unit_that_nobody_listens_to_leaves_no_tunnel() {
    let fixture = car("exec sleep 60", "");
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let output = fixture
        .head_unit(&["start"])
        .stdout(writer)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    fixture.closed_its_tunnel();
}

#[cfg(target_os = "macos")]
#[test]
fn a_head_unit_says_why_it_ended() {
    let fixture = car("echo Searching; echo 'No phone' >&2; exit 3", "");
    let (exit, lines) = said(fixture.head_unit(&["start"]).output().unwrap());
    assert_eq!((exit, lines.len()), (Some(1), 2));
    assert_eq!(lines[1]["error"]["code"], "HEAD_UNIT_FAILED");
    assert_eq!(
        lines[1]["error"]["details"]["output"],
        "Searching\n\nNo phone"
    );
    fixture.closed_its_tunnel();

    // However much it wrote before.
    let flood = "yes 'old line' | head -n 20000 >&2; echo 'No phone' >&2; exit 3";
    let (_, lines) = said(car(flood, "").head_unit(&["start"]).output().unwrap());
    let output = lines[1]["error"]["details"]["output"].as_str().unwrap();
    assert!(output.ends_with("\nNo phone"), "{output}");

    // What macOS says to a program that is in a sandbox itself.
    let refused = "echo 'sandbox-exec: sandbox_apply: Operation not permitted' >&2; exit 71";
    let (_, lines) = said(car(refused, "").head_unit(&["start"]).output().unwrap());
    assert_eq!(lines[1]["error"]["code"], "HEAD_UNIT_PROTECTION_MISSING");

    // Before there is a tunnel.
    for (answer, code) in [
        ("echo 'adb: error' >&2; exit 1", "HEAD_UNIT_FAILED"),
        ("echo 0", "HEAD_UNIT_FAILED"),
        ("echo no port", "HEAD_UNIT_FAILED"),
    ] {
        let fixture = car("exit 0", &format!("*'forward tcp:0 tcp:5277') {answer};;"));
        let reply = Reply::from(fixture.head_unit(&["start"]).output().unwrap());
        assert_eq!(reply.error(code)["details"]["step"], "tunnel", "{answer}");
        assert!(!fixture.path("window").exists());
        let calls = fixture.lines("calls");
        assert!(
            !calls.iter().any(|call| call.contains("--remove")),
            "{calls:?}"
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_head_unit_says_if_its_tunnel_stays() {
    let warning = |list: &str, scenario: &str| {
        let stays = "*--remove*) echo 'adb: error: no device' >&2; exit 1;;";
        let fixture = car(scenario, &format!("{stays}\n*'forward --list') {list};;"));
        let (_, lines) = said(fixture.head_unit(&["start"]).output().unwrap());
        lines[1].clone()
    };
    let there = "echo 'PHONE1 tcp:5999 tcp:5277'";
    let left = warning(there, "exit 0");
    assert_eq!(left["data"]["ended"], "closed");
    assert_eq!(left["data"]["warning"]["code"], "TUNNEL_LEFT");
    assert!(warning("exit 1", "exit 0")["data"]["warning"].is_object());
    assert!(warning(there, "exit 3")["error"]["details"]["warning"].is_string());
    // It went with the phone. That of another port says nothing.
    for list in ["true", "echo 'PHONE2 tcp:59990 tcp:5277'"] {
        assert_eq!(
            warning(list, "exit 0")["data"]["warning"],
            Value::Null,
            "{list}"
        );
    }
}

/// What `dumpsys` and the sockets say, as on Android 16.
#[cfg(target_os = "macos")]
const READY: &str = "*'dumpsys package com.google.android.projection.gearhead')
printf 'Packages:\n    versionName=14.2-release\nHidden system packages:\n    versionName=1.2-stub\n';;
*'cat /proc/net/tcp /proc/net/tcp6')
printf '  sl  local_address\n   0: 00000000:149D 00000000:0000 0A 0\n';;";

#[cfg(target_os = "macos")]
#[test]
fn says_whether_a_head_unit_can_be_used() {
    let status = |fixture: &Fixture, args: &[&str]| {
        let args = [&["status"], args].concat();
        let output = fixture.head_unit(&args).output().unwrap();
        String::from_utf8(output.stdout).unwrap()
    };
    let fixture = car("", READY);
    let answer = status(&fixture, &["--device", "PHONE1"]);
    let sdk = fixture.path("sdk");
    let answer = answer.replace(sdk.to_str().unwrap(), "/sdk");
    matches_contract(&fixture, "head-unit-status.json", &answer);

    let app = |tunnel: &str| {
        let answer = status(&car("", tunnel), &["--device", "PHONE1"]);
        let answer: Value = serde_json::from_str(&answer).unwrap();
        answer["data"]["androidAuto"].clone()
    };
    assert_eq!(
        app("*dumpsys*) echo '  versionName=1.2.5-Stub';;"),
        json!({ "version": "1.2.5-Stub", "isStub": true, "serverRunning": false })
    );
    assert_eq!(
        app("*dumpsys*) echo 'Unable to find package';;"),
        json!({ "version": null, "isStub": false, "serverRunning": false })
    );
    let hidden = app("*dumpsys*) echo '  versionName=14';;\n*/proc/*) echo denied >&2; exit 1;;");
    assert_eq!(hidden["serverRunning"], Value::Null);

    // Nobody needs a phone, or adb, to see whether it is installed.
    fs::remove_dir_all(sdk).unwrap();
    fs::remove_file(fixture.path("calls")).unwrap();
    fs::remove_file(fixture.path("adb")).unwrap();
    let answer: Value = serde_json::from_str(&status(&fixture, &[])).unwrap();
    let nothing = json!({ "installed": false, "executable": null, "androidAuto": null });
    assert_eq!(answer["data"], nothing);
}

#[cfg(target_os = "macos")]
#[test]
fn opens_what_gets_a_phone_ready() {
    let fixture = car("", "");
    for page in ["settings", "store"] {
        let reply = Reply::from(fixture.head_unit(&["open", page]).output().unwrap());
        assert_eq!(reply.data(), &json!({ "opened": page }));
    }
    let start = "-t 7 shell am start -a";
    let app = "com.google.android.projection.gearhead";
    let calls = fixture.lines("calls");
    let calls = calls.iter().filter(|call| call.contains(start));
    let opened: Vec<_> = calls
        .map(|call| call.strip_suffix("; echo adbuddy:ended:$?").unwrap())
        .collect();
    assert_eq!(
        opened,
        [
            format!("{start} com.android.settings.action.SETTINGS -p {app}"),
            format!(
                "{start} android.intent.action.VIEW -d 'market://details?id={app}' -p com.android.vending"
            ),
        ]
    );
    // As older phones say it, with a status of 0.
    let failing = car(
        "",
        "*'am start'*) echo 'Error: Activity not started'; echo adbuddy:ended:0;;",
    );
    let reply = Reply::from(failing.head_unit(&["open", "store"]).output().unwrap());
    let details = &reply.error("HEAD_UNIT_FAILED")["details"];
    assert_eq!(details["adbOutput"], "Error: Activity not started");
}

#[cfg(target_os = "macos")]
#[test]
fn installs_a_head_unit_only_with_consent() {
    let fixture = car("", "");
    fs::remove_dir_all(fixture.path("sdk/extras")).unwrap();
    let install = |args: &[&str]| {
        let args = [&["install"], args].concat();
        let tools = fixture.path("other/cmdline-tools/latest/bin");
        let path = format!("{}:/usr/bin:/bin", tools.display());
        Reply::from(fixture.head_unit(&args).env("PATH", path).output().unwrap())
    };
    // The files come without the mark of a program.
    fixture.add_program(
        // That of another SDK, as Homebrew puts one on the PATH.
        "other/cmdline-tools/latest/bin/sdkmanager",
        "echo \"$*\" >>\"$folder/sdkmanager\"
sdk=${1#--sdk_root=}
if [ \"$2\" = 'extras;google;auto' ] && [ -e \"$folder/online\" ]; then
  mkdir -p \"$sdk/extras/google/auto\"; echo >\"$sdk/extras/google/auto/desktop-head-unit\"
fi",
    );
    let details = install(&[]).error("HEAD_UNIT_NOT_INSTALLED")["details"].clone();
    assert_eq!(details["license"], true);
    assert!(
        !fixture.path("sdkmanager").exists(),
        "something was accepted"
    );

    let details =
        install(&["--accept-licenses"]).error("HEAD_UNIT_NOT_INSTALLED")["details"].clone();
    assert_eq!(details["license"], false);
    fixture.write("online", "");
    let program = fixture.path("sdk/extras/google/auto/desktop-head-unit");
    let there = |installed: bool| json!({ "executable": program, "installed": installed });
    assert_eq!(install(&["--accept-licenses"]).data(), &there(true));
    let calls = fixture.lines("sdkmanager");
    let on_sdk = |what| format!("--sdk_root={} {what}", fixture.path("sdk").display());
    let both = [on_sdk("--licenses"), on_sdk("extras;google;auto")];
    assert_eq!(calls, [&both[..], &both].concat());
    // Now that it is there, nothing more is asked or run.
    assert_eq!(install(&[]).data(), &there(false));
    assert_eq!(fixture.lines("sdkmanager"), calls);

    // It would be of no use in an SDK where nobody looks.
    fs::remove_dir_all(fixture.path("sdk")).unwrap();
    let error = install(&["--accept-licenses"]);
    assert_eq!(
        error.error("HEAD_UNIT_NOT_INSTALLED")["details"]["hasSdk"],
        false
    );
    assert_eq!(fixture.lines("sdkmanager"), calls);
}

#[cfg(target_os = "macos")]
#[test]
fn a_head_unit_refuses_before_it_shows_anything() {
    let refused = |fixture: &Fixture, args: &[&str], code: &str| {
        let args = [&["start"], args].concat();
        Reply::from(fixture.head_unit(&args).output().unwrap()).error(code);
        assert!(!fixture.path("window").exists());
        let calls = fixture.lines("calls");
        assert!(!calls.iter().any(|it| it.contains("forward")), "{calls:?}");
    };
    let fixture = Fixture::listing(&CONTRACT_DEVICES, CONTRACT_IDENTITIES);
    fixture.write("leases/made-for-tests", "");
    refused(&fixture, &[], "HEAD_UNIT_NOT_INSTALLED");
    assert_eq!(fixture.lines("calls"), Vec::<String>::new());
    fixture.add_head_unit("exit 0");
    refused(&fixture, &["--device", "PHONE2"], "DEVICE_NOT_READY");
    refused(
        &fixture,
        &["--device", "emulator-5560"],
        "UNSUPPORTED_DEVICE",
    );
    refused(&fixture, &[], "DEVICE_AMBIGUOUS");
}

#[cfg(not(target_os = "macos"))]
#[test]
fn a_head_unit_needs_a_mac() {
    let fixture = Fixture::new("");
    for command in ["status", "install", "start"] {
        let reply = fixture.run(&["head-unit", command]);
        assert_eq!(reply.exit, Some(2));
        assert_eq!(reply.json["error"]["code"], "USAGE");
    }
    assert_eq!(fixture.lines("calls"), Vec::<String>::new());
}

// Recording

/// What scrcpy does with our `segments.c`, and what it says then. `begin` starts a clip, and
/// `clip` finishes it. SIGTERM finishes the one that is open.
const RECORDER_WORDS: &str = r#"
for argument; do case "$argument" in --record=*) base=${argument#--record=};; esac; done
number=0
begin() {
  number=$((number + 1)); name=$(printf '%s.%04d.mp4' "$base" $number)
  echo "footage $number" >"$name.inprogress"
  [ $number -gt 1 ] || echo "INFO: ADBuddy recording started"
}
clip() { mv "$name.inprogress" "$name"; echo "INFO: ADBuddy clip saved: $name (1x1)"; }
finish() { clip; echo "INFO: Recording complete to mp4 file: $base"; exit 0; }
wait_here() { echo $$ >"$folder/recording"; while :; do sleep 0.05; done; }
"#;

/// An app whose recorder runs `scenario`, and whose device answers for Show taps with what
/// is in the file `taps`.
fn recorder(scenario: &str) -> Fixture {
    recorder_of(PHONE, scenario)
}

fn recorder_of(device: &str, scenario: &str) -> Fixture {
    let fixture = app(&[device], &format!("{RECORDER_WORDS}\n{scenario}"));
    let answers = r#"case "$*" in
        *5554*name) printf 'Tablet\nOK\n' ;;
        *5554*path) printf '/avds/Tablet.avd\nOK\n' ;;
        *"settings get system show_touches") cat "$folder/taps" ;;
        *version.release) echo 16 ;;
        *version.sdk) echo 36 ;;
        *"wm size") echo 'Physical size: 1080x2424'; echo 'Override size: 540x1212' ;;
        *) echo "unexpected: $*" >&2; exit 1 ;;
    esac"#;
    let list = fs::read_to_string(fixture.path("scenario")).unwrap();
    let list = list.replace(CONTRACT_IDENTITIES, answers);
    fixture.write("scenario", list);
    fixture.write("taps", "null");
    fixture
}

impl Fixture {
    fn record(&self, args: &[&str]) -> Command {
        let folder = self.path("out");
        let folder = ["record", "--folder", folder.to_str().unwrap()];
        self.in_app(&[&folder[..], args].concat())
    }

    /// Records until the recorder says where it is, then closes the input.
    fn record_and_stop(&self, args: &[&str]) -> (Option<i32>, Vec<Value>) {
        let mut child = start(&mut self.record(args));
        self.wait_for("recording");
        drop(child.stdin.take());
        said(child.wait_with_output().unwrap())
    }

    /// What is in the output folder, hidden files too, with the time taken out of the names.
    /// Nothing of the recorder may still run.
    #[track_caller]
    fn recorded(&self) -> Vec<(String, String)> {
        self.has_ended();
        let entries = fs::read_dir(self.path("out")).unwrap();
        let mut files: Vec<_> = entries
            .map(|entry| {
                let entry = entry.unwrap();
                let name = entry.file_name().into_string().unwrap();
                assert!(entry.path().is_file(), "{name} is left");
                let ending = name.strip_prefix("Pixel-9_").unwrap()[21..].to_owned();
                let content = fs::read_to_string(entry.path()).unwrap();
                (ending, content.trim().to_owned())
            })
            .collect();
        files.sort();
        files
    }

    #[track_caller]
    fn has_ended(&self) {
        // Not those of another test, whose folder only starts the same.
        let root = format!("{}/", self.root.display());
        let left = Command::new("pgrep").args(["-f", &root]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&left.stdout), "");
    }
}

fn start(command: &mut Command) -> Child {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn files(expected: &[(&str, &str)]) -> Vec<(String, String)> {
    let owned = |(name, content): &(&str, &str)| (name.to_string(), content.to_string());
    expected.iter().map(owned).collect()
}

fn codes(last: &Value) -> Vec<&str> {
    let warnings = last["data"]["warnings"].as_array().unwrap();
    let codes = warnings.iter().map(|warning| warning["code"].as_str());
    codes.map(Option::unwrap).collect()
}

#[test]
fn records_until_it_is_asked_to_stop() {
    for how in ["input", "SIGTERM", "SIGINT", "SIGHUP"] {
        let fixture = recorder("trap finish TERM; begin; wait_here");
        let mut child = start(&mut fixture.record(&[]));
        fixture.wait_for("recording");
        match how {
            "SIGTERM" => signal(&child, libc::SIGTERM),
            "SIGINT" => signal(&child, libc::SIGINT),
            "SIGHUP" => signal(&child, libc::SIGHUP),
            _ => drop(child.stdin.take()),
        }
        let input = child.stdin.take();
        let (exit, lines) = said(child.wait_with_output().unwrap());
        drop(input);
        assert_eq!((exit, lines.len()), (Some(0), 3), "{how}: {lines:?}");
        let device = json!({ "serial": "PHONE1", "kind": "physical" });
        assert_eq!(lines[0]["event"], "ready");
        assert_eq!(
            lines[0]["data"],
            json!({ "device": device, "timeLimitSeconds": 180 })
        );
        assert_eq!(lines[1]["event"], "stopped");
        assert_eq!(lines[1]["data"]["ended"], "requested");
        let clip = &lines[1]["data"]["clips"][0];
        assert_eq!(fs::read(clip.as_str().unwrap()).unwrap(), b"footage 1\n");
        let clips = [json!({ "output": clip, "original": null, "frame": null })];
        assert_eq!(
            lines[2]["data"],
            json!({ "device": device, "ended": "requested", "clips": clips, "warnings": [] })
        );
        assert_eq!(fixture.recorded(), files(&[(".mp4", "footage 1")]));
    }
}

#[test]
fn records_as_the_options_say() {
    let fixture = recorder("begin; clip; echo 'INFO: Time limit reached'");
    let args = "--bit-rate 12 --scale 50 --time-limit 1m";
    let args: Vec<_> = args.split(' ').collect();
    let (exit, lines) = said(fixture.record(&args).output().unwrap());
    assert_eq!(exit, Some(0));
    assert_eq!(lines[2]["data"]["ended"], "timeLimit");
    let mut shown = fixture.lines("shown");
    let record = shown.iter().position(|it| it.starts_with("--record="));
    let record = shown.remove(record.unwrap());
    let hidden = Path::new(record.strip_prefix("--record=").unwrap());
    assert_eq!(
        hidden.parent().unwrap().parent(),
        Some(&*fixture.path("out"))
    );
    assert_eq!(
        shown,
        [
            "--serial=PHONE1",
            "--no-window",
            "--no-audio",
            "--capture-orientation=@0",
            "--video-codec=h264",
            "--record-format=mp4",
            "--video-bit-rate=12000000",
            "--time-limit=60",
            "--max-size=1212",
            "--no-control",
        ]
    );
    assert!(fixture.lines("environment")[0].ends_with("|unset|1"));
    // Nothing on the device was even asked about taps.
    let calls = fixture.lines("calls").join("\n");
    assert!(!calls.contains("show_touches"), "{calls}");

    for wrong in [
        "--bit-rate 0",
        "--bit-rate 201",
        "--scale 60",
        "--time-limit 4m",
        "--time-limit 0s",
    ] {
        let args: Vec<_> = wrong.split(' ').collect();
        let output = fixture.record(&args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{wrong}");
    }
}

#[test]
fn a_recording_goes_on_without_any_input() {
    let fixture = recorder("begin; sleep 1; clip; echo 'INFO: Time limit reached'");
    let (_, lines) = said(fixture.record(&[]).output().unwrap());
    assert_eq!(lines[2]["data"]["ended"], "timeLimit");
}

#[test]
fn every_clip_of_a_recording_is_saved_in_order() {
    let fixture = recorder("trap finish TERM; begin; clip; begin; clip; begin; wait_here");
    let (_, lines) = fixture.record_and_stop(&[]);
    let expected = [
        ("_01.mp4", "footage 1"),
        ("_02.mp4", "footage 2"),
        ("_03.mp4", "footage 3"),
    ];
    assert_eq!(fixture.recorded(), files(&expected));
    let clips = lines[1]["data"]["clips"].as_array().unwrap();
    let clips = clips.iter().map(|clip| clip.as_str().unwrap());
    let read: Vec<_> = clips
        .map(|clip| fs::read_to_string(clip).unwrap())
        .collect();
    assert_eq!(read, ["footage 1\n", "footage 2\n", "footage 3\n"]);
}

#[test]
fn canceling_before_the_first_picture_leaves_nothing() {
    // It has opened the file, but not said so yet.
    let opened = "echo footage >\"$base.0001.mp4.inprogress\"; wait_here";
    let ignores = format!("trap '' TERM; {opened}");
    for scenario in [opened, &ignores] {
        let fixture = recorder(scenario);
        let mut child = start(&mut fixture.record(&[]));
        fixture.wait_for("recording");
        drop(child.stdin.take());
        Reply::from(child.wait_with_output().unwrap()).error("CANCELED");
        assert_eq!(fixture.recorded(), []);
    }
}

#[test]
fn a_clip_that_starts_while_it_is_canceled_is_kept() {
    let fixture = recorder("trap 'begin; finish' TERM; wait_here");
    let (exit, lines) = fixture.record_and_stop(&[]);
    assert_eq!(exit, Some(0));
    assert_eq!(lines[0]["event"], "ready");
    assert_eq!(lines[2]["data"]["ended"], "requested");
    assert_eq!(fixture.recorded(), files(&[(".mp4", "footage 1")]));
}

#[test]
fn asking_twice_does_not_cut_the_recording_short() {
    let fixture = recorder("trap 'sleep 1; finish' TERM; begin; wait_here");
    let child = start(&mut fixture.record(&[]));
    fixture.wait_for("recording");
    signal(&child, libc::SIGINT);
    std::thread::sleep(Duration::from_millis(300));
    signal(&child, libc::SIGINT);
    let (exit, lines) = said(child.wait_with_output().unwrap());
    assert_eq!((exit, codes(&lines[2])), (Some(0), vec![]));
    assert_eq!(fixture.recorded(), files(&[(".mp4", "footage 1")]));
}

#[test]
fn says_where_a_clip_is_that_could_not_be_moved() {
    let fixture = recorder("begin; chmod 500 \"$folder/out\"; clip");
    let (exit, lines) = said(fixture.record(&[]).output().unwrap());
    fs::set_permissions(fixture.path("out"), fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(exit, Some(0));
    assert_eq!(codes(&lines[2]), ["ENDED_EARLY", "CLIP_NOT_MOVED"]);
    let clip = &lines[2]["data"]["clips"][0]["output"];
    assert_eq!(&lines[2]["data"]["warnings"][1]["file"], clip);
    assert_eq!(fs::read(clip.as_str().unwrap()).unwrap(), b"footage 1\n");
}

#[test]
fn a_recorder_that_shows_no_picture_is_ended() {
    let fixture = recorder("trap '' TERM; echo 'WARN: Waiting' >&2; wait_here");
    let reply = Reply::from(fixture.record(&[]).output().unwrap());
    reply.error("TIMEOUT");
    let said = &reply.json["error"]["details"]["recorderOutput"];
    assert_eq!(said, "WARN: Waiting");
    assert_eq!(fixture.recorded(), []);
}

#[test]
fn a_recorder_that_does_not_finish_loses_only_the_last_clip() {
    let fixture = recorder("trap '' TERM; begin; clip; begin; wait_here");
    let (exit, lines) = fixture.record_and_stop(&[]);
    assert_eq!(exit, Some(0));
    assert_eq!(lines[2]["data"]["ended"], "requested");
    assert_eq!(codes(&lines[2]), ["CLIP_LOST"]);
    assert_eq!(fixture.recorded(), files(&[(".mp4", "footage 1")]));
}

#[test]
fn a_recorder_that_misses_its_time_limit_is_asked_to_stop() {
    let fixture = recorder("trap finish TERM; begin; wait_here");
    let (exit, lines) = said(fixture.record(&["--time-limit", "1s"]).output().unwrap());
    assert_eq!(exit, Some(0));
    assert_eq!(lines[2]["data"]["ended"], "timeLimit");
    assert_eq!(codes(&lines[2]), [""; 0]);
    assert_eq!(fixture.recorded(), files(&[(".mp4", "footage 1")]));
}

#[test]
fn what_was_recorded_before_a_failure_is_kept() {
    // The words and the statuses are from scrcpy 4.1's `scrcpy.c` and `recorder.c`.
    let unplugged = "echo 'WARN: Device disconnected' >&2; exit 2";
    let failed = "rm \"$name.inprogress\"; echo \"ERROR: Recording failed to $base\" >&2
        echo 'ERROR: Recorder error' >&2; exit 1";
    for (end, warnings, words) in [
        (unplugged, &["ENDED_EARLY"][..], "PHONE1 was disconnected"),
        (
            failed,
            &["ENDED_EARLY", "CLIP_LOST"],
            "ERROR: Recorder error",
        ),
    ] {
        let finished = if end == unplugged { "clip;" } else { "" };
        let fixture = recorder(&format!("begin; clip; begin; {finished} {end}"));
        let (exit, lines) = said(fixture.record(&[]).output().unwrap());
        assert_eq!(exit, Some(0), "{lines:?}");
        assert_eq!(lines[2]["data"]["ended"], "interrupted");
        assert_eq!(codes(&lines[2]), warnings);
        let message = lines[2]["data"]["warnings"][0]["message"].as_str();
        assert!(message.unwrap().contains(words), "{message:?}");
        let expected = if end == unplugged { 2 } else { 1 };
        assert_eq!(fixture.recorded().len(), expected);
    }
}

#[test]
fn a_clip_that_only_lacks_its_name_is_kept() {
    // From our `segments.c`. The status can be 0 if this was the last clip.
    let scenario = "begin
        echo \"ERROR: Could not name the clip $name.inprogress: Permission denied\" >&2
        echo \"ERROR: Recording failed to $base\" >&2
        echo 'INFO: Time limit reached'";
    let fixture = recorder(scenario);
    let (exit, lines) = said(fixture.record(&[]).output().unwrap());
    assert_eq!(exit, Some(0));
    assert_eq!(codes(&lines[2]), [""; 0]);
    assert_eq!(fixture.recorded(), files(&[(".mp4", "footage 1")]));
}

#[test]
fn says_why_nothing_was_recorded() {
    for (scenario, code, words) in [
        (
            "echo 'WARN: Device disconnected' >&2; exit 2",
            "DEVICE_NOT_READY",
            json!("WARN: Device disconnected"),
        ),
        (
            "echo 'ERROR: Server connection failed' >&2; exit 1",
            "RECORDING_FAILED",
            json!("ERROR: Server connection failed"),
        ),
        ("begin; kill -9 $$", "RECORDING_FAILED", Value::Null),
    ] {
        let fixture = recorder(scenario);
        let (exit, lines) = said(fixture.record(&[]).output().unwrap());
        assert_eq!(exit, Some(1));
        let error = &lines.last().unwrap()["error"];
        assert_eq!(error["code"], code);
        assert_eq!(error["details"]["recorderOutput"], words);
        assert!(lines.iter().all(|line| line["event"] != "stopped"));
        assert_eq!(fixture.recorded(), []);
    }
}

#[test]
fn a_recording_that_nobody_reads_is_saved() {
    let fixture = recorder("trap finish TERM; begin; wait_here");
    let (reader, writer) = std::io::pipe().unwrap();
    let mut command = fixture.record(&[]);
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(writer)
        .spawn()
        .unwrap();
    drop(command);
    drop(reader);
    fixture.wait_for("recording");
    drop(child.stdin.take());
    assert_eq!(child.wait().unwrap().code(), Some(1));
    assert_eq!(fixture.recorded(), files(&[(".mp4", "footage 1")]));
}

/// The part of scrcpy on the device turns taps on, and off again when scrcpy is gone.
const TAPS: &str = "echo 1 >\"$folder/taps\"; trap 'echo 0 >\"$folder/taps\"; finish' TERM
begin; wait_here";

#[test]
fn show_taps_is_left_to_the_device() {
    let fixture = recorder(TAPS);
    let (exit, lines) = fixture.record_and_stop(&["--show-taps"]);
    assert_eq!((exit, codes(&lines[2])), (Some(0), vec![]));
    let shown = fixture.lines("shown");
    let taps = ["--show-touches", "--no-power-on", "--no-clipboard-autosync"];
    assert_eq!(shown[shown.len() - 3..], taps);
    assert!(!shown.contains(&"--no-control".into()));
    // We only ever read the setting.
    let calls = fixture.lines("calls").join("\n");
    assert!(calls.contains("settings get system show_touches"));
    assert!(!calls.contains("settings put") && !calls.contains("settings delete"));

    // Whoever has them on already keeps them.
    let fixture = recorder("trap finish TERM; begin; wait_here");
    fixture.write("taps", "1");
    let (_, lines) = fixture.record_and_stop(&["--show-taps"]);
    assert_eq!(codes(&lines[2]), [""; 0]);
    assert!(fixture.lines("shown").contains(&"--no-control".into()));
}

#[test]
fn says_if_show_taps_did_not_work() {
    let still_on = TAPS.replace("echo 0 ", "echo 1 ");
    let unknown = TAPS.replace("echo 0 >", "rm ");
    let never_on = "trap finish TERM; begin; wait_here";
    for (scenario, warning, words) in [
        (never_on, "SHOW_TAPS_NOT_SET", "did not turn on"),
        (&still_on, "SHOW_TAPS_NOT_RESTORED", "still on"),
        (&unknown, "SHOW_TAPS_NOT_RESTORED", "could not be checked"),
    ] {
        let fixture = recorder(scenario);
        let mut child = start(&mut fixture.record(&["--show-taps"]));
        fixture.wait_for("recording");
        // The setting is read after `ready`, which a cancel would cut short.
        std::thread::sleep(Duration::from_millis(500));
        drop(child.stdin.take());
        let (exit, lines) = said(child.wait_with_output().unwrap());
        assert_eq!((exit, codes(&lines[2])), (Some(0), vec![warning]));
        let message = lines[2]["data"]["warnings"][0]["message"].as_str().unwrap();
        assert!(message.contains(words), "{message}");
        assert_eq!(fixture.recorded().len(), 1);
    }

    // The error is all there is to say it with.
    let fixture = recorder("echo 1 >\"$folder/taps\"; exit 1");
    let (_, lines) = said(fixture.record(&["--show-taps"]).output().unwrap());
    let problem = lines[0]["error"]["details"]["showTaps"].as_str();
    assert!(problem.unwrap().contains("still on"), "{lines:?}");

    // The device can turn them on after the recorder has been told to end.
    let fixture = recorder("trap 'exit 0' TERM; wait_here");
    let mut child = start(&mut fixture.record(&["--show-taps"]));
    fixture.wait_for("recording");
    drop(child.stdin.take());
    std::thread::sleep(Duration::from_secs(1));
    fixture.write("taps", "1");
    let (_, lines) = said(child.wait_with_output().unwrap());
    assert_eq!(lines[0]["error"]["code"], "CANCELED");
    let problem = lines[0]["error"]["details"]["showTaps"].as_str();
    assert!(problem.unwrap().contains("still on"), "{lines:?}");

    let fixture = recorder("begin");
    fs::remove_file(fixture.path("taps")).unwrap();
    Reply::from(fixture.record(&["--show-taps"]).output().unwrap()).error("ADB_FAILED");
    fixture.never_showed();
}

#[test]
fn refuses_to_record_before_it_starts() {
    let fixture = recorder("begin");
    fixture.write("file", "");
    let file = fixture.path("file/inside");
    let into_file = ["record", "--folder", file.to_str().unwrap()];
    Reply::from(fixture.in_app(&into_file).output().unwrap()).error("OUTPUT_FAILED");
    fixture.never_showed();

    let fixture = app(&CONTRACT_DEVICES, "");
    let droidsim = ["--device", "emulator-5560"];
    Reply::from(fixture.record(&droidsim).output().unwrap()).error("UNSUPPORTED_DEVICE");
    let missing = Fixture::listing(&[PHONE], "");
    Reply::from(missing.record(&[]).output().unwrap()).error("RECORDER_MISSING");
}

/// Draws on a video, which is the text of the clip with something in front.
const DRAW_VIDEO: &str = r#"
part() { printf %s "$request" | sed 's/.*"'$1'":"\([^"]*\)".*/\1/'; }
request=$2
[ "$1" = video ] || exit 1
draw() { sed 's/^/framed /' "$(part input)" >"$(part output)"; }
answer() { echo '{"version":1,"ok":true,"frame":"skin"}'; }
"#;

/// A recorder with a program beside it that draws on videos.
fn film_studio(scenario: &str, media: &str) -> Fixture {
    film_studio_of(PHONE, scenario, media)
}

fn film_studio_of(device: &str, scenario: &str, media: &str) -> Fixture {
    let fixture = recorder_of(device, scenario);
    fixture.link("media", "bin/adbuddy-media");
    fixture.write("media", format!("{DRAW_VIDEO}\n{media}"));
    fixture
}

const TWO_CLIPS: &str = "begin; clip; begin; clip; echo 'INFO: Time limit reached'";

#[test]
fn every_clip_gets_a_framed_copy() {
    let fixture = film_studio(TWO_CLIPS, "draw; answer");
    let (exit, lines) = said(fixture.record(&["--frame", "--label"]).output().unwrap());
    assert_eq!((exit, codes(&lines[2])), (Some(0), vec![]), "{lines:?}");
    let expected = [
        ("_01.mp4", "footage 1"),
        ("_01_framed.mp4", "framed footage 1"),
        ("_02.mp4", "footage 2"),
        ("_02_framed.mp4", "framed footage 2"),
    ];
    assert_eq!(fixture.recorded(), files(&expected));
    let requests = fixture.lines("requests");
    for at in 0..2 {
        let clip = &lines[2]["data"]["clips"][at];
        let original = lines[1]["data"]["clips"][at].as_str().unwrap();
        let framed = original.replace(".mp4", "_framed.mp4");
        assert_eq!(
            *clip,
            json!({ "output": framed, "original": original, "frame": "skin" })
        );
        let request: Value = serde_json::from_str(&requests[at]).unwrap();
        assert_eq!(request["input"], original);
        assert_eq!(request["label"], "Android 16 / API 36");
        // A phone has no skin of its own.
        assert_eq!(request["frame"], json!({ "skins": null, "avd": null }));
    }
}

#[test]
fn an_emulator_is_framed_with_its_own_skin() {
    let fixture = film_studio_of(EMULATOR, TWO_CLIPS, "draw; answer");
    let sdk = fixture.path("sdk");
    fixture.add_adb("sdk/platform-tools/adb");
    let scenario = fixture.path("scenario");
    fs::copy(scenario, sdk.join("platform-tools/scenario")).unwrap();
    let args = ["--frame", "--sdk", sdk.to_str().unwrap()];
    let (exit, lines) = said(fixture.record(&args).output().unwrap());
    assert_eq!(exit, Some(0), "{lines:?}");
    let requests = fixture.lines("requests");
    assert_eq!(requests.len(), 2);
    for request in requests {
        let request: Value = serde_json::from_str(&request).unwrap();
        let frame = json!({ "skins": sdk.join("skins"), "avd": "/avds/Tablet.avd" });
        assert_eq!(request["frame"], frame);
        assert_eq!(request["label"], Value::Null);
    }
}

#[test]
fn a_clip_without_its_frame_is_kept() {
    let refuses =
        "echo '{\"version\":1,\"ok\":false,\"step\":\"frame\",\"message\":\"No track.\"}'; exit 1";
    for (media, words) in [
        (refuses, "No track."),
        ("draw", "without an answer"),
        ("draw; echo nonsense", "without an answer"),
        ("draw; kill -9 $$", "without an answer"),
        ("answer", "did not make a video"),
        (": >\"$(part output)\"; answer", "did not make a video"),
    ] {
        // Only the first one fails.
        let media = format!("case \"$2\" in *_01.mp4*) {media};; *) draw; answer;; esac");
        let fixture = film_studio(TWO_CLIPS, &media);
        let (exit, lines) = said(fixture.record(&["--frame"]).output().unwrap());
        assert_eq!((exit, codes(&lines[2])), (Some(0), vec!["FRAME_FAILED"]));
        let warning = &lines[2]["data"]["warnings"][0];
        let clips = &lines[2]["data"]["clips"];
        assert!(warning["message"].as_str().unwrap().contains(words));
        assert_eq!(warning["file"], clips[0]["output"]);
        assert_eq!(clips[0]["original"], Value::Null);
        assert_eq!(clips[1]["frame"], "skin");
        let expected = [
            ("_01.mp4", "footage 1"),
            ("_02.mp4", "footage 2"),
            ("_02_framed.mp4", "framed footage 2"),
        ];
        assert_eq!(fixture.recorded(), files(&expected), "{media}");
    }
}

#[test]
fn only_a_second_request_leaves_out_the_frames() {
    let film = "trap finish TERM; begin; wait_here";
    // Drawing goes on until this test has read that the clips are saved.
    let media = "draw; echo $$ >\"$folder/drawing\"
        for i in $(seq 100); do [ -e \"$folder/seen\" ] && answer && exit; sleep 0.1; done; exit 1";
    for (first, second, framed) in [
        ("signal", None, true),
        ("signal", Some("signal"), false),
        ("input", Some("signal"), false),
        // The app is gone, and the frames are still wanted.
        ("signal", Some("input"), true),
    ] {
        let fixture = film_studio(film, media);
        let mut child = start(&mut fixture.record(&["--frame"]));
        fixture.wait_for("recording");
        let mut input = child.stdin.take();
        let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut ask = |how| match how {
            "input" => drop(input.take()),
            _ => signal(&child, libc::SIGTERM),
        };
        ask(first);
        let mut next = || one_object(format!("{}\n", output.next().unwrap().unwrap()).as_bytes());
        let mut lines = vec![next(), next()];
        fixture.wait_for("drawing");
        if let Some(second) = second {
            ask(second);
        }
        if framed {
            fs::write(fixture.path("seen"), "").unwrap();
        }
        lines.push(next());
        assert_eq!(child.wait().unwrap().code(), Some(0));
        assert_eq!(lines[1]["event"], "stopped");
        let last = &lines[2]["data"];
        assert_eq!(last["ended"], "requested");
        if framed {
            assert_eq!(codes(&lines[2]), [""; 0], "{first} {second:?}");
            assert_eq!(fixture.recorded().len(), 2);
        } else {
            assert_eq!(codes(&lines[2]), ["FRAME_CANCELED"], "{first} {second:?}");
            assert_eq!(last["clips"][0]["output"], lines[1]["data"]["clips"][0]);
            assert_eq!(fixture.recorded(), files(&[(".mp4", "footage 1")]));
        }
    }
}

#[test]
fn says_before_it_records_that_it_cannot_draw() {
    let fixture = recorder("begin");
    Reply::from(fixture.record(&["--frame"]).output().unwrap()).error("MEDIA_HELPER_MISSING");
    assert!(fixture.lines("calls").is_empty());
    let output = fixture.record(&["--label"]).output().unwrap();
    assert_eq!(output.status.code(), Some(2));

    let fixture = film_studio("begin", "");
    let scenario = fs::read_to_string(fixture.path("scenario")).unwrap();
    fixture.write("scenario", scenario.replace("echo 36", "echo"));
    let reply = Reply::from(fixture.record(&["--frame", "--label"]).output().unwrap());
    let error = reply.error("IMAGE_PROCESSING_FAILED");
    assert_eq!(error["details"]["step"], "label");
    fixture.never_showed();
}

#[test]
fn a_recording_matches_the_contract() {
    let scenario = "begin; clip; begin; clip; echo 'WARN: Device disconnected' >&2; exit 2";
    for (scenario, name) in [
        (scenario, "record.jsonl"),
        ("begin; kill -9 $$", "record-failed.jsonl"),
    ] {
        let media = "case \"$2\" in *_01.mp4*) draw; answer;; esac";
        let fixture = film_studio(scenario, media);
        let output = fixture.record(&["--frame"]).output().unwrap();
        let mut answer = String::from_utf8(output.stdout).unwrap();
        answer = answer.replace(fixture.path("out").to_str().unwrap(), "/shots");
        if let Some(name) = fixture.outputs().first() {
            let time = time_in(name, "Pixel-9_", "_01.mp4").to_owned();
            answer = answer.replace(&time, "2026-12-25_093005_042");
        }
        matches_contract(&fixture, name, &answer);
    }
}

// Documentation

#[test]
fn documents_every_command_and_error_code() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let guide = fs::read_to_string(root.join("docs/cli.md")).unwrap();
    let rows = |heading: &str| -> Vec<String> {
        let section = guide.split(heading).nth(1).unwrap();
        section
            .lines()
            .skip_while(|line| !line.starts_with("| ---"))
            .skip(1)
            .take_while(|line| line.starts_with('|'))
            .map(|line| line.split('`').nth(1).unwrap().to_owned())
            .collect()
    };
    let commands: Vec<_> = rows("# The `adbuddy` command")
        .iter()
        .map(|row| row.split(' ').nth(1).unwrap().to_owned())
        .collect();
    let capabilities = Fixture::new("").run(&["capabilities"]);
    assert_eq!(capabilities.data()["commands"], json!(commands));

    let source = fs::read_to_string(root.join("crates/core/src/error.rs")).unwrap();
    let codes: Vec<_> = source
        .split("pub enum Code {")
        .nth(1)
        .unwrap()
        .split('}')
        .next()
        .unwrap()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("//"))
        .map(|name| {
            let mut code = String::new();
            for letter in name.trim_end_matches(',').chars() {
                if letter.is_uppercase() && !code.is_empty() {
                    code.push('_');
                }
                code.push(letter.to_ascii_uppercase());
            }
            code
        })
        .collect();
    let mut documented = rows("## Error codes");
    let mut defined = codes;
    documented.sort();
    defined.sort();
    assert_eq!(documented, defined);
}

// Watching devices

/// `adbuddy devices --watch` with an adb that says what the test writes.
struct Watch {
    fixture: Fixture,
    child: Child,
    lines: Receiver<String>,
}

const LONG: Duration = Duration::from_secs(20);

impl Watch {
    /// `scenario` answers what emulators are asked.
    fn new(scenario: &str) -> Self {
        let mut watch = Self::unread(scenario);
        let (sender, lines) = channel();
        let output = BufReader::new(watch.child.stdout.take().unwrap());
        std::thread::spawn(move || {
            for line in output.lines() {
                if sender.send(line.unwrap()).is_err() {
                    break;
                }
            }
        });
        watch.lines = lines;
        watch
    }

    fn unread(scenario: &str) -> Self {
        let fixture = Fixture::new(&format!(
            "if [ \"$1\" = track-devices ]; then echo $$ >\"$folder/pid\"; \
             exec <\"$folder/feed\"; echo yes >\"$folder/opened\"; exec cat; fi\n{scenario}"
        ));
        let feed = std::ffi::CString::new(fixture.path("feed").to_str().unwrap()).unwrap();
        // SAFETY: the path is a terminated string.
        assert_eq!(unsafe { libc::mkfifo(feed.as_ptr(), 0o600) }, 0);
        let child = fixture
            .command(&["devices", "--watch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        Self {
            fixture,
            child,
            lines: channel().1,
        }
    }

    /// Waits until adb runs. It ends when the result is dropped, as if its server had.
    fn server(&self) -> File {
        let _ = fs::remove_file(self.fixture.path("opened"));
        let feed = self.fixture.path("feed");
        let server = OpenOptions::new().write(true).open(feed).unwrap();
        // If this end were closed before the other is open, macOS could leave that waiting.
        self.fixture.wait_for("opened");
        server
    }

    #[track_caller]
    fn next(&self) -> Value {
        one_object(format!("{}\n", self.lines.recv_timeout(LONG).unwrap()).as_bytes())
    }

    /// The serials and names in the next list.
    #[track_caller]
    fn names(&self) -> Vec<(String, String)> {
        let line = self.next();
        assert_eq!(line["event"], "devices", "{line}");
        assert_eq!(line.get("ok"), None);
        let devices = line["data"]["devices"].as_array().unwrap().iter();
        let text = |it: &Value| it.as_str().unwrap().to_owned();
        devices
            .map(|it| (text(&it["serial"]), text(&it["name"])))
            .collect()
    }

    #[track_caller]
    fn unavailable(&self) -> Value {
        let line = self.next();
        assert_eq!(line["event"], "unavailable", "{line}");
        line["error"].clone()
    }

    #[track_caller]
    fn says_nothing(&self) {
        let line = self.lines.recv_timeout(Duration::from_millis(500));
        assert!(line.is_err(), "{line:?}");
    }

    fn times_asked(&self) -> usize {
        let calls = self.fixture.lines("calls");
        calls
            .iter()
            .filter(|call| call.contains("emu avd name"))
            .count()
    }

    /// The last line, once everything has ended.
    #[track_caller]
    fn end(mut self) -> Reply {
        // On a slow computer, a change may still have been told before. An end is no failure.
        let last = loop {
            let line = self.next();
            if line.get("ok").is_some() {
                break line;
            }
            assert_eq!(line["event"], "devices", "{line}");
            // Nor is it an emulator that does not answer.
            assert!(!line.to_string().contains("Canceled"), "{line}");
        };
        assert!(self.lines.recv_timeout(LONG).is_err(), "more followed");
        let exit = self.child.wait().unwrap().code();
        assert!(is_gone(&self.fixture.wait_for("pid")), "adb is left");
        Reply { exit, json: last }
    }

    /// Ends with an error by itself, while its input is still open.
    #[track_caller]
    fn gives_up(mut self, mut meanwhile: impl FnMut()) {
        let give_up = Instant::now() + LONG;
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < give_up, "still runs");
            meanwhile();
            std::thread::sleep(Duration::from_millis(50));
        };
        assert_eq!(status.code(), Some(1));
        assert!(is_gone(&self.fixture.wait_for("pid")), "adb is left");
    }

    #[track_caller]
    fn close(mut self) {
        drop(self.child.stdin.take());
        assert_eq!(self.end().data(), &json!({ "ended": "inputClosed" }));
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // Let it end its adb.
        drop(self.child.stdin.take());
        let give_up = Instant::now() + Duration::from_secs(5);
        while Instant::now() < give_up && matches!(self.child.try_wait(), Ok(None)) {
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn list(devices: &[&str]) -> Vec<u8> {
    let lines: String = devices.iter().map(|line| format!("{line}\n")).collect();
    format!("{:04x}{lines}", lines.len()).into_bytes()
}

fn named(serial: &str, name: &str) -> (String, String) {
    (serial.into(), name.into())
}

/// An emulator on connection `id`.
fn emulator(state: &str, id: u32) -> String {
    format!("emulator-5554 {state} product:s model:sdk device:emu64a transport_id:{id}")
}

/// Runs the AVD whose name is in the file `avd`, and hangs while there is no such file.
const RUNS_AVD: &str = "if [ ! -e \"$folder/avd\" ]; then exec sleep 60; fi
case \"$*\" in
*name) cat \"$folder/avd\"; echo OK;;
*path) printf '/avds/x.avd\nOK\n';;
esac";

#[test]
fn watch_reports_each_change_once() {
    let watch = Watch::new(RUNS_AVD);
    watch.fixture.write("avd", "Tablet\n");
    let mut adb = watch.server();
    adb.write_all(&list(&[])).unwrap();
    assert_eq!(watch.names(), []);
    adb.write_all(&list(&[PHONE])).unwrap();
    assert_eq!(watch.names(), [named("PHONE1", "Pixel 9")]);
    adb.write_all(&list(&[PHONE])).unwrap();
    watch.says_nothing();
    let tablet = named("emulator-5554", "Tablet");
    for state in ["device", "offline", "device"] {
        let list = list(&[PHONE, &emulator(state, 8)]);
        adb.write_all(&list).unwrap();
        assert_eq!(watch.names()[1], tablet, "{state}");
    }
    assert_eq!(watch.times_asked(), 1);
    adb.write_all(&list(&[])).unwrap();
    assert_eq!(watch.names(), []);
    watch.close();
}

#[test]
fn watch_has_the_same_devices_as_the_list() {
    let watch = Watch::new(RUNS_AVD);
    watch.fixture.write("avd", "Tablet\n");
    let devices = [PHONE, &emulator("device", 8)];
    watch.server().write_all(&list(&devices)).unwrap();
    let watched = watch.next()["data"].clone();
    let scenario = format!("folder='{}'\n{RUNS_AVD}", watch.fixture.root.display());
    let listed = Fixture::listing(&devices, &scenario).run(&["devices"]);
    assert_eq!(watched["devices"], listed.data()["devices"]);
    assert_eq!(watched["adb"]["source"], listed.data()["adb"]["source"]);
}

/// Compares an answer with the saved one that the Mac app's tests read, so that both stay
/// in step. After an intended change, copy the new text from the failure into the file.
#[track_caller]
fn matches_contract(fixture: &Fixture, name: &str, answer: &str) {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/contract")
        .join(name);
    let adb = fixture.path("adb");
    let answer = answer.replace(adb.to_str().unwrap(), "/sdk/platform-tools/adb");
    let saved = fs::read_to_string(&file).unwrap_or_default();
    assert!(answer == saved, "{} should be:\n{answer}", file.display());
}

const CONTRACT_DEVICES: [&str; 5] = [
    "PHONE1 device usb:1-1 product:p model:Pixel_9 device:d transport_id:1",
    "PHONE2 unauthorized usb:1-2 transport_id:2",
    "emulator-5554 device product:s model:sdk_gphone64 device:emu64a transport_id:3",
    "emulator-5556 offline transport_id:4",
    "emulator-5560 device product:x model:droidsim device:droidsim transport_id:5",
];
const CONTRACT_IDENTITIES: &str = "case \"$*\" in
*5554*name) printf 'Tablet\nOK\n';;
*5554*path) printf '/avds/Tablet.avd\nOK\n';;
*5560*) echo adbuddy-com.example-tablet;;
*) echo 'error: device offline' >&2; exit 1;;
esac";

#[test]
fn devices_match_the_contract() {
    let fixture = Fixture::listing(&CONTRACT_DEVICES, CONTRACT_IDENTITIES);
    let output = fixture.command(&["devices"]).output().unwrap();
    let answer = String::from_utf8(output.stdout).unwrap();
    matches_contract(&fixture, "devices.json", &answer);

    let failing = Fixture::new("echo 'cannot connect to daemon' >&2; exit 1");
    let output = failing.command(&["devices"]).output().unwrap();
    let answer = String::from_utf8(output.stdout).unwrap();
    matches_contract(&failing, "devices-failed.json", &answer);
}

#[test]
fn what_the_sdk_offers_matches_the_contract() {
    let fixture = Fixture::new("");
    let tool = |name: &str, answer: &str| {
        let file = format!("sdk/cmdline-tools/latest/bin/{name}");
        fixture.write(&file, format!("#!/bin/sh\ncat <<'END'\n{answer}\nEND\n"));
        let program = fs::Permissions::from_mode(0o755);
        fs::set_permissions(fixture.path(&file), program).unwrap();
    };
    tool(
        "avdmanager",
        "Available devices definitions:\n\
        id: 0 or \"tv_4k\"\n    Name: Television (4K)\n    OEM : Google\n    Tag : android-tv\n\
        ---------\nid: 1 or \"Galaxy Nexus\"\n    Name: Galaxy Nexus\n    OEM : ",
    );
    tool(
        "sdkmanager",
        "Installed packages:\n\
        \x20 system-images;android-35-ext15;default;x86_64 | 2.0.0 | Plain | system-images/y\n\n\
        Available Packages:\n\
        \x20 system-images;android-37.2;android-tv;arm64-v8a | 1 | TV",
    );
    let sdk = format!("--sdk={}", fixture.path("sdk").display());
    for what in ["profiles", "images"] {
        let output = fixture.command(&["emulator", what, &sdk]).output().unwrap();
        let answer = String::from_utf8(output.stdout).unwrap();
        matches_contract(&fixture, &format!("emulator-{what}.json"), &answer);
    }
}

#[test]
fn a_screenshot_matches_the_contract() {
    let fixture = studio(PHONE, DRAW);
    let output = fixture.studio_command(&EVERYTHING).output().unwrap();
    let names = fixture.outputs();
    let time = time_in(&names[0], "Pixel-9_", ".png");
    let answer = String::from_utf8(output.stdout)
        .unwrap()
        .replace(fixture.path("out").to_str().unwrap(), "/shots")
        .replace(time, "2026-12-25_093005_042");
    matches_contract(&fixture, "screenshot.json", &answer);
}

#[test]
fn watched_devices_match_the_contract() {
    let mut watch = Watch::new(CONTRACT_IDENTITIES);
    let mut adb = watch.server();
    let mut answer = String::new();
    let mut hear = |watch: &Watch| {
        answer += &watch.lines.recv_timeout(LONG).unwrap();
        answer += "\n";
    };
    adb.write_all(&list(&CONTRACT_DEVICES)).unwrap();
    hear(&watch);
    drop(adb);
    hear(&watch);
    watch.server().write_all(&list(&[])).unwrap();
    hear(&watch);
    // That server ends too, which may be told before the end.
    drop(watch.child.stdin.take());
    let last = watch.lines.iter().find(|line| line.contains("\"ok\""));
    answer += &last.unwrap();
    answer += "\n";
    matches_contract(&watch.fixture, "devices-watch.jsonl", &answer);
}

#[test]
fn watch_puts_lists_together() {
    let watch = Watch::new("");
    let mut adb = watch.server();
    for byte in list(&[PHONE]) {
        adb.write_all(&[byte]).unwrap();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(watch.names(), [named("PHONE1", "Pixel 9")]);
    // The older of two that arrive together does not matter.
    let other = "PHONE2 device model:Other transport_id:9";
    let both = [list(&[]), list(&[other])].concat();
    adb.write_all(&both).unwrap();
    assert_eq!(watch.names(), [named("PHONE2", "Other")]);
    watch.close();
}

#[test]
fn watch_goes_on_with_a_new_server() {
    let watch = Watch::new(RUNS_AVD);
    watch.fixture.write("avd", "Tablet\n");
    let running = list(&[&emulator("device", 1)]);
    let mut adb = watch.server();
    adb.write_all(&running).unwrap();
    assert_eq!(watch.names(), [named("emulator-5554", "Tablet")]);
    drop(adb);
    assert_eq!(watch.unavailable()["code"], "ADB_FAILED");
    // It fails again in the same way, which is no news.
    let runs = || {
        watch
            .fixture
            .lines("calls")
            .iter()
            .filter(|it| it.starts_with("track"))
            .count()
    };
    drop(watch.server());
    let give_up = Instant::now() + LONG;
    while runs() < 3 {
        assert!(Instant::now() < give_up, "did not try again");
        std::thread::sleep(Duration::from_millis(10));
    }
    // The new server counts connections from 1 again.
    watch.fixture.write("avd", "Foldable\n");
    let mut adb = watch.server();
    adb.write_all(&running).unwrap();
    assert_eq!(watch.names(), [named("emulator-5554", "Foldable")]);
    drop(adb);
    watch.unavailable();
    // The same list is news after a failure.
    let mut adb = watch.server();
    adb.write_all(&running).unwrap();
    assert_eq!(watch.names(), [named("emulator-5554", "Foldable")]);
    watch.close();
}

#[test]
fn watch_asks_a_new_connection_what_it_runs() {
    let watch = Watch::new(RUNS_AVD);
    watch.fixture.write("avd", "Tablet\n");
    let mut adb = watch.server();
    adb.write_all(&list(&[&emulator("device", 1)])).unwrap();
    assert_eq!(watch.names(), [named("emulator-5554", "Tablet")]);
    watch.fixture.write("avd", "Foldable\n");
    adb.write_all(&list(&[&emulator("device", 2)])).unwrap();
    assert_eq!(watch.names(), [named("emulator-5554", "Foldable")]);
    watch.close();
}

#[test]
fn watch_asks_an_emulator_that_hangs_again() {
    let watch = Watch::new(RUNS_AVD);
    let mut adb = watch.server();
    let start = Instant::now();
    adb.write_all(&list(&[PHONE, &emulator("device", 1)]))
        .unwrap();
    let line = watch.next();
    assert!(start.elapsed() < Duration::from_secs(8), "held the list up");
    let devices = &line["data"]["devices"];
    assert_eq!(devices[0]["name"], "Pixel 9");
    assert_eq!(devices[1]["name"], "emulator-5554");
    assert_ne!(devices[1]["identityError"], Value::Null);
    watch.fixture.write("avd", "Tablet\n");
    let line = watch.next();
    assert_eq!(line["data"]["devices"][1]["name"], "Tablet");
    assert_eq!(line["data"]["devices"][1]["identityError"], Value::Null);
    watch.close();
}

#[test]
fn watch_refuses_what_is_no_list() {
    let watch = Watch::new("");
    watch.server().write_all(b"error: unknown command").unwrap();
    assert_eq!(watch.unavailable()["code"], "ADB_FAILED");
    watch.server().write_all(&list(&[PHONE])).unwrap();
    assert_eq!(watch.names(), [named("PHONE1", "Pixel 9")]);
}

#[test]
fn watch_says_what_adb_said() {
    let fixture = Fixture::new("echo 'usage: adb' >&2; exit 1");
    let mut child = fixture
        .command(&["devices", "--watch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let give_up = Instant::now() + LONG;
    // Until it has tried again and told whatever it had to tell about the first time.
    while fixture.lines("calls").len() < 3 {
        assert!(Instant::now() < give_up, "did not try again");
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(child.stdin.take());
    let output = child.wait_with_output().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    let lines: Vec<Value> = text
        .lines()
        .map(|it| serde_json::from_str(it).unwrap())
        .collect();
    assert_eq!(lines.len(), 2, "{text}");
    assert_eq!(lines[0]["error"]["details"]["adbOutput"], "usage: adb");
    assert_eq!(lines[1]["data"]["ended"], "inputClosed");
}

#[test]
fn watch_ends_on_a_signal_at_any_time() {
    for (what, devices) in [
        ("before the first list", None),
        ("while an emulator is asked", Some(emulator("device", 1))),
        ("while nothing changes", Some(PHONE.to_owned())),
    ] {
        let watch = Watch::new("echo $$ >\"$folder/asked\"; exec sleep 60");
        let mut adb = watch.server();
        watch.fixture.wait_for("pid");
        if let Some(device) = &devices {
            adb.write_all(&list(&[device])).unwrap();
            if device == PHONE {
                watch.names();
            } else {
                watch.fixture.wait_for("asked");
            }
        }
        signal(&watch.child, libc::SIGTERM);
        let start = Instant::now();
        let asked = watch.fixture.path("asked");
        let asked = asked.exists().then(|| watch.fixture.wait_for("asked"));
        watch.end().error("CANCELED");
        assert!(start.elapsed() < Duration::from_secs(10), "{what}");
        assert!(asked.is_none_or(|pid| is_gone(&pid)), "{what}");
    }
}

#[test]
fn watch_ends_when_nobody_can_read_it() {
    let mut watch = Watch::unread("");
    let mut adb = watch.server();
    drop(watch.child.stdout.take());
    // A program that another test just started may keep the output open a little longer, so one
    // change is not enough.
    let lists = [list(&[PHONE]), list(&[])];
    let mut changes = lists.iter().cycle();
    watch.gives_up(|| {
        let _ = adb.write_all(changes.next().unwrap());
    });
}

#[test]
fn watch_ends_when_nobody_reads_it() {
    let watch = Watch::unread("");
    let mut adb = watch.server();
    // Far more than a pipe holds.
    let phones: Vec<_> = (0..900)
        .map(|id| format!("PHONE{id} device transport_id:{id}"))
        .collect();
    let phones: Vec<_> = phones.iter().map(String::as_str).collect();
    adb.write_all(&list(&phones)).unwrap();
    watch.gives_up(|| {});
}

#[test]
fn watch_without_input_ends_at_once() {
    let fixture = Fixture::new("exec sleep 60");
    let reply = fixture.run(&["devices", "--watch"]);
    assert_eq!(reply.data(), &json!({ "ended": "inputClosed" }));
}

#[test]
fn watch_refuses_a_wrong_adb() {
    let reply = Fixture::new("").run(&["devices", "--watch", "--adb", "/no/adb"]);
    reply.error("ADB_INVALID");
}

#[test]
fn watch_follows_what_a_serial_stands_for() {
    // DroidSim shows only once it is online that it is no emulator. This adb is too old to
    // number connections.
    let scenario = "case \"$*\" in
*\"emu avd\"*) echo OK;;
*getprop*) echo Fold;;
esac";
    let watch = Watch::new(scenario);
    let mut adb = watch.server();
    adb.write_all(&list(&["emulator-5554 offline"])).unwrap();
    assert_eq!(watch.names(), [named("emulator-5554", "emulator-5554")]);
    adb.write_all(&list(&["emulator-5554 device model:x device:droidsim"]))
        .unwrap();
    let line = watch.next();
    let device = &line["data"]["devices"][0];
    assert_eq!(
        (&device["kind"], &device["name"]),
        (&json!("droidsim"), &json!("Fold"))
    );
    assert_eq!(device["identityError"], Value::Null);
    watch.close();
}

#[test]
fn watch_gives_up_on_an_adb_that_says_nothing() {
    let watch = Watch::new("");
    let adb = watch.server();
    let error = watch.unavailable();
    assert_eq!(error["message"], "adb sent no list of devices in time.");
    drop(adb);
    // It waits before the next try. A signal ends that too.
    signal(&watch.child, libc::SIGTERM);
    watch.end().error("CANCELED");
}

#[test]
fn watch_gives_up_on_an_adb_that_closes_its_output() {
    let fixture = Fixture::new(
        "echo 'daemon started' >&2; printf '0000'; echo $$ >\"$folder/pid\"
exec >/dev/null 2>&1; exec sleep 60",
    );
    let mut child = fixture
        .command(&["devices", "--watch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut next = || -> Value { serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap() };
    assert_eq!(next()["data"]["devices"], json!([]));
    let error = next()["error"].clone();
    assert_eq!(error["message"], "adb closed its output but did not exit.");
    drop(child.stdin.take());
    // It may have tried again meanwhile.
    let last = std::iter::repeat_with(next).find(|line| line.get("ok").is_some());
    assert_eq!(last.unwrap()["data"]["ended"], "inputClosed");
    assert!(child.wait().unwrap().success());
    assert!(is_gone(&fixture.wait_for("pid")));
}

#[test]
fn watch_gives_the_reason_of_the_end_only() {
    let fixture =
        Fixture::new("echo 'daemon started' >&2; sleep 0.3; printf '0000'; sleep 0.3; exit 1");
    let mut child = fixture
        .command(&["devices", "--watch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut next = || -> Value { serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap() };
    assert_eq!(next()["event"], "devices");
    let error = next()["error"].clone();
    assert_eq!(error["message"], "adb exited with status 1.");
    assert_eq!(error["details"], json!({ "exitCode": 1 }));
    drop(child.stdin.take());
    child.wait().unwrap();
}
