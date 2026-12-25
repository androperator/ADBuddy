//! Talks to `adbuddy mcp` as an agent's client does.

use super::*;

/// A client with one server.
struct Client {
    child: Child,
    lines: Receiver<Value>,
    next: u32,
}

impl Client {
    fn new(command: &mut Command) -> Self {
        let mut child = start(command);
        let output = BufReader::new(child.stdout.take().unwrap());
        let (sender, lines) = channel();
        std::thread::spawn(move || {
            for line in output.lines() {
                // Anything else on stdout breaks every client.
                let line = serde_json::from_str(&line.unwrap()).expect("not JSON");
                if sender.send(line).is_err() {
                    return;
                }
            }
        });
        Self {
            child,
            lines,
            next: 0,
        }
    }

    fn write(&mut self, line: &str) {
        let input = self.child.stdin.as_mut().unwrap();
        writeln!(input, "{line}").unwrap();
    }

    #[track_caller]
    fn read(&self) -> Value {
        self.lines.recv_timeout(LONG).expect("no answer")
    }

    fn send(&mut self, method: &str, params: Value) -> u32 {
        self.next += 1;
        let id = self.next;
        let request = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        self.write(&request.to_string());
        id
    }

    fn call(&mut self, tool: &str, arguments: Value) -> u32 {
        self.send(
            "tools/call",
            json!({ "name": tool, "arguments": arguments }),
        )
    }

    fn cancel(&mut self, id: u32) {
        let params = json!({ "requestId": id });
        let method = "notifications/cancelled";
        self.write(&json!({ "jsonrpc": "2.0", "method": method, "params": params }).to_string());
    }

    /// The answer to a tool call, and whether it is an error.
    #[track_caller]
    fn answer(&self, id: u32) -> (bool, Value) {
        let line = self.read();
        assert_eq!(line["id"], id, "{line}");
        let result = &line["result"];
        let text = result["content"][0]["text"].as_str().unwrap();
        let payload = &result["structuredContent"];
        assert_eq!(&serde_json::from_str::<Value>(text).unwrap(), payload);
        (result["isError"].as_bool().unwrap(), payload.clone())
    }

    #[track_caller]
    fn does(&mut self, tool: &str, arguments: Value) -> Value {
        let id = self.call(tool, arguments);
        let (is_error, payload) = self.answer(id);
        assert!(!is_error, "{payload}");
        payload
    }

    #[track_caller]
    fn fails(&mut self, tool: &str, arguments: Value, code: &str) -> Value {
        let id = self.call(tool, arguments);
        let (is_error, payload) = self.answer(id);
        assert!(is_error, "{payload}");
        assert_eq!(payload["code"], code, "{payload}");
        assert!(payload["error"].is_string(), "{payload}");
        payload
    }

    /// Nothing was said since, as this answer would come later.
    #[track_caller]
    fn is_quiet(&mut self) {
        let id = self.send("ping", json!({}));
        assert_eq!(
            self.read(),
            json!({ "jsonrpc": "2.0", "id": id, "result": {} })
        );
    }

    /// Closes the input and waits for the end.
    #[track_caller]
    fn leave(mut self) {
        drop(self.child.stdin.take());
        assert_eq!(self.child.wait().unwrap().code(), Some(0));
        assert_eq!(self.lines.recv().ok(), None);
    }
}

impl Fixture {
    fn serve(&self) -> Client {
        Client::new(&mut self.in_app(&["mcp"]))
    }

    fn set(&self, options: &[&str]) {
        let folder = self.path("out");
        let folder = ["settings", "set", "--folder", folder.to_str().unwrap()];
        self.run(&[&folder[..], options].concat()).data();
    }

    fn unfinished(&self) -> usize {
        let hidden = |name: &String| name.starts_with('.');
        self.outputs().into_iter().filter(hidden).count()
    }
}

#[test]
fn speaks_the_protocol() {
    let fixture = Fixture::new("");
    let mut client = Client::new(&mut fixture.command(&["mcp"]));
    for (wanted, version) in [
        ("2024-11-05", "2024-11-05"),
        ("2025-06-18", "2025-06-18"),
        ("1999-01-01", "2025-11-25"),
    ] {
        client.send("initialize", json!({ "protocolVersion": wanted }));
        let result = client.read()["result"].clone();
        assert_eq!(result["protocolVersion"], version);
        assert_eq!(result["serverInfo"]["name"], "adbuddy");
        assert!(result["capabilities"]["tools"].is_object());
    }
    client.write(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    client.write("");
    client.is_quiet();
    client.send("tools/list", json!({}));
    let list = client.read();
    let names: Vec<_> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    let expected = [
        "list_devices",
        "list_emulators",
        "start_emulator",
        "stop_emulator",
        "take_screenshot",
        "start_screen_recording",
        "stop_screen_recording",
    ];
    assert_eq!(names, expected);

    for (line, id, code) in [
        ("{", Value::Null, -32700),
        ("[]", Value::Null, -32600),
        (r#"{"id":"a","method":"ping"}"#, json!("a"), -32600),
        (
            r#"{"jsonrpc":"2.0","id":7,"method":"resources/list"}"#,
            json!(7),
            -32601,
        ),
    ] {
        client.write(line);
        let answer = client.read();
        assert_eq!(
            (&answer["id"], &answer["error"]["code"]),
            (&id, &json!(code)),
            "{line}"
        );
    }
    client.fails("wipe_emulator", json!({}), "USAGE");
    client.fails("list_devices", json!({ "all": true }), "USAGE");
    client.fails("take_screenshot", json!([]), "USAGE");
    client.fails("take_screenshot", json!({}), "USAGE");
    client.leave();
}

#[test]
fn the_last_line_needs_no_end() {
    let fixture = Fixture::new("");
    let mut client = Client::new(&mut fixture.command(&["mcp"]));
    let input = client.child.stdin.as_mut().unwrap();
    write!(input, r#"{{"jsonrpc":"2.0","id":"x","method":"ping"}}"#).unwrap();
    drop(client.child.stdin.take());
    assert_eq!(client.read()["id"], "x");
}

#[test]
fn lists_devices_and_emulators() {
    let fixture = Fixture::listing(&CONTRACT_DEVICES, CONTRACT_IDENTITIES);
    fixture.write(".android/avd/Tablet.ini", "");
    fixture.write(".android/avd/Tablet.avd/config.ini", "a=b");
    fixture.write(".android/avd/Other.ini", "");
    let folder = fixture
        .path(".android/avd/Tablet.avd")
        .canonicalize()
        .unwrap();
    let scenario = fs::read_to_string(fixture.path("scenario")).unwrap();
    fixture.write(
        "scenario",
        scenario.replace("/avds/Tablet.avd", folder.to_str().unwrap()),
    );
    let mut client = Client::new(&mut fixture.command(&["mcp"]));
    let devices = client.does("list_devices", json!({}))["devices"].clone();
    assert_eq!(
        devices[0],
        json!({ "serial": "PHONE1", "name": "Pixel 9", "state": "device", "kind": "physical" })
    );
    assert_eq!(devices[1]["state"], "unauthorized");
    assert_eq!(devices[4]["kind"], "droidsim");
    assert_eq!(
        client.does("list_emulators", json!({})),
        json!({ "emulators": [
            { "name": "Other", "state": "stopped" },
            { "name": "Tablet", "state": "running", "serial": "emulator-5554" },
        ] })
    );
    let failure = client.fails(
        "take_screenshot",
        json!({ "serial": "GONE" }),
        "DEVICE_NOT_FOUND",
    );
    assert_eq!(
        failure["hint"],
        "Call list_devices to see what is connected."
    );
    client.leave();
}

#[test]
fn uses_the_adb_it_was_given() {
    let fixture = Fixture::listing(&[PHONE], "");
    let adb = fixture.path("adb");
    let mut command = fixture.bare(&["mcp", "--adb", adb.to_str().unwrap()]);
    let mut client = Client::new(&mut command);
    assert_eq!(
        client.does("list_devices", json!({}))["devices"][0]["serial"],
        "PHONE1"
    );
    // It looks for the emulator with this one too, before anything is changed.
    client.fails(
        "stop_emulator",
        json!({ "serial": "PHONE1" }),
        if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            "LEASES_NOT_READY"
        } else {
            "EMULATOR_NOT_RUNNING"
        },
    );
    client.leave();
}

#[test]
fn takes_screenshots_as_the_settings_say() {
    let fixture = studio(PHONE, DRAW);
    let mut client = Client::new(&mut fixture.studio_command(&["mcp"]));
    fixture.set(&[]);
    let plain = client.does("take_screenshot", json!({ "serial": "PHONE1" }));
    assert!(plain.get("originalPath").is_none() && plain.get("fiftyPercentPath").is_none());
    // The server need not be started again.
    fixture.set(&[
        "--screenshot-frame=on",
        "--screenshot-keep-original=on",
        "--screenshot-half-size=on",
        "--screenshot-label=on",
    ]);
    let saved = client.does("take_screenshot", json!({ "serial": "PHONE1" }));
    assert_eq!(saved["serial"], "PHONE1");
    assert_eq!(saved["mediaType"], "image/png");
    let out = fixture.path("out");
    for (name, ending) in [
        ("path", "_framed.png"),
        ("originalPath", ".png"),
        ("fiftyPercentPath", "_framed_50.png"),
    ] {
        let path = Path::new(saved[name].as_str().unwrap());
        assert!(path.starts_with(&out) && path.is_file(), "{path:?}");
        assert!(path.to_str().unwrap().ends_with(ending), "{path:?}");
    }
    // This is only for a frame.
    fixture.write("media", DRAW.replace("\"skin\"", "null"));
    fixture.set(&["--screenshot-frame=off", "--screenshot-half-size=off"]);
    client.does("take_screenshot", json!({ "serial": "PHONE1" }));

    let before = fixture.outputs();
    let settings = fixture.run(&["settings"]).data()["file"].clone();
    fs::write(settings.as_str().unwrap(), "{").unwrap();
    client.fails(
        "take_screenshot",
        json!({ "serial": "PHONE1" }),
        "SETTINGS_UNREADABLE",
    );
    let recording = json!({ "serial": "PHONE1" });
    client.fails("start_screen_recording", recording, "SETTINGS_UNREADABLE");
    assert_eq!(fixture.outputs(), before);
    client.leave();
}

#[test]
fn records_until_it_is_told_to_stop() {
    let fixture = film_studio(
        "trap finish TERM; begin; clip; begin; wait_here",
        "draw; answer",
    );
    fixture.set(&[
        "--recording-frame=on",
        "--recording-bit-rate=20",
        "--recording-scale=50",
    ]);
    let mut client = fixture.serve();
    let phone = json!({ "serial": "PHONE1" });
    let started = client.does("start_screen_recording", phone.clone());
    assert_eq!(started["state"], "recording");
    let id = json!({ "recordingId": started["recordingId"] });
    client.fails("start_screen_recording", phone.clone(), "RECORDING_ACTIVE");
    // By now it has the second clip.
    fixture.wait_for("recording");
    let shown = fixture.lines("shown").join(" ");
    assert!(
        shown.contains("20M") || shown.contains("20000000"),
        "{shown}"
    );

    let saved = client.does("stop_screen_recording", id.clone());
    assert_eq!(saved["recordingId"], id["recordingId"]);
    let clips = saved["clips"].as_array().unwrap();
    assert_eq!(clips.len(), 2);
    assert_eq!(saved["path"], clips[0]["path"]);
    assert_eq!(saved["originalPath"], clips[0]["originalPath"]);
    let ending = |path: &Value, ending: &str| path.as_str().unwrap().ends_with(ending);
    assert!(
        ending(&clips[1]["path"], "_02_framed.mp4") && ending(&clips[1]["originalPath"], "_02.mp4")
    );
    assert!(saved.get("warning").is_none());
    client.fails("stop_screen_recording", id, "RECORDING_NOT_FOUND");

    // The arguments come before the settings.
    let one = json!({
        "serial": "PHONE1", "bitRateMegabitsPerSecond": 3, "resolutionPercentage": 100,
        "showsTaps": true,
    });
    let _ = fs::remove_file(fixture.path("shown"));
    let started = client.does("start_screen_recording", one);
    let shown = fixture.lines("shown").join(" ");
    assert!(shown.contains("3M") || shown.contains("3000000"), "{shown}");
    assert!(shown.contains("--show-touches"), "{shown}");
    client.does(
        "stop_screen_recording",
        json!({ "recordingId": started["recordingId"] }),
    );
    client.leave();
    fixture.has_ended();
}

#[test]
fn keeps_a_recording_that_ended_by_itself() {
    let end = "begin; clip; echo 'WARN: Device disconnected' >&2; exit 2";
    let fixture = recorder(end);
    fixture.set(&[]);
    let mut client = fixture.serve();
    let first = client.does("start_screen_recording", json!({ "serial": "PHONE1" }));
    // The device is free once that is over.
    let give_up = Instant::now() + LONG;
    let second = loop {
        let id = client.call("start_screen_recording", json!({ "serial": "PHONE1" }));
        match client.answer(id) {
            (false, second) => break second,
            (true, busy) => assert_eq!(busy["code"], "RECORDING_ACTIVE"),
        }
        assert!(Instant::now() < give_up);
    };
    let mut saved = Vec::new();
    for started in [first, second] {
        let id = json!({ "recordingId": started["recordingId"] });
        saved.push(client.does("stop_screen_recording", id));
    }
    for saved in &saved {
        assert!(Path::new(saved["path"].as_str().unwrap()).is_file());
    }
    // The other one may just have been stopped before that.
    let warning = saved[0]["warning"].as_str().unwrap();
    assert!(warning.contains("ended early"), "{warning}");
    client.leave();
}

#[test]
fn a_recording_that_fails_says_why() {
    let fixture = recorder(
        "[ -e \"$folder/works\" ] || { echo 'ERROR: broken' >&2; exit 1; }
        begin; trap finish TERM; wait_here",
    );
    fixture.set(&[]);
    let mut client = fixture.serve();
    let phone = json!({ "serial": "PHONE1" });
    let failure = client.fails("start_screen_recording", phone.clone(), "RECORDING_FAILED");
    let said = failure["details"]["recorderOutput"].as_str().unwrap();
    assert!(said.contains("broken"), "{failure}");
    fixture.write("works", "");
    client.does("start_screen_recording", phone);
    client.leave();
    fixture.has_ended();
}

#[test]
fn a_client_that_leaves_loses_no_clip() {
    for signal_it in [false, true] {
        let slow = "until [ -e \"$folder/draw\" ]; do sleep 0.05; done; draw; answer";
        let fixture = film_studio("trap finish TERM; begin; wait_here", slow);
        fixture.set(&["--recording-frame=on"]);
        let mut client = fixture.serve();
        client.does("start_screen_recording", json!({ "serial": "PHONE1" }));
        if signal_it {
            signal(&client.child, libc::SIGTERM);
            assert_eq!(client.child.wait().unwrap().code(), Some(0));
        } else {
            client.leave();
        }
        // It did not wait for the frame, which comes all the same.
        assert_eq!(
            fixture
                .outputs()
                .iter()
                .filter(|it| it.ends_with("_framed.mp4"))
                .count(),
            0
        );
        assert_eq!(
            fixture
                .outputs()
                .iter()
                .filter(|it| it.ends_with(".mp4"))
                .count(),
            1
        );
        fixture.write("draw", "");
        let give_up = Instant::now() + LONG;
        while fixture.outputs().len() != 2 || fixture.unfinished() != 0 {
            assert!(Instant::now() < give_up, "{:?}", fixture.outputs());
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
fn leaves_at_once_with_nothing_to_save() {
    let hung = "echo $$ >\"$folder/hung\"; exec sleep 60";
    let fixture = Fixture::new(hung);
    let mut client = Client::new(&mut fixture.command(&["mcp"]));
    client.call("list_devices", json!({}));
    fixture.wait_for("hung");
    let begin = Instant::now();
    client.child.stdin = None;
    assert_eq!(client.child.wait().unwrap().code(), Some(0));
    assert!(begin.elapsed() < Duration::from_secs(5));
    // Long before adb would run into its time limit.
    let give_up = Instant::now() + Duration::from_secs(5);
    let pid: i32 = fixture.wait_for("hung").parse().unwrap();
    // SAFETY: It only looks whether that process is there.
    while unsafe { libc::kill(pid, 0) } == 0 {
        assert!(Instant::now() < give_up, "adb is still running");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn leaves_nothing_behind_that_was_just_started() {
    let fixture = Fixture::new("exec sleep 30");
    // Its children get this too, and are found by it.
    let adb = format!("--adb={}", fixture.path("adb").display());
    for delay in 0..100 {
        let mut client = Client::new(&mut fixture.command(&["mcp", &adb]));
        client.call("list_devices", json!({}));
        std::thread::sleep(Duration::from_micros(delay % 30 * 200));
        drop(client.child.stdin.take());
        assert_eq!(client.child.wait().unwrap().code(), Some(0));
    }
    let root = format!("{}/", fixture.root.display());
    let is_left = || {
        let mut search = Command::new("pgrep");
        search
            .args(["-f", &root])
            .output()
            .unwrap()
            .status
            .success()
    };
    let give_up = Instant::now() + Duration::from_secs(5);
    while is_left() {
        assert!(Instant::now() < give_up, "something still runs");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A server whose client has a full pipe, as it does not read.
fn unread(fixture: &Fixture) -> Child {
    let child = start(&mut fixture.in_app(&["mcp"]));
    let mut input = child.stdin.as_ref().unwrap();
    let arguments =
        json!({ "name": "start_screen_recording", "arguments": { "serial": "PHONE1" } });
    let call = json!({ "jsonrpc": "2.0", "id": 0, "method": "tools/call", "params": arguments });
    writeln!(input, "{call}").unwrap();
    fixture.wait_for("recording");
    for id in 1..60 {
        writeln!(
            input,
            r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/list"}}"#
        )
        .unwrap();
    }
    child
}

#[test]
fn a_client_that_does_not_read_cannot_keep_it() {
    let film = "trap finish TERM; begin; wait_here";
    let fixture = recorder(film);
    fixture.set(&[]);
    let mut child = unread(&fixture);
    let begin = Instant::now();
    signal(&child, libc::SIGTERM);
    assert_eq!(child.wait().unwrap().code(), Some(0));
    assert!(begin.elapsed() < Duration::from_secs(8));
    assert_eq!(fixture.recorded(), files(&[(".mp4", "footage 1")]));
    fixture.has_ended();

    // It gives up by itself, and never puts a second answer behind half of one.
    let fixture = recorder(film);
    fixture.set(&[]);
    let output = unread(&fixture).stdout.take().unwrap();
    std::thread::sleep(Duration::from_secs(12));
    let mut lines: Vec<_> = BufReader::new(output)
        .split(b'\n')
        .map(Result::unwrap)
        .collect();
    lines.pop();
    assert!(!lines.is_empty() && lines.len() < 59, "{}", lines.len());
    for line in lines {
        serde_json::from_slice::<Value>(&line).unwrap();
    }
    assert_eq!(fixture.recorded(), files(&[(".mp4", "footage 1")]));
}

#[test]
fn an_answer_is_never_cut_in_half() {
    for signal_it in [false, true] {
        let fixture = Fixture::new("exit 1");
        let mut child = start(&mut fixture.command(&["mcp"]));
        let mut input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        // The answers repeat the name, so they are more than the pipe can hold.
        for id in 0..40 {
            let params = json!({ "name": "x".repeat(5000) });
            let call =
                json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": params });
            writeln!(input, "{call}").unwrap();
        }
        std::thread::sleep(Duration::from_millis(500));
        if signal_it {
            signal(&child, libc::SIGTERM);
        } else {
            drop(input);
        }
        std::thread::sleep(Duration::from_millis(300));
        let output = std::io::read_to_string(output).unwrap();
        assert!(output.ends_with('\n'), "{} bytes", output.len());
        for line in output.lines() {
            serde_json::from_str::<Value>(line).unwrap();
        }
        assert_eq!(child.wait().unwrap().code(), Some(0));
    }
}

#[test]
fn a_canceled_call_ends_and_has_no_answer() {
    let fixture = Fixture::new(
        "[ -e \"$folder/works\" ] || { echo $$ >\"$folder/hung\"; exec sleep 60; }
        echo 'List of devices attached'",
    );
    let mut client = Client::new(&mut fixture.command(&["mcp"]));
    let id = client.call("list_devices", json!({}));
    fixture.wait_for("hung");
    // Others need not wait for it.
    client.is_quiet();
    let twice = json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {} });
    client.write(&twice.to_string());
    assert_eq!(client.read()["error"]["code"], -32600);
    client.cancel(id);
    client.cancel(999);
    fixture.write("works", "");
    // Its adb and `adbuddy` are gone, but not the server.
    let hung: i32 = fixture.wait_for("hung").parse().unwrap();
    let give_up = Instant::now() + LONG;
    // SAFETY: It only looks whether that process is there.
    while unsafe { libc::kill(hung, 0) } == 0 {
        assert!(Instant::now() < give_up, "adb is still running");
        std::thread::sleep(Duration::from_millis(20));
    }
    client.does("list_devices", json!({}));
    client.is_quiet();
    client.leave();
}

#[test]
fn a_recording_can_be_canceled_before_it_begins() {
    let fixture = recorder(
        "if [ -e \"$folder/works\" ]; then begin; else echo $$ >\"$folder/silent\"; fi
        trap finish TERM; wait_here",
    );
    fixture.set(&[]);
    let mut client = fixture.serve();
    let phone = json!({ "serial": "PHONE1" });
    let id = client.call("start_screen_recording", phone.clone());
    fixture.wait_for("silent");
    client.cancel(id);
    fixture.write("works", "");
    let give_up = Instant::now() + LONG;
    let started = loop {
        let id = client.call("start_screen_recording", phone.clone());
        match client.answer(id) {
            (false, started) => break started,
            (true, busy) => assert_eq!(busy["code"], "RECORDING_ACTIVE"),
        }
        assert!(Instant::now() < give_up);
    };
    client.does(
        "stop_screen_recording",
        json!({ "recordingId": started["recordingId"] }),
    );
    client.leave();
    fixture.has_ended();
}

#[test]
fn a_canceled_stop_can_be_asked_for_again() {
    let slow = "echo x >\"$folder/drawing\"; until [ -e \"$folder/draw\" ]; do sleep 0.05; done; draw; answer";
    let fixture = film_studio("trap finish TERM; begin; wait_here", slow);
    fixture.set(&["--recording-frame=on"]);
    let mut client = fixture.serve();
    let started = client.does("start_screen_recording", json!({ "serial": "PHONE1" }));
    let recording = json!({ "recordingId": started["recordingId"] });
    // However soon it is asked for again. A refusal would be read as the answer below.
    let mut id = client.call("stop_screen_recording", recording.clone());
    for _ in 0..500 {
        let cancel = json!({ "requestId": id });
        let cancel =
            json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": cancel });
        id += 1;
        let params = json!({ "name": "stop_screen_recording", "arguments": recording });
        let call = json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": params });
        client.write(&format!("{cancel}\n{call}"));
    }
    client.next = id;
    fixture.wait_for("drawing");
    client.fails(
        "stop_screen_recording",
        recording.clone(),
        "RECORDING_STOPPING",
    );
    client.cancel(id);
    let again = client.call("stop_screen_recording", recording.clone());
    fixture.write("draw", "");
    let (is_error, saved) = client.answer(again);
    assert!(!is_error, "{saved}");
    assert!(
        saved["path"].as_str().unwrap().ends_with("_framed.mp4"),
        "the frame was left out"
    );
    client.leave();
}

// The settings, which are for these tools

#[test]
fn settings_are_kept() {
    let fixture = Fixture::new("");
    let before = fixture.run(&["settings"]).data().clone();
    assert_eq!(before["exists"], false);
    assert_eq!(before["folder"], Value::Null);
    assert_eq!(
        json!([before["screenshot"], before["recording"]]),
        json!([
            { "frame": false, "keepOriginal": false, "halfSize": false, "label": false },
            { "bitRate": 8, "scale": 100, "showTaps": false, "frame": false },
        ])
    );
    let all = "--folder shots --screenshot-frame on --screenshot-keep-original on \
        --screenshot-half-size on --screenshot-label on --recording-bit-rate 20 \
        --recording-scale 50 --recording-show-taps on --recording-frame on";
    let words: Vec<_> = ["settings", "set"]
        .into_iter()
        .chain(all.split_whitespace())
        .collect();
    let after = fixture.run(&words).data().clone();
    let changed = json!({
        "file": before["file"], "exists": true, "folder": fixture.path("shots"),
        "screenshot": { "frame": true, "keepOriginal": true, "halfSize": true, "label": true },
        "recording": { "bitRate": 20, "scale": 50, "showTaps": true, "frame": true },
    });
    assert_eq!(after, changed);
    assert_eq!(*fixture.run(&["settings"]).data(), changed);

    let one = [
        "settings",
        "set",
        "--folder",
        "default",
        "--screenshot-label=off",
    ];
    let after = fixture.run(&one).data().clone();
    assert_eq!(after["folder"], Value::Null);
    assert_eq!(after["screenshot"]["label"], false);
    assert_eq!(after["recording"], changed["recording"]);

    for wrong in [
        &["settings", "set"][..],
        &["settings", "set", "--screenshot-frame", "yes"],
        &["settings", "set", "--recording-bit-rate", "0"],
        &["settings", "set", "--recording-scale", "60"],
        &["settings", "set", "--folder", ""],
    ] {
        let output = fixture.command(wrong).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{wrong:?}");
    }
    assert_eq!(*fixture.run(&["settings"]).data(), after);
}

#[test]
fn settings_match_the_contract() {
    let fixture = Fixture::new("");
    let all = [
        "settings",
        "set",
        "--folder=/shots",
        "--screenshot-frame=on",
        "--recording-scale=50",
    ];
    let mut answer = String::new();
    for command in [&["settings"][..], &all] {
        let output = fixture.command(command).output().unwrap();
        answer += &String::from_utf8(output.stdout).unwrap();
    }
    let file = fixture.run(&["settings"]).data()["file"].clone();
    let answer = answer.replace(file.as_str().unwrap(), "/settings.json");
    matches_contract(&fixture, "settings.jsonl", &answer);
}

/// Agents and their instructions rely on these names.
#[test]
fn the_tools_match_the_contract() {
    let fixture = film_studio("trap finish TERM; begin; wait_here", "draw; answer");
    fixture.set(&["--recording-frame=on"]);
    let mut client = fixture.serve();
    let mut answers = vec![];
    let phone = json!({ "serial": "PHONE1" });
    answers.push(client.does("list_devices", json!({})));
    let started = client.does("start_screen_recording", phone);
    let recording = json!({ "recordingId": started["recordingId"] });
    let saved = client.does("stop_screen_recording", recording.clone());
    let name = saved["originalPath"].as_str().unwrap().rsplit('/').next();
    let name = name.unwrap().to_owned();
    answers.extend([started, saved]);
    answers.push(client.fails(
        "stop_screen_recording",
        recording.clone(),
        "RECORDING_NOT_FOUND",
    ));
    client.leave();
    let time = time_in(&name, "Pixel-9_", ".mp4");
    let answer: String = answers.iter().map(|it| format!("{it}\n")).collect();
    let answer = answer
        .replace(recording["recordingId"].as_str().unwrap(), "recording-1")
        .replace(time, "2026-12-25_093005_042")
        .replace(fixture.path("out").to_str().unwrap(), "/shots");
    matches_contract(&fixture, "mcp.jsonl", &answer);
}
