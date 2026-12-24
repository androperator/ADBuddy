//! Installing apps, what is done with them, and links.

use super::*;

/// What the device's shell runs, unless a test says otherwise. Each call leaves its arguments,
/// one to a line.
const DEVICE: &str = r#"
note() { for word; do printf '%s\n' "$word"; done >>"$folder/$name"; }
am() { name=am; note "$@"; echo "Starting: Intent { act=x dat=$5 }"; }
pm() { name=pm; note "$@"; echo Success; }
cmd() { for app; do :; done; printf '1 activities found:\n  Activity #0:\n    %s/.A$B\n' "$app"; }
dumpsys() { echo '  mResumedActivity: ActivityRecord{1a2b u0 com.front/.Main t12}'; }
"#;

/// adb as it is with a phone, whose shell reads one line. `more` comes before that.
const ADB: &str = r#"
shift 2
. "$folder/more"
case "$1" in
shell) shift; exec sh -c "folder='$folder'; . '$folder/device'; $*";;
install) echo "${ADB_INSTALL_DEFAULT_INCREMENTAL-unset}" >>"$folder/incremental"
  printf 'Performing Streamed Install\nSuccess\n';;
esac
"#;

pub fn phone_with(more: &str, device: &str) -> Fixture {
    phones_with(&[PHONE], more, device)
}

fn phones_with(phones: &[&str], more: &str, device: &str) -> Fixture {
    let fixture = Fixture::listing(phones, ADB);
    fixture.write("more", more);
    fixture.write("device", format!("{DEVICE}\n{device}"));
    fixture.write("leases/made-for-tests", "");
    fixture.write("a.apk", "an app");
    fixture
}

/// Has `aapt2` in the newest build tools do this.
fn add_aapt2(fixture: &Fixture, scenario: &str) {
    for (version, scenario) in [("9.0.0", "exit 9"), ("36.0.0", scenario)] {
        fixture.link("aapt2", &format!("sdk/build-tools/{version}/aapt2"));
        fixture.write(&format!("aapt2-{version}"), scenario);
    }
}

const BADGING: &str = "echo \"package: name='com.example' versionCode='1'\"
echo \"launchable-activity: name='com.example.A\\$B'  label='x'\"";

impl Fixture {
    pub fn using(&self, args: &[&str]) -> Command {
        let mut command = self.in_app(args);
        command.env("ANDROID_HOME", self.path("sdk"));
        command
    }

    pub fn does(&self, args: &[&str]) -> Reply {
        Reply::from(self.using(args).output().unwrap())
    }

    /// The commands that change the device. Each in its shell has to say how it ended.
    pub fn changes(&self) -> Vec<String> {
        let calls = self.lines("calls").into_iter();
        calls
            .filter(|call| {
                !call.starts_with("devices")
                    && !call.contains("dumpsys")
                    && !call.contains(" query-")
            })
            .map(|call| match call.strip_suffix("; echo adbuddy:ended:$?") {
                Some(command) => command.into(),
                None if call.contains(" install ") => call,
                // Only looking.
                None if call.contains(" cmd overlay l") => call,
                None => panic!("{call} does not say how it ended"),
            })
            .collect()
    }
}

/// Replaces the fixture's folder, which is another one each time.
pub fn matches(fixture: &Fixture, name: &str, command: &mut Command) {
    let output = command.output().unwrap();
    let answer = String::from_utf8(output.stdout).unwrap();
    let answer = answer.replace(fixture.root.to_str().unwrap(), "/work");
    matches_contract(fixture, name, &answer);
}

// Text that arrives as it was

#[test]
fn a_link_arrives_whole() {
    for link in [
        "https://a.example/?x=1&y=2;z#top",
        "app://$(touch$IFS$folder/hacked)`touch$IFS$folder/hacked`",
        "app://it's/\"quoted\"/'",
        "app://*/?/[a]/{b,c}/~/\\n/%20",
        "app://é/日本",
        "app://x/Error:/Exception",
    ] {
        let fixture = phone_with("", "");
        let reply = fixture.does(&["open-link", link, "--package", "com.example"]);
        assert_eq!(reply.data()["uri"], link);
        let expected = [
            "start",
            "-W",
            "-a",
            "android.intent.action.VIEW",
            "-d",
            link,
            "-p",
            "com.example",
        ];
        assert_eq!(fixture.lines("am"), expected, "{link}");
        assert!(!fixture.path("hacked").exists(), "{link}");
    }
}

#[test]
fn refuses_what_is_no_package_or_link() {
    let fixture = phone_with("", "");
    let long = "a".repeat(256);
    let mut wrong = vec![];
    for package in ["-r", "a;b", "", "a b", &long] {
        wrong.push(vec!["app", "stop", "--", package]);
        wrong.push(vec!["app", "uninstall", "--", package]);
        wrong.push(vec!["open-link", "app:x", "--package", package]);
    }
    for link in ["a.example", "https://", "app://a\nb", "app://a b", "-d"] {
        wrong.push(vec!["open-link", "--", link]);
    }
    wrong.extend([
        vec!["app", "stop"],
        vec!["app", "stop", "com.a", "--foreground"],
        vec!["app", "uninstall"],
        vec!["app", "uninstall", "--foreground"],
        vec!["app", "stop", "com.a", "--restart"],
        vec!["app", "current", "com.a"],
        vec!["install"],
        vec!["install", "a.apk", "b.apk"],
    ]);
    for args in wrong {
        let reply = fixture.does(&args);
        assert_eq!(reply.exit, Some(2), "{args:?}");
        assert_eq!(reply.json["error"]["code"], "USAGE", "{args:?}");
    }
    assert_eq!(fixture.lines("calls"), Vec::<String>::new());
}

// Installing

#[test]
fn installs_and_opens_an_apk() {
    let fixture = phone_with("", "");
    add_aapt2(&fixture, BADGING);
    let install = ["install", "a.apk", "--open"];
    matches(&fixture, "install.json", &mut fixture.using(&install));
    let file = fixture.path("a.apk");
    let file = file.display();
    assert_eq!(fixture.lines("aapt2"), [format!("dump badging {file}")]);
    let open = "-t 7 shell am start -W -n 'com.example/com.example.A$B'";
    let calls = [format!("-t 7 install -r {file}"), open.into()];
    assert_eq!(fixture.changes(), calls);
    let opened = ["start", "-W", "-n", "com.example/com.example.A$B"];
    assert_eq!(fixture.lines("am"), opened);
    assert_eq!(fixture.lines("incremental"), ["0"]);

    // Without that, nobody reads the APK.
    let reply = fixture.does(&["install", "a.apk"]);
    assert_eq!(reply.data()["open"], Value::Null);
    assert_eq!(fixture.lines("aapt2").len(), 1);
}

#[test]
fn installs_only_a_file_that_can_be_read() {
    let fixture = phone_with("", "");
    fs::create_dir(fixture.path("folder.apk")).unwrap();
    fixture.write("a.zip", "");
    fixture.write("locked.apk", "");
    let closed = fs::Permissions::from_mode(0o000);
    fs::set_permissions(fixture.path("locked.apk"), closed).unwrap();
    // SAFETY: this only asks who runs the tests. Nothing is closed to root.
    let is_root = unsafe { libc::getuid() } == 0;
    for file in ["none.apk", "folder.apk", "a.zip", "locked.apk"] {
        if file == "locked.apk" && is_root {
            continue;
        }
        let reply = fixture.does(&["install", file]);
        let details = &reply.error("APK_INVALID")["details"];
        assert_eq!(details["file"], fixture.path(file).to_str().unwrap());
    }
    assert_eq!(fixture.lines("calls"), Vec::<String>::new());

    for file in ["-r.apk", "B.APK", "Failure [X].apk", "it's & more.apk"] {
        fixture.write(file, "");
        fixture.does(&["install", "--", file]).data();
        let calls = fixture.changes();
        let wanted = format!("-t 7 install -r {}", fixture.path(file).display());
        assert_eq!(calls.last(), Some(&wanted));
    }
}

#[test]
fn an_app_that_cannot_be_opened_is_installed_all_the_same() {
    let opened = |fixture: &Fixture| {
        let reply = fixture.does(&["install", "a.apk", "--open"]);
        let installs = fixture.changes().into_iter();
        assert_eq!(installs.filter(|it| it.contains("install")).count(), 1);
        reply.data()["open"].clone()
    };
    let without = phone_with("", "");
    let open = opened(&without);
    assert_eq!(open["code"], "ANDROID_SDK_TOOL_MISSING");
    assert_eq!(open["opened"], false);

    for (aapt2, code) in [
        ("exit 1", "APK_INVALID"),
        ("echo nonsense", "APK_INVALID"),
        ("echo \"package: name='a;b'\"", "APK_INVALID"),
        ("echo \"package: name='com.example'\"", "APK_NOT_LAUNCHABLE"),
    ] {
        let fixture = phone_with("", "");
        add_aapt2(&fixture, aapt2);
        assert_eq!(opened(&fixture)["code"], code, "{aapt2}");
        assert_eq!(fixture.lines("am"), Vec::<String>::new());
    }

    // Android 13 ends with 0 here.
    let fixture = phone_with("", "am() { echo 'Error: Activity class does not exist.'; }");
    add_aapt2(&fixture, BADGING);
    let install = ["install", "a.apk", "--open"];
    matches(
        &fixture,
        "install-not-opened.json",
        &mut fixture.using(&install),
    );
}

#[test]
fn says_why_a_device_refused_an_app() {
    // adb 37, for Android 7 and newer.
    let refuse = "[ \"$1\" != install ] || { echo 'Performing Streamed Install'
echo \"adb: failed to install $3: Failure [INSTALL_FAILED_VERSION_DOWNGRADE: Downgrade detected]\" >&2
exit 1; }";
    let fixture = phone_with(refuse, "");
    matches(
        &fixture,
        "install-failed.json",
        &mut fixture.using(&["install", "a.apk"]),
    );

    // Android 6 and older end with 0.
    let refuse = "[ \"$1\" != install ] || { echo 'Failure [INSTALL_FAILED_OLDER_SDK]'; exit 0; }";
    let reply = phone_with(refuse, "").does(&["install", "a.apk"]);
    let details = &reply.error("INSTALL_FAILED")["details"];
    assert_eq!(details["reason"], "INSTALL_FAILED_OLDER_SDK");

    // Nothing says what became of it.
    let reply = phone_with("echo 'adb: error: closed' >&2; exit 1", "").does(&["install", "a.apk"]);
    let details = &reply.error("INSTALL_FAILED")["details"];
    assert_eq!(details["reason"], Value::Null);
    assert_eq!(details["outcome"], "unknown");
    assert_eq!(details["adbOutput"], "adb: error: closed");
}

/// Stops the command with SIGTERM once the file is there.
pub fn stopped_at(fixture: &Fixture, args: &[&str], file: &str) -> Reply {
    let child = fixture
        .using(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    fixture.wait_for(file);
    signal(&child, libc::SIGTERM);
    Reply::from(child.wait_with_output().unwrap())
}

const WAIT: &str = "echo here >\"$folder/waiting\"; exec sleep 60";

#[test]
fn says_what_a_canceled_installation_may_have_done() {
    let install = ["install", "a.apk", "--open"];
    // While the APK is read, nothing has changed.
    let fixture = phone_with("", "");
    add_aapt2(&fixture, WAIT);
    let reply = stopped_at(&fixture, &install, "waiting");
    let error = reply.error("CANCELED");
    assert_eq!(error["details"]["outcome"], Value::Null);
    assert_eq!(fixture.changes(), Vec::<String>::new());

    let fixture = phone_with(&format!("[ \"$1\" != install ] || {{ {WAIT}; }}"), "");
    let reply = stopped_at(&fixture, &["install", "a.apk"], "waiting");
    let error = reply.error("CANCELED");
    assert_eq!(error["details"]["outcome"], "unknown");

    // It is installed by now.
    let fixture = phone_with("", &format!("am() {{ {WAIT}; }}"));
    add_aapt2(&fixture, BADGING);
    let reply = stopped_at(&fixture, &install, "waiting");
    let open = &reply.data()["open"];
    assert_eq!(open["code"], "CANCELED");
    assert_eq!(open["opened"], Value::Null);
    let message = "Installed. Canceled. The device may have done it anyway.";
    assert_eq!(open["message"], message);
}

#[test]
fn an_installation_goes_on_without_its_input() {
    let fixture = phone_with("sleep 0.5", "");
    let child = fixture
        .using(&["install", "a.apk"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // This closes it at once.
    Reply::from(child.wait_with_output().unwrap()).data();
}

#[test]
fn a_device_that_goes_away_leaves_the_outcome_open() {
    let args: [&[&str]; 4] = [
        &["install", "a.apk"],
        &["app", "uninstall", "com.a"],
        &["app", "clear", "com.a"],
        &["open-link", "app:x"],
    ];
    for args in args {
        // As versions 37 and 35 say it.
        for words in [
            "adb: no device with transport id '7'",
            "error: device offline",
        ] {
            let fixture = phone_with(&format!("echo \"{words}\" >&2; exit 1"), "");
            let reply = fixture.does(args);
            let details = &reply.error("DEVICE_NOT_READY")["details"];
            assert_eq!(details["outcome"], "unknown", "{args:?}");
            assert_eq!(details["serial"], "PHONE1");
        }
    }
    let fixture = phone_with("exec sleep 60", "");
    let reply = fixture.does(&["install", "a.apk", "--timeout", "1s"]);
    assert_eq!(reply.error("TIMEOUT")["details"]["outcome"], "unknown");
}

/// Only a program can tell that. The words are from Android 16.
#[test]
fn an_app_that_android_did_not_start_was_not_started() {
    for (said, outcome) in [
        ("Error type 3", Value::Null),
        (
            "java.lang.SecurityException: Permission Denial",
            Value::Null,
        ),
        (
            "cmd: Failure calling service activity: Broken pipe (32)",
            json!("unknown"),
        ),
    ] {
        let am = format!("am() {{ echo 'Starting: Intent {{ }}'; echo '{said}'; return 1; }}");
        let reply = phone_with("", &am).does(&["app", "start", "com.a"]);
        let details = &reply.error("APP_ACTION_FAILED")["details"];
        assert_eq!(details["step"], "start");
        assert_eq!(details["outcome"], outcome, "{said}");
    }
}

/// Finding out what to start changes nothing.
#[test]
fn a_connection_that_breaks_before_the_start_leaves_no_doubt() {
    let gone = "[ \"$1 $2\" = \"shell am\" ] || { echo \"error: device offline\" >&2; exit 1; }";
    let reply = phone_with(gone, "").does(&["app", "start", "com.a"]);
    let details = &reply.error("DEVICE_NOT_READY")["details"];
    assert_eq!(details["step"], "start");
    assert_eq!(details["outcome"], Value::Null);
}

/// The connection breaks while the device's shell runs something. adb does not say so.
#[test]
fn a_connection_that_breaks_leaves_the_outcome_open() {
    let clear: &[&str] = &["app", "clear", "com.a"];
    let uninstall = &["app", "uninstall", "com.a"][..];
    let start = &["app", "start", "com.a"][..];
    let link = &["open-link", "app:x"][..];
    let begins = "am() { echo 'Starting: Intent { dat=Error: }'; exit";
    let mut cases = vec![(clear, "kill -9 $$", String::new())];
    // adb ends with 0 for Android 6 and older.
    for status in [255, 0] {
        for (args, device) in [
            (clear, "pm() { exit"),
            (uninstall, "pm() { exit"),
            (uninstall, "pm() { echo Success; exit"),
            (start, "am() { exit"),
            (start, begins),
            (&["app", "stop", "com.a"], "am() { exit"),
            (link, "am() { exit"),
            (link, begins),
        ] {
            cases.push((args, "", format!("{device} {status}; }}")));
        }
    }
    for (args, more, device) in &cases {
        let fixture = phone_with(more, device);
        let reply = fixture.does(args);
        assert_eq!(reply.exit, Some(1), "{args:?} {device}");
        let error = &reply.json["error"];
        let code = if more.starts_with("kill") {
            "ADB_FAILED"
        } else {
            "DEVICE_NOT_READY"
        };
        assert_eq!(error["code"], code, "{args:?} {device}");
        assert_eq!(error["details"]["outcome"], "unknown", "{args:?} {device}");
        let hint = error["hint"].as_str().unwrap();
        assert!(hint.contains("may have been done"), "{hint}");
    }
}

#[test]
fn an_app_is_installed_only_if_the_device_says_so() {
    for said in [
        "exit 0",
        "exit 255",
        "echo 'Performing Push Install'; echo 'a.apk: 1 file pushed'; exit 0",
        "echo 'Error: Could not access the Package Manager. Is the system running?'; exit 0",
        "echo Success; exit 1",
    ] {
        let more = format!("[ \"$1\" != install ] || {{ {said}; }}");
        let reply = phone_with(&more, "").does(&["install", "a.apk", "--open"]);
        let details = &reply.error("INSTALL_FAILED")["details"];
        assert_eq!(details["outcome"], "unknown", "{said}");
        assert_eq!(details["reason"], Value::Null, "{said}");
    }
}

#[test]
fn installs_on_several_devices_at_once() {
    let phones: Vec<String> = (1..=3)
        .map(|number| format!("PHONE{number} device model:M transport_id:{number}"))
        .collect();
    let phones: Vec<_> = phones.iter().map(String::as_str).collect();
    // `$2` was the device. The first waits for both others.
    let fixture = phones_with(&phones, "", "");
    let scenario = fs::read_to_string(fixture.path("scenario")).unwrap();
    let each = "case \"$2 $3\" in
'2 install') echo 'Failure [INSTALL_FAILED_OLDER_SDK]'; echo x >\"$folder/two\"; exit 1;;
'3 install') echo x >\"$folder/three\";;
'1 install') until [ -e \"$folder/two\" ] && [ -e \"$folder/three\" ]; do sleep 0.05; done;;
esac";
    fixture.write(
        "scenario",
        scenario.replacen("\nshift 2\n", &format!("\n{each}\nshift 2\n"), 1),
    );
    let children: Vec<_> = ["PHONE1", "PHONE2", "PHONE3"]
        .iter()
        .map(|serial| {
            let mut command = fixture.using(&["install", "a.apk", "--device", serial]);
            command.stdout(Stdio::piped()).stderr(Stdio::piped());
            command.spawn().unwrap()
        })
        .collect();
    let replies: Vec<_> = children
        .into_iter()
        .map(|child| Reply::from(child.wait_with_output().unwrap()))
        .collect();
    assert_eq!(replies[0].data()["device"]["serial"], "PHONE1");
    let refused = replies[1].error("INSTALL_FAILED");
    assert_eq!(refused["details"]["reason"], "INSTALL_FAILED_OLDER_SDK");
    assert_eq!(replies[2].data()["device"]["serial"], "PHONE3");
}

// What is done with apps

#[test]
fn acts_on_the_app_that_is_named_or_in_front() {
    const LAUNCHER: &str = "am start --user current -f 0x10200000 -a android.intent.action.MAIN \
        -c android.intent.category.LAUNCHER";
    let shell = |command: &str| format!("-t 7 shell {command}");
    for (app, named) in [
        ("com.example", "com.example"),
        ("com.front", "--foreground"),
    ] {
        let stop = shell(&format!("am force-stop '{app}'"));
        let start = shell(&format!("{LAUNCHER} -n '{app}/.A$B'"));
        let clear = shell(&format!("pm clear '{app}'"));
        for (args, calls) in [
            (vec!["start", named], vec![&start]),
            (vec!["stop", named], vec![&stop]),
            (vec!["restart", named], vec![&stop, &start]),
            (vec!["clear", named], vec![&clear]),
            (vec!["clear", named, "--restart"], vec![&clear, &start]),
        ] {
            let fixture = phone_with("", "");
            let reply = fixture.does(&[&["app"], &args[..]].concat());
            assert_eq!(reply.data()["package"], app);
            assert_eq!(fixture.changes().iter().collect::<Vec<_>>(), calls);
        }
    }
    let fixture = phone_with("", "");
    let uninstall = ["app", "uninstall", "com.example"];
    matches(&fixture, "app.json", &mut fixture.using(&uninstall));
    assert_eq!(fixture.changes(), ["-t 7 shell pm uninstall 'com.example'"]);
}

#[test]
fn says_which_app_is_in_front() {
    let fixture = phone_with("", "");
    let reply = fixture.does(&["app", "current"]);
    assert_eq!(reply.data()["package"], "com.front");
    assert_eq!(fixture.changes(), Vec::<String>::new());

    let fixture = phone_with("", "dumpsys() { echo '  mResumedActivity: null'; }");
    for args in [&["app", "current"][..], &["app", "clear", "--foreground"]] {
        fixture.does(args).error("NO_FOREGROUND_APP");
    }
    assert_eq!(fixture.changes(), Vec::<String>::new());
    let gone = "echo \"adb: device 'PHONE1' not found\" >&2; exit 1";
    let error = phone_with(gone, "").does(&["app", "current"]);
    // Nothing was changed, so there is no doubt.
    let details = &error.error("DEVICE_NOT_READY")["details"];
    assert_eq!(details["outcome"], Value::Null);
}

#[test]
fn says_which_step_failed() {
    // The app has no icon.
    let fixture = phone_with("", "cmd() { echo 'No activities found'; }");
    let clear = ["app", "clear", "com.example", "--restart"];
    matches(&fixture, "app-failed.json", &mut fixture.using(&clear));

    for (device, args, step) in [
        ("pm() { echo Failed; }", ["clear", "com.a"], "clear"),
        ("pm() { return 1; }", ["clear", "com.a"], "clear"),
        // Its last words do not matter then.
        (
            "pm() { echo Success; return 255; }",
            ["clear", "com.a"],
            "clear",
        ),
        ("am() { return 1; }", ["restart", "com.a"], "stop"),
    ] {
        let fixture = phone_with("", device);
        let reply = fixture.does(&[&["app"], &args[..]].concat());
        let details = &reply.error("APP_ACTION_FAILED")["details"];
        assert_eq!(details["step"], step, "{device}");
        assert_eq!(details["done"], json!([]), "{device}");
        assert_eq!(fixture.changes().len(), 1);
    }
    let refuse = "pm() { echo 'Failure [DELETE_FAILED_INTERNAL_ERROR]'; }";
    let reply = phone_with("", refuse).does(&["app", "uninstall", "com.a"]);
    let details = &reply.error("APP_ACTION_FAILED")["details"];
    assert_eq!(
        details["adbOutput"],
        "Failure [DELETE_FAILED_INTERNAL_ERROR]"
    );
}

#[test]
fn says_what_was_done_before_a_cancel() {
    let fixture = phone_with("", &format!("am() {{ {WAIT}; }}"));
    let clear = ["app", "clear", "com.a", "--restart"];
    let reply = stopped_at(&fixture, &clear, "waiting");
    let details = &reply.error("CANCELED")["details"];
    assert_eq!(details["done"], json!(["clear"]));
    assert_eq!(details["step"], "start");
    assert_eq!(details["outcome"], "unknown");
}

// Links

#[test]
fn says_when_a_link_opened_nothing() {
    let fixture = phone_with("", "");
    let args = ["open-link", " https://a.example/?x=1&y=2 "];
    matches(&fixture, "open-link.json", &mut fixture.using(&args));
    for (device, fails) in [
        (
            "am() { echo 'Error: Activity not started, unable to resolve Intent'; }",
            true,
        ),
        ("am() { echo 'Error type 3'; }", true),
        ("am() { echo 'java.lang.SecurityException: no' >&2; }", true),
        ("am() { return 1; }", true),
        (
            "am() { echo 'Starting: Intent { }'; echo 'Warning: Activity not started, intent has been delivered'; }",
            false,
        ),
    ] {
        let reply = phone_with("", device).does(&["open-link", "app:x"]);
        if fails {
            reply.error("OPEN_FAILED");
        } else {
            reply.data();
        }
    }
}

#[test]
fn refuses_devices_that_cannot_do_it() {
    let fixture = Fixture::listing(&CONTRACT_DEVICES, CONTRACT_IDENTITIES);
    fixture.write("a.apk", "");
    for args in [
        &["install", "a.apk"][..],
        &["app", "current"],
        &["app", "clear", "com.a"],
        &["app", "uninstall", "com.a"],
        &["open-link", "app:x"],
    ] {
        for (serial, code) in [
            ("PHONE2", "DEVICE_NOT_READY"),
            ("emulator-5560", "UNSUPPORTED_DEVICE"),
        ] {
            let args = [args, &["--device", serial]].concat();
            fixture.does(&args).error(code);
        }
    }
    let calls = fixture.lines("calls");
    let words = ["install", "clear", "start"];
    assert!(
        !calls
            .iter()
            .any(|it| words.iter().any(|word| it.contains(word)))
    );
}
