//! Reading a device's log, and following it through lost connections.

use super::apps::matches;
use super::*;

/// A device that keeps a log as Android does: `log` has the entries, and `index` where each
/// begins after its time. A connection ends once there is a file `cut`.
const ADB: &str = r#"
last() { for it; do :; done; echo "$it"; }
if [ "$1" = devices ]; then
  [ -e "$folder/no-server" ] && { echo 'cannot connect to daemon' >&2; exit 1; }
  echo 'List of devices attached'; cat "$folder/devices"; exit
fi
case "$*" in
*"emu avd "*) cat "$folder/$(last "$@")" 2>/dev/null || { echo KO; exit 1; }; echo OK; exit;;
*"echo api="*) . "$folder/slow"; . "$folder/about"; exit;;
*"list packages -U"*) . "$folder/listing"; cat "$folder/packages"; exit;;
*" shell -T exec logcat -B"*) ;;
*) echo "unexpected: $*" >&2; exit 9;;
esac
echo "$$" >"$folder/pid"; rm -f "$folder/is-streaming"
. "$folder/before"
set -- $(last "$@"); shift 3
ends=; from=; count=
while [ $# -gt 0 ]; do case "$1" in
-d) ends=1; shift;;
-t) ends=1; count=$2; shift 2;;
-T) from=${2%.0}; shift 2;;
*) echo "unknown $1" >&2; exit 9;;
esac; done
start() {
  if [ -n "$count" ]; then tail -n "$count" "$folder/index" | awk '{print $3; exit}'
  # What is as old as that or older is left out, until the first that is newer.
  elif [ -n "$from" ]; then awk -v t="$from" '$1 > t || ($1 == t && $2 > 0) {print $3; exit}' "$folder/index"
  else echo 1; fi
}
at=$(start)
if [ -n "$ends" ]; then [ -z "$at" ] || tail -c "+$at" "$folder/log"; . "$folder/after"; exit; fi
while [ -z "$at" ] && [ -e "$folder/index" ]; do [ -e "$folder/cut" ] && break; sleep 0.05; at=$(start); done
if [ -n "$at" ]; then tail -c "+$at" -f "$folder/log" & tail=$!; fi
echo yes >"$folder/is-streaming"
# Without its folder, the test is over.
while [ -e "$folder/log" ] && [ ! -e "$folder/cut" ]; do sleep 0.02; done
{ kill $tail; wait $tail; } 2>/dev/null; echo yes >"$folder/is-cut"
while [ -e "$folder/cut" ]; do sleep 0.02; done
exit 255
"#;

const NOW: u32 = 1_798_092_187;
const EMULATOR: &str = "emulator-5554 device product:s model:sdk device:emu64a transport_id:3";
const PACKAGES: &str = "package:com.example uid:10234\npackage:com.other uid:10235
package:com.gms uid:10100\npackage:com.gsf uid:10100\npackage:com.work uid:10236,1010236\n";

struct Entry<'a> {
    time: (u32, u32),
    uid: u32,
    level: u8,
    tag: &'a str,
    message: &'a str,
}

const ONE: Entry = Entry {
    time: (NOW, 45_123_999),
    uid: 10_234,
    level: 4,
    tag: "Tag",
    message: "text",
};

fn log(devices: &str) -> Fixture {
    let fixture = Fixture::new(ADB);
    fixture.write("devices", format!("{devices}\n"));
    fixture.write("packages", PACKAGES);
    for name in ["log", "index", "before", "after", "slow", "listing"] {
        fixture.write(name, "");
    }
    fixture.is("36", NOW + 1, "first");
    fixture
}

fn append(path: &Path, bytes: &[u8]) {
    let mut file = OpenOptions::new().append(true).open(path).unwrap();
    file.write_all(bytes).unwrap();
}

impl Fixture {
    fn is(&self, api: &str, clock: u32, boot: &str) {
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
        let clock = format!("$(({clock} + $(date +%s) - {now}))");
        let about = format!("echo \"api={api}\nclock={clock}\nboot={boot}\nserial=HW1\"");
        self.write("about", about);
    }

    fn logs(&self, entry: &Entry) {
        let payload = [
            &[entry.level],
            entry.tag.as_bytes(),
            &[0],
            entry.message.as_bytes(),
            &[0],
        ]
        .concat();
        let start = fs::metadata(self.path("log")).unwrap().len() + 1;
        let (seconds, nanos) = entry.time;
        let mut bytes = (payload.len() as u16).to_le_bytes().to_vec();
        bytes.extend([28, 0]);
        for number in [4711, 4730, seconds, nanos, 0, entry.uid] {
            bytes.extend(u32::to_le_bytes(number));
        }
        bytes.extend(payload);
        // Whoever finds it in the index has to find it in the log.
        append(&self.path("log"), &bytes);
        let line = format!("{seconds} {nanos} {start}\n");
        append(&self.path("index"), line.as_bytes());
    }

    /// Entries whose text is a number, each a millisecond after the one before.
    fn counts(&self, numbers: std::ops::Range<u32>) {
        for number in numbers {
            self.logs(&Entry {
                time: (NOW + number / 1000, number % 1000 * 1_000_000),
                message: &number.to_string(),
                ..ONE
            });
        }
    }

    fn logcat(&self, args: &[&str]) -> Reply {
        self.run(&[&["logcat"], args].concat())
    }

    fn clear(&self) {
        self.write("log", "");
        self.write("index", "");
    }
}

fn texts(entries: &Value) -> Vec<&str> {
    let entries = entries.as_array().unwrap();
    entries
        .iter()
        .map(|it| it["message"].as_str().unwrap())
        .collect()
}

// The past

#[test]
fn shows_the_newest_entries() {
    let fixture = log(PHONE);
    fixture.counts(0..5);
    for (lines, has_older, expected) in [
        ("3", true, &["2", "3", "4"][..]),
        ("5", false, &["0", "1", "2", "3", "4"]),
        ("50000", false, &["0", "1", "2", "3", "4"]),
    ] {
        let reply = fixture.logcat(&["--lines", lines]);
        assert_eq!(texts(&reply.data()["entries"]), expected);
        assert_eq!(reply.data()["hasOlder"], has_older, "{lines}");
    }
    let last = fixture.lines("calls").pop().unwrap();
    assert_eq!(last, "-t 7 shell -T exec logcat -B -t 50001");

    let empty = log(PHONE).logcat(&[]);
    assert_eq!(empty.data()["entries"], json!([]));
    assert_eq!(empty.data()["hasOlder"], false);
}

#[test]
fn a_log_matches_the_contract() {
    let fixture = log(PHONE);
    fixture.logs(&Entry {
        level: 6,
        tag: "AndroidRuntime",
        message: "FATAL EXCEPTION: main\nProcess: com.example, PID: 4711\n",
        ..ONE
    });
    fixture.logs(&Entry {
        uid: 10_100,
        level: 7,
        tag: "a: b",
        message: "red \u{1b}[31m",
        ..ONE
    });
    matches(&fixture, "logcat.json", &mut fixture.command(&["logcat"]));
    let reply = "echo 'read: unexpected EOF!' >&2; exit 1";
    fixture.write("before", reply);
    let mut command = fixture.command(&["logcat"]);
    matches(&fixture, "logcat-failed.json", &mut command);
}

#[test]
fn finds_entries_by_app_level_and_time() {
    let fixture = log(PHONE);
    for (seconds, uid, level, message) in [
        (0, 10_234, 6, "old"),
        (50, 10_234, 3, "debug"),
        (50, 10_235, 6, "other"),
        (51, 10_234, 7, "fatal"),
        // Written a little later than it happened.
        (49, 10_234, 5, "late"),
        (52, 1_010_236, 4, "work"),
        (52, 10_100, 4, "shared"),
        (52, 0, 4, "root"),
    ] {
        fixture.logs(&Entry {
            time: (NOW + seconds, 0),
            uid,
            level,
            message,
            ..ONE
        });
    }
    // It must not run on here.
    let about = format!("echo 'api=36\nclock={}'", NOW + 60);
    fixture.write("about", about);
    for (args, expected) in [
        (
            &["--package", "com.example"][..],
            &["old", "debug", "fatal", "late"][..],
        ),
        (&["--package", "com.example", "--lines", "1"], &["late"]),
        (&["--package", "com.work"], &["work"]),
        (&["--package", "com.gsf"], &["shared"]),
        (&["--level", "E"], &["old", "other", "fatal"]),
        (&["--level", "f"], &["fatal"]),
        (
            &["--package", "com.example", "--level", "w"],
            &["old", "fatal", "late"],
        ),
        (
            &["--since", "10s"],
            &["debug", "other", "fatal", "work", "shared", "root"],
        ),
        (
            &["--since", "2026-12-24T06:03:58Z", "--level", "i"],
            &["fatal", "work", "shared", "root"],
        ),
        (&["--since", "2026-12-24T06:03:59.000001Z"], &[]),
        (&["--since", "168h", "--level", "f"], &["fatal"]),
        (
            &["--since", "1970-01-01T00:00:01Z", "--level", "f"],
            &["fatal"],
        ),
    ] {
        let reply = fixture.logcat(args);
        assert_eq!(texts(&reply.data()["entries"]), expected, "{args:?}");
        let has_older = args.contains(&"1");
        assert_eq!(reply.data()["hasOlder"], has_older, "{args:?}");
    }
    let reply = fixture.logcat(&["--since", "10s"]);
    let names = reply.data()["entries"].as_array().unwrap().iter();
    let names: Vec<_> = names.map(|it| it["package"].clone()).collect();
    let none = Value::Null;
    let expected = json!([
        "com.example",
        "com.other",
        "com.example",
        "com.work",
        none,
        none
    ]);
    assert_eq!(json!(names), expected);
}

#[test]
fn finds_a_quiet_app_in_a_busy_log() {
    let fixture = log(PHONE);
    let mut bytes = Vec::new();
    for number in 0..20_000 {
        let uid = if number % 100 == 0 { 10_234 } else { 10_235 };
        let text = number.to_string();
        bytes.extend((text.len() as u16 + 4).to_le_bytes());
        bytes.extend([28, 0]);
        for number in [1, 1, NOW, number, 0, uid] {
            bytes.extend(u32::to_le_bytes(number));
        }
        bytes.extend(b"\x04T\0");
        bytes.extend(text.bytes());
        bytes.push(0);
    }
    fixture.write("log", bytes);
    fixture.write("index", format!("{NOW} 0 1\n"));
    let reply = fixture.logcat(&["--package", "com.example", "--lines", "150"]);
    let data = reply.data();
    let expected: Vec<_> = (50..200).map(|it| (it * 100).to_string()).collect();
    assert_eq!(texts(&data["entries"]), expected);
    assert_eq!(data["hasOlder"], true);
}

#[test]
fn refuses_what_it_cannot_read() {
    let fixture = log(PHONE);
    fixture.counts(0..1);
    let reply = fixture.logcat(&["--package", "com.none"]);
    let error = reply.error("APP_NOT_INSTALLED");
    assert_eq!(error["details"]["package"], "com.none");
    fixture.write("packages", "");
    fixture
        .logcat(&["--package", "com.example"])
        .error("ADB_FAILED");
    let reply = fixture.logcat(&[]);
    assert_eq!(reply.data()["entries"][0]["package"], Value::Null);
    fixture.is("25", NOW, "first");
    let reply = fixture.logcat(&["--package", "com.example"]);
    reply.error("UNSUPPORTED_DEVICE");
    assert_eq!(texts(&fixture.logcat(&[]).data()["entries"]), ["0"]);
    fixture.is("23", NOW, "first");
    for args in [&[][..], &["--follow"]] {
        fixture.logcat(args).error("UNSUPPORTED_DEVICE");
    }
    let unit = "emulator-5584 device product:x model:droidsim device:droidsim transport_id:5";
    let droidsim = log(unit);
    droidsim.logcat(&[]).error("UNSUPPORTED_DEVICE");
    assert_eq!(droidsim.lines("calls"), ["devices -l"]);
}

#[test]
fn refuses_wrong_options_before_it_asks_a_device() {
    let fixture = log(PHONE);
    for args in [
        &["--lines", "0"][..],
        &["--lines", "50001"],
        &["--lines", "-1"],
        &["--package", "a;reboot"],
        &["--level", "x"],
        &["--level", "s"],
        &["--since", "yesterday"],
        &["--since", "5"],
        &["--since", "2026-02-30T00:00:00Z"],
        &["--for", "2h"],
        &["--for", "0s"],
        &["com.example"],
    ] {
        let reply = fixture.logcat(args);
        assert_eq!(reply.exit, Some(2), "{args:?}");
        assert_eq!(reply.json["error"]["code"], "USAGE", "{args:?}");
    }
    assert_eq!(fixture.lines("calls"), Vec::<String>::new());
}

#[test]
fn a_broken_log_is_an_error_without_its_text() {
    for (before, after, code) in [
        ("echo 'secret, not a log'; exit 0", "", "LOGCAT_FAILED"),
        ("", "printf '\\11\\0\\34\\0secret'", "LOGCAT_FAILED"),
        ("", "echo '--------- secret'", "LOGCAT_FAILED"),
        ("", "exit 1", "LOGCAT_FAILED"),
        ("", "exit 255", "DEVICE_NOT_READY"),
    ] {
        let fixture = log(PHONE);
        fixture.logs(&Entry {
            message: "secret",
            ..ONE
        });
        fixture.write("before", before);
        fixture.write("after", after);
        let reply = fixture.logcat(&[]);
        let error = reply.error(code).to_string();
        assert!(!error.contains("secret"), "{error}");
    }
}

// Following

struct Following {
    fixture: Fixture,
    child: Child,
    lines: Receiver<String>,
    raw: String,
    seen: Vec<Value>,
}

impl Following {
    fn new(fixture: Fixture, args: &[&str]) -> Self {
        let mut child = fixture
            .command(&[&["logcat"], args].concat())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (sender, lines) = channel();
        let output = BufReader::new(child.stdout.take().unwrap());
        std::thread::spawn(move || {
            for line in output.lines() {
                if sender.send(line.unwrap()).is_err() {
                    break;
                }
            }
        });
        Self {
            fixture,
            child,
            lines,
            raw: String::new(),
            seen: Vec::new(),
        }
    }

    /// Follows from the start of a log with the entries 0 to 9.
    fn ten(devices: &str) -> Self {
        let fixture = log(devices);
        fixture.counts(0..10);
        let mut it = Self::new(fixture, &["--follow"]);
        it.until("9");
        it
    }

    fn next(&mut self) -> Value {
        let line = self.lines.recv_timeout(LONG);
        let line = line.unwrap_or_else(|_| panic!("nothing after {:#?}", self.short()));
        self.add(&line)
    }

    fn add(&mut self, line: &str) -> Value {
        self.raw += &format!("{line}\n");
        let line: Value = serde_json::from_str(line).unwrap();
        self.seen.push(line.clone());
        line
    }

    /// Waits for an entry with this text.
    #[track_caller]
    fn until(&mut self, text: &str) {
        while !texts_of(&self.next()).contains(&text.to_owned()) {}
    }

    #[track_caller]
    fn until_event(&mut self, name: &str) -> Value {
        loop {
            let line = self.next();
            if line["event"] == name {
                return line;
            }
        }
    }

    /// What it told: the texts of entries, and in brackets the names of all else.
    fn short(&self) -> Vec<String> {
        let mut short = Vec::new();
        for line in &self.seen {
            match line["event"].as_str() {
                Some("entries") => short.extend(texts_of(line)),
                Some("gap") => {
                    short.push(format!("[{}]", line["data"]["reason"].as_str().unwrap()))
                }
                Some(name) => short.push(format!("[{name}]")),
                None => short.push(format!("[ok {}]", line["ok"])),
            }
        }
        short
    }

    /// Breaks the connection, and lets this happen before anybody can notice.
    fn cut(&self, meanwhile: impl FnOnce(&Fixture)) {
        self.fixture.wait_for("is-streaming");
        self.fixture.write("cut", "");
        self.fixture.wait_for("is-cut");
        fs::remove_file(self.fixture.path("is-cut")).unwrap();
        meanwhile(&self.fixture);
        fs::remove_file(self.fixture.path("cut")).unwrap();
    }

    /// Reads to the end. Nothing that it started may be left.
    fn end(mut self) -> (Option<i32>, Self) {
        while let Ok(line) = self.lines.recv_timeout(LONG) {
            self.add(&line);
        }
        let status = self.child.wait().unwrap();
        assert!(is_gone(&self.fixture.wait_for("pid")));
        (status.code(), self)
    }

    fn stop(mut self) -> Self {
        drop(self.child.stdin.take());
        let (exit, it) = self.end();
        assert_eq!(exit, Some(0));
        assert_eq!(it.seen.last().unwrap()["data"]["ended"], "requested");
        it
    }
}

impl Drop for Following {
    fn drop(&mut self) {
        // Killed at once, it would leave behind what it has started.
        drop(self.child.stdin.take());
        if !(0..500).any(|_| {
            std::thread::sleep(Duration::from_millis(10));
            self.child.try_wait().is_ok_and(|it| it.is_some())
        }) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn texts_of(line: &Value) -> Vec<String> {
    match line["event"] == "entries" {
        true => texts(&line["data"]["entries"])
            .into_iter()
            .map(str::to_owned)
            .collect(),
        false => Vec::new(),
    }
}

/// The numbers in the range as text, with these after them.
fn numbers(range: std::ops::Range<u32>, more: &[&str]) -> Vec<String> {
    let more = more.iter().map(|it| (*it).to_owned());
    range.map(|it| it.to_string()).chain(more).collect()
}

fn all(parts: &[Vec<String>]) -> Vec<String> {
    parts.concat()
}

#[test]
fn goes_on_after_the_past() {
    let mut it = Following::ten(PHONE);
    it.fixture.counts(10..13);
    it.until("12");
    let it = it.stop();
    let expected = all(&[
        numbers(0..0, &["[connected]"]),
        numbers(0..13, &["[ok true]"]),
    ]);
    assert_eq!(it.short(), expected);
}

#[test]
fn begins_where_it_is_told() {
    for (args, first) in [
        (&["--lines", "0"][..], 5),
        (&["--lines", "2"], 3),
        (&["--since", "2026-12-24T06:03:07.004Z"], 4),
    ] {
        let fixture = log(PHONE);
        fixture.counts(0..5);
        let mut it = Following::new(fixture, &[args, &["--follow"]].concat());
        it.until_event("connected");
        // From here on, everything is new.
        it.fixture.counts(5..6);
        it.until("5");
        let expected = all(&[
            numbers(0..0, &["[connected]"]),
            numbers(first..6, &["[ok true]"]),
        ]);
        assert_eq!(it.stop().short(), expected, "{args:?}");
    }
}

#[test]
fn follows_an_empty_log() {
    let mut it = Following::new(log(PHONE), &["--follow"]);
    it.until_event("connected");
    it.fixture.counts(0..1);
    it.until("0");
    assert_eq!(it.stop().short(), ["[connected]", "0", "[ok true]"]);
}

#[test]
fn a_lost_connection_costs_nothing_and_repeats_nothing() {
    let mut it = Following::ten(PHONE);
    for round in 0..3 {
        let next = 10 + round * 5;
        it.cut(|it| it.counts(next..next + 3));
        let error = it.until_event("disconnected")["error"].clone();
        assert_eq!(error["code"], "DEVICE_NOT_READY");
        it.until(&(next + 2).to_string());
        it.fixture.counts(next + 3..next + 5);
        it.until(&(next + 4).to_string());
    }
    let it = it.stop();
    let (parts, entries): (Vec<_>, Vec<_>) =
        it.short().into_iter().partition(|it| it.starts_with('['));
    assert_eq!(entries, numbers(0..25, &[]));
    let mut expected = vec!["[connected]"];
    expected.extend(["[disconnected]", "[connected]"].repeat(3));
    expected.push("[ok true]");
    assert_eq!(parts, expected);
}

#[test]
fn goes_on_after_an_entry_that_did_not_match() {
    let fixture = log(PHONE);
    fixture.counts(0..2);
    let mut it = Following::new(fixture, &["--follow", "--package", "com.example"]);
    it.until("1");
    let other = |message| Entry {
        time: (NOW, 5_000_000),
        uid: 10_235,
        message,
        ..ONE
    };
    it.fixture.logs(&other("other"));
    // Two at the same time, and one that is older than the last.
    it.fixture.logs(&Entry {
        uid: 10_234,
        ..other("a")
    });
    it.until("a");
    it.fixture.logs(&other("other"));
    std::thread::sleep(Duration::from_millis(300));
    it.cut(|it| {
        it.logs(&Entry {
            uid: 10_234,
            ..other("b")
        });
        it.logs(&Entry {
            time: (NOW, 0),
            message: "c",
            ..ONE
        });
    });
    it.until("c");
    let connected = &it.seen[0]["data"];
    assert_eq!(connected["packageInstalled"], true);
    let expected = [
        "[connected]",
        "0",
        "1",
        "a",
        "[disconnected]",
        "[connected]",
        "b",
        "c",
    ];
    assert_eq!(it.short(), expected);
}

#[test]
fn says_what_is_missing() {
    // Somebody cleared the log.
    let mut it = Following::ten(PHONE);
    it.cut(|it| {
        it.clear();
        it.counts(20..22);
    });
    it.until("21");
    let start = all(&[
        numbers(0..0, &["[connected]"]),
        numbers(0..10, &["[disconnected]", "[connected]"]),
    ]);
    let expected = all(&[start.clone(), numbers(0..0, &["[notInLog]", "20", "21"])]);
    assert_eq!(it.short(), expected);

    // The phone was restarted, which has times as before.
    let mut it = Following::ten(PHONE);
    it.cut(|it| {
        it.is("36", NOW + 1, "second");
        it.clear();
        it.counts(5..7);
    });
    it.until("6");
    let expected = all(&[start.clone(), numbers(0..0, &["[restarted]", "5", "6"])]);
    assert_eq!(it.short(), expected);
}

#[test]
fn a_clock_that_goes_back_hides_nothing() {
    let old = |message| Entry {
        time: (NOW - 5000, 0),
        message,
        ..ONE
    };
    let mut it = Following::ten(PHONE);
    it.cut(|it| {
        it.is("36", NOW - 5000, "first");
        it.logs(&old("a"));
    });
    it.until("a");
    // And while it is connected.
    it.fixture.logs(&Entry {
        time: (NOW - 9000, 0),
        ..old("b")
    });
    it.until("b");
    let start = all(&[
        numbers(0..0, &["[connected]"]),
        numbers(0..10, &["[disconnected]", "[connected]"]),
    ]);
    let expected = all(&[start.clone(), numbers(0..0, &["a", "b"])]);
    assert_eq!(it.short(), expected);

    let mut it = Following::ten(PHONE);
    it.cut(|it| {
        it.is("36", NOW - 5000, "first");
        it.clear();
        it.logs(&old("a"));
    });
    it.until("a");
    let expected = all(&[start, numbers(0..0, &["[clockChanged]", "a"])]);
    assert_eq!(it.short(), expected);
}

#[test]
fn finds_the_same_device_again() {
    let mut it = Following::ten(PHONE);
    // It is away for a while, and so is the adb server. Then it has another connection.
    it.fixture.write("no-server", "");
    it.cut(|_| {});
    it.until_event("disconnected");
    it.fixture
        .write("devices", "PHONE1 offline transport_id:8\n");
    fs::remove_file(it.fixture.path("no-server")).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    it.fixture.write(
        "devices",
        "PHONE2 device transport_id:8\nPHONE1 device transport_id:9\n",
    );
    it.until_event("connected");
    it.fixture.counts(10..11);
    it.until("10");
    let calls = it.fixture.lines("calls");
    assert!(
        calls
            .last()
            .unwrap()
            .starts_with("-t 9 shell -T exec logcat")
    );

    let fixture = log(EMULATOR);
    fixture.write("name", "Pixel\n");
    fixture.write("path", "/avds/Pixel.avd\n");
    let mut it = Following::new(fixture, &["--follow"]);
    it.until_event("connected");
    it.fixture.write(
        "devices",
        format!("{}4\n", EMULATOR.strip_suffix('3').unwrap()),
    );
    it.cut(|_| {});
    it.until_event("connected");
}

#[test]
fn stops_at_another_device() {
    let it = Following::ten(PHONE);
    it.fixture
        .write("devices", "PHONE1 device transport_id:8\n");
    it.fixture
        .write("about", "echo 'api=36\nclock=1\nboot=x\nserial=HW2'");
    it.cut(|_| {});
    let (exit, it) = it.end();
    let last = it.seen.last().unwrap();
    assert_eq!(
        (exit, &last["error"]["code"]),
        (Some(1), &json!("DEVICE_REPLACED"))
    );
    assert!(last["error"]["hint"].is_string());
    let reads = it.fixture.lines("calls");
    assert!(
        !reads
            .iter()
            .any(|it| it.contains("-t 8 shell -T exec logcat"))
    );

    let fixture = log(EMULATOR);
    fixture.write("name", "Pixel\n");
    fixture.write("path", "/avds/Pixel.avd\n");
    let mut it = Following::new(fixture, &["--follow"]);
    it.until_event("connected");
    it.fixture.write("path", "/avds/Other.avd\n");
    it.cut(|_| {});
    let (_, it) = it.end();
    assert_eq!(it.seen.last().unwrap()["error"]["code"], "DEVICE_REPLACED");
}

#[test]
fn waits_longer_after_each_bad_connection() {
    let fixture = log(PHONE);
    fixture.counts(0..1);
    let mut it = Following::new(fixture, &["--follow"]);
    it.until("0");
    // Each connection brings something before it breaks.
    let before = "case \"$*\" in *' -d'*|*' -t '*) ;; *) cat \"$folder/log\"; exit 255;; esac";
    it.fixture.write("before", before);
    it.cut(|_| {});
    let start = Instant::now();
    for _ in 0..4 {
        it.until_event("disconnected");
    }
    // At once, then after 1 and 2 seconds.
    let time = start.elapsed();
    assert!(time >= Duration::from_secs(3), "{time:?}");
}

#[test]
fn learns_of_an_app_that_is_installed_meanwhile() {
    let fixture = log(PHONE);
    let mut it = Following::new(fixture, &["--follow", "--package", "com.new"]);
    let connected = it.until_event("connected");
    assert_eq!(connected["data"]["packageInstalled"], false);
    it.fixture
        .write("packages", format!("{PACKAGES}package:com.new uid:10300\n"));
    it.fixture.logs(&Entry {
        message: "root",
        uid: 0,
        ..ONE
    });
    it.fixture.logs(&Entry {
        message: "new",
        uid: 10_300,
        ..ONE
    });
    it.until("new");
    assert_eq!(it.short(), ["[connected]", "new"]);
    let entry = &it.seen.last().unwrap()["data"]["entries"][0];
    assert_eq!(entry["package"], "com.new");
    // One that nobody knows is asked for once.
    let asked = |it: &Following| {
        let calls = it.fixture.lines("calls");
        calls
            .iter()
            .filter(|it| it.contains("list packages"))
            .count()
    };
    let before = asked(&it);
    for _ in 0..3 {
        it.fixture.logs(&Entry { uid: 10_999, ..ONE });
        std::thread::sleep(Duration::from_millis(100));
    }
    it.fixture.logs(&Entry {
        message: "end",
        uid: 10_300,
        ..ONE
    });
    it.until("end");
    assert_eq!(asked(&it), before + 1);
}

#[test]
fn ends_by_itself_after_a_time() {
    let fixture = log(PHONE);
    fixture.counts(0..1);
    let start = Instant::now();
    let (exit, it) = Following::new(fixture, &["--for", "2s"]).end();
    assert_eq!(
        (exit, it.short()),
        (
            Some(0),
            all(&[numbers(0..0, &["[connected]", "0", "[ok true]"])])
        )
    );
    assert_eq!(it.seen.last().unwrap()["data"]["ended"], "timeLimit");
    assert!(start.elapsed() >= Duration::from_secs(2));

    // Also while the device is away.
    let mut it = Following::new(log(PHONE), &["--for", "2s"]);
    it.until_event("connected");
    it.fixture.write("devices", "");
    it.cut(|_| {});
    let (exit, it) = it.end();
    assert_eq!(exit, Some(0));
    assert_eq!(it.short(), ["[connected]", "[disconnected]", "[ok true]"]);
}

#[test]
fn ends_when_it_is_asked_to_wherever_it_is() {
    // Before it knows the device.
    let fixture = log(PHONE);
    fixture.write("slow", "echo $$ >\"$folder/pid\"; exec sleep 60");
    let it = Following::new(fixture, &["--follow"]);
    it.fixture.wait_for("pid");
    signal(&it.child, libc::SIGTERM);
    let (exit, it) = it.end();
    assert_eq!(
        (exit, it.short()),
        (Some(1), numbers(0..0, &["[ok false]"]))
    );
    assert_eq!(it.seen[0]["error"]["code"], "CANCELED");

    // While it reads the past.
    let fixture = log(PHONE);
    fixture.counts(0..1);
    let script =
        "case \"$*\" in *' -t 1') ;; *) echo yes >\"$folder/reading\"; exec sleep 60;; esac";
    fixture.write("before", script);
    let mut it = Following::new(fixture, &["--follow"]);
    it.until_event("connected");
    it.fixture.wait_for("reading");
    signal(&it.child, libc::SIGINT);
    let (exit, it) = it.end();
    assert_eq!(
        (exit, it.short()),
        (Some(0), numbers(0..0, &["[connected]", "[ok true]"]))
    );

    // While the device is away.
    let mut it = Following::ten(PHONE);
    it.fixture.write("devices", "");
    it.cut(|_| {});
    it.until_event("disconnected");
    it.stop();

    // While it looks for the last entry.
    let mut it = Following::ten(PHONE);
    it.cut(|it| {
        it.clear();
        it.counts(20..21);
    });
    it.until_event("connected");
    std::thread::sleep(Duration::from_millis(500));
    it.stop();
}

#[test]
fn an_error_at_the_start_is_final() {
    let fixture = log(PHONE);
    fixture.write("before", "echo 'no such thing' >&2; exit 1");
    let (exit, it) = Following::new(fixture, &["--follow"]).end();
    assert_eq!(
        (exit, it.short()),
        (Some(1), numbers(0..0, &["[ok false]"]))
    );
    let error = &it.seen[0]["error"];
    assert_eq!(error["code"], "LOGCAT_FAILED");
    assert_eq!(error["details"]["adbOutput"], "no such thing");
}

#[test]
fn counts_what_a_slow_reader_misses() {
    const COUNT: usize = 60_000;
    let fixture = log(PHONE);
    let text = "x".repeat(1000);
    let mut bytes = Vec::new();
    for number in 0..COUNT as u32 {
        let text = format!("{number:05}{text}");
        bytes.extend((text.len() as u16 + 4).to_le_bytes());
        bytes.extend([28, 0]);
        for number in [1, 1, NOW + 1, number, 0, 10_234] {
            bytes.extend(u32::to_le_bytes(number));
        }
        bytes.extend(b"\x04T\0");
        bytes.extend(text.bytes());
        bytes.push(0);
    }
    fixture.write("flood", bytes);
    // The device can send all of it, whoever reads here.
    let flood = "case \"$*\" in *' -t '*) ;; *) cat \"$folder/flood\"; echo yes >\"$folder/sent\"; exec sleep 60;; esac";
    fixture.write("before", flood);
    let mut child = fixture
        .command(&["logcat", "--follow"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    fixture.wait_for("sent");
    // Longer than any other command waits for its reader.
    std::thread::sleep(Duration::from_secs(12));
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let (mut last, mut arrived, mut missing) = (None, 0, 0);
    while last != Some(COUNT - 1) {
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        let line: Value = serde_json::from_str(&line).unwrap();
        if line["event"] == "gap" {
            assert_eq!(line["data"]["reason"], "slowReader");
            missing += line["data"]["count"].as_u64().unwrap() as usize;
            last = Some(arrived + missing - 1);
        }
        for text in texts_of(&line) {
            let number: usize = text[..5].parse().unwrap();
            assert_eq!(number, last.map_or(0, |last| last + 1));
            last = Some(number);
            arrived += 1;
        }
    }
    assert!(missing > 0);
    assert_eq!(arrived + missing, COUNT);
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
}

#[test]
fn ends_after_its_time_even_if_nobody_reads() {
    let fixture = log(PHONE);
    let text = "x".repeat(1000);
    for _ in 0..200 {
        fixture.logs(&Entry {
            message: &text,
            ..ONE
        });
    }
    let (reader, writer) = std::io::pipe().unwrap();
    let mut child = fixture
        .command(&["logcat", "--for", "1s"])
        .stdin(Stdio::piped())
        .stdout(writer)
        .spawn()
        .unwrap();
    let began = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if began.elapsed() > LONG {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("it still runs");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(status.code(), Some(1));
    drop(reader);
}

#[test]
fn ends_if_nobody_reads() {
    let fixture = log(PHONE);
    fixture.counts(0..1);
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let output = fixture
        .command(&["logcat", "--follow"])
        .stdout(writer)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stderr, b"");
}

#[test]
fn a_followed_log_matches_the_contract() {
    let mut it = Following::new(log(PHONE), &["--follow", "--package", "com.example"]);
    it.until_event("connected");
    it.fixture.counts(0..1);
    it.until("0");
    it.cut(|it| {
        it.clear();
        it.counts(2..3);
    });
    it.until("2");
    let it = it.stop();
    matches_contract(&it.fixture, "logcat-follow.jsonl", &it.raw);
}

#[test]
fn nothing_after_connected_is_taken_for_the_past() {
    for args in [
        &["--lines", "0"][..],
        &["--lines", "1", "--package", "com.example"],
    ] {
        let fixture = log(PHONE);
        fixture.counts(0..5);
        // Reading the past takes a while.
        fixture.write("before", "case \"$*\" in *' -d'*|*' -t 2') sleep 1;; esac");
        let mut it = Following::new(fixture, &[args, &["--follow"]].concat());
        it.until_event("connected");
        it.fixture.counts(5..7);
        it.until("6");
        let past: &[&str] = if args.len() > 2 {
            &["[connected]", "4"]
        } else {
            &["[connected]"]
        };
        let expected = all(&[numbers(0..0, past), numbers(5..7, &["[ok true]"])]);
        assert_eq!(it.stop().short(), expected, "{args:?}");
    }
}

#[test]
fn a_quiet_device_has_nothing_new() {
    let fixture = log(PHONE);
    fixture.counts(0..5);
    fixture.is("36", NOW + 60, "first");
    let args = ["--for", "2s", "--since", "10s"];
    let (exit, it) = Following::new(fixture, &args).end();
    assert_eq!(
        (exit, it.short()),
        (Some(0), numbers(0..0, &["[connected]", "[ok true]"]))
    );
}

#[test]
fn a_long_past_does_not_look_like_a_changed_clock() {
    let fixture = log(PHONE);
    fixture.counts(0..5);
    // It was asked long before the last entry.
    fixture.is("36", NOW - 60, "first");
    let mut it = Following::new(fixture, &["--follow", "--lines", "1"]);
    it.until("4");
    it.fixture.counts(5..6);
    it.until("5");
    let calls = it.fixture.lines("calls");
    assert!(calls.last().unwrap().ends_with(" -T 1798092185.0"));
    assert_eq!(it.stop().short(), ["[connected]", "4", "5", "[ok true]"]);
}

#[test]
fn learns_the_names_of_apps_once_android_is_up() {
    let mut it = Following::ten(PHONE);
    it.cut(|it| {
        it.is("36", NOW + 1, "second");
        it.write("packages", "");
        it.clear();
        it.counts(10..11);
    });
    it.until("10");
    let name = |it: &Following| {
        let entries = &it.seen.last().unwrap()["data"]["entries"];
        entries[0]["package"].clone()
    };
    assert_eq!(name(&it), Value::Null);
    it.fixture.write("packages", PACKAGES);
    std::thread::sleep(Duration::from_millis(3100));
    it.fixture.counts(11..12);
    it.until("11");
    assert_eq!(name(&it), "com.example");
}

#[test]
fn repeats_nothing_that_another_part_of_the_log_still_has() {
    let start = numbers(0..10, &["[disconnected]", "[connected]"]);
    let mut it = Following::ten(PHONE);
    it.cut(|it| {
        it.clear();
        it.counts(8..9);
        it.counts(20..21);
    });
    it.until("20");
    let expected = [&start[..], &numbers(0..0, &["[notInLog]", "20"])].concat();
    assert_eq!(it.short()[1..], expected);

    let mut it = Following::ten(PHONE);
    it.cut(|it| {
        it.is("36", NOW - 5000, "first");
        it.clear();
        it.counts(8..9);
        it.logs(&Entry {
            time: (NOW - 5000, 0),
            message: "new",
            ..ONE
        });
    });
    it.until("new");
    let expected = [&start[..], &numbers(0..0, &["[clockChanged]", "new"])].concat();
    assert_eq!(it.short()[1..], expected);
}

#[test]
fn tells_what_it_holds_when_the_time_is_over() {
    let fixture = log(PHONE);
    fixture.counts(0..1);
    let mut it = Following::new(fixture, &["--for", "3s"]);
    it.until("0");
    it.cut(|it| {
        it.clear();
        it.counts(20..21);
    });
    let (exit, it) = it.end();
    let expected = [
        "[connected]",
        "0",
        "[disconnected]",
        "[connected]",
        "[notInLog]",
        "20",
        "[ok true]",
    ];
    assert_eq!((exit, it.short()), (Some(0), numbers(0..0, &expected)));
}

#[test]
fn a_busy_device_pushes_nothing_out_of_the_past() {
    let fixture = log(PHONE);
    fixture.counts(0..5);
    let script = "case \"$*\" in *' -t 1') ;; *' -t '*|*' -d'*) echo yes >\"$folder/reading\"; sleep 1;; esac";
    fixture.write("before", script);
    let mut it = Following::new(fixture, &["--follow", "--lines", "3"]);
    it.until_event("connected");
    it.fixture.wait_for("reading");
    it.fixture.counts(5..12);
    it.until("11");
    let expected = all(&[
        numbers(0..0, &["[connected]"]),
        numbers(2..12, &["[ok true]"]),
    ]);
    assert_eq!(it.stop().short(), expected);
}

#[test]
fn keeps_to_its_phone_if_another_has_the_same_serial() {
    let other = PHONE.replace("transport_id:7", "transport_id:8");
    let both = format!("{other}\n{PHONE}");
    let fixture = log(&both);
    fixture.counts(0..5);
    let args = ["--device", "PHONE1", "--transport-id", "7", "--follow"];
    let mut it = Following::new(fixture, &args);
    it.until("4");
    it.cut(|it| it.counts(5..6));
    it.until("5");
    let calls = it.fixture.lines("calls");
    assert!(!calls.iter().any(|it| it.starts_with("-t 8")), "{calls:?}");

    // Its serial does not tell which one is left.
    it.cut(|it| it.write("devices", format!("{other}\n")));
    let (exit, it) = it.end();
    assert_eq!(exit, Some(1));
    assert_eq!(it.seen.last().unwrap()["error"]["code"], "DEVICE_REPLACED");
}

#[test]
fn reads_all_again_after_the_clock_was_set_back() {
    let fixture = log(PHONE);
    fixture.is("36", NOW + 1000, "first");
    fixture.counts(0..5);
    let mut it = Following::new(fixture, &["--follow"]);
    it.until("4");
    // By now it is later than the last entry again.
    it.cut(|it| {
        it.is("36", NOW + 500, "first");
        it.logs(&Entry {
            time: (NOW - 5000, 0),
            message: "back",
            ..ONE
        });
    });
    it.until("back");
    let calls = it.fixture.lines("calls");
    let last = calls.iter().rfind(|it| it.contains("logcat -B")).unwrap();
    assert!(!last.contains(" -T 1"), "{last}");
    let expected = all(&[
        numbers(0..0, &["[connected]"]),
        numbers(
            0..5,
            &["[disconnected]", "[connected]", "back", "[ok true]"],
        ),
    ]);
    assert_eq!(it.stop().short(), expected);
}

#[test]
fn a_slow_answer_is_no_changed_clock() {
    let fixture = log(PHONE);
    fixture.counts(0..5);
    fixture.write("slow", "sleep 6");
    let mut it = Following::new(fixture, &["--follow"]);
    it.until("4");
    it.cut(|it| {
        it.write("slow", "");
        it.clear();
        it.counts(3..4);
        it.counts(20..21);
    });
    it.until("20");
    let start = numbers(0..5, &["[disconnected]", "[connected]", "[notInLog]", "20"]);
    assert_eq!(it.short()[1..], start);
}

#[test]
fn a_slow_list_of_apps_costs_no_new_entries() {
    let fixture = log(PHONE);
    fixture.counts(0..5);
    let mut it = Following::new(fixture, &["--follow"]);
    it.until("4");
    it.cut(|it| {
        it.clear();
        it.is("36", NOW - 5000, "first");
        it.write("listing", "sleep 6");
    });
    // The clock went on while the list was made, and does while the last entry is searched.
    it.fixture.logs(&Entry {
        time: (NOW - 5000 + 15, 0),
        message: "new",
        ..ONE
    });
    it.until("new");
    let start = numbers(
        0..5,
        &["[disconnected]", "[connected]", "[clockChanged]", "new"],
    );
    assert_eq!(it.short()[1..], start);
}

#[test]
fn never_asks_android_7_for_its_apps() {
    let fixture = log(PHONE);
    fixture.is("25", NOW + 1, "first");
    fixture.counts(0..5);
    let mut it = Following::new(fixture, &["--follow"]);
    it.until("4");
    std::thread::sleep(Duration::from_millis(3500));
    it.fixture.counts(5..6);
    it.until("5");
    let calls = it.fixture.lines("calls");
    assert!(!calls.iter().any(|it| it.contains("packages")), "{calls:?}");
}

#[test]
fn asks_again_for_the_apps_if_there_was_no_answer() {
    let fixture = log(PHONE);
    let mut it = Following::new(fixture, &["--follow", "--package", "com.new"]);
    it.until_event("connected");
    let new = |text| Entry {
        uid: 10_300,
        message: text,
        ..ONE
    };
    it.fixture.write("packages", "");
    it.fixture.logs(&new("too early"));
    std::thread::sleep(Duration::from_millis(3500));
    it.fixture
        .write("packages", format!("{PACKAGES}package:com.new uid:10300\n"));
    it.fixture.logs(&new("found"));
    it.until("found");
}

#[test]
fn repeats_nothing_that_comes_late() {
    let mut it = Following::ten(PHONE);
    it.cut(|it| {
        it.clear();
        it.counts(5..6);
    });
    it.until_event("gap");
    it.fixture.counts(2..4);
    it.fixture.counts(20..22);
    it.until("21");
    let start = numbers(
        0..10,
        &["[disconnected]", "[connected]", "[notInLog]", "20", "21"],
    );
    assert_eq!(it.short()[1..], start);
}
