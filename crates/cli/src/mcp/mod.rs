//! `adbuddy mcp`: a Model Context Protocol server on stdin and stdout, for coding agents.
//!
//! Each call runs `adbuddy` itself as a child, which already knows how to find devices, respect
//! leases, clean up and say what went wrong.

mod tools;

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::os::fd::AsFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::channel;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use adbuddy_core::host::Host;
use adbuddy_core::process::Cancel;
use adbuddy_core::settings::{Settings, Store};
use adbuddy_core::{Result, process};
use serde_json::{Map, Value, json};

use crate::args::SdkOptions;
use crate::{cancel_on_signal, hints, input};
use tools::Failure;

/// The newest first.
const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// How long a client may take to read an answer.
const PRINT_LIMIT: Duration = Duration::from_secs(10);
/// How long it may take to read the rest of one when the server ends.
const LAST_LIMIT: Duration = Duration::from_secs(1);
/// How long clips may take to become safe once the client is gone.
const SAVE_LIMIT: Duration = Duration::from_secs(20);

const PARSE_ERROR: i32 = -32700;
const INVALID_REQUEST: i32 = -32600;
const UNKNOWN_METHOD: i32 = -32601;

/// Serves until the input closes or it is asked to end.
pub fn run(sdk: &SdkOptions) -> Result<()> {
    let (events, incoming) = channel();
    let server = Arc::new(Server::new(sdk, cancel_on_signal()?));
    let (signaled, ending) = (events.clone(), server.clone());
    std::thread::spawn(move || {
        while !ending.cancel.wait(Duration::from_secs(3600)) {}
        let _ = signaled.send(Event::End);
    });
    std::thread::spawn(move || {
        input::read_lines(|line| {
            let _ = events.send(Event::Line(line));
        });
        let _ = events.send(Event::End);
    });
    while let Ok(Event::Line(line)) = incoming.recv() {
        // It does not wait for the lines before it.
        if server.cancel.is_requested() {
            break;
        }
        server.handle(&line);
    }
    server.end();
    Ok(())
}

enum Event {
    Line(Vec<u8>),
    End,
}

struct Server {
    options: Vec<String>,
    state: Mutex<State>,
    changed: Condvar,
    /// Whether nothing can be said anymore.
    is_mute: Mutex<bool>,
    /// Ends the server.
    cancel: &'static Cancel,
}

#[derive(Default)]
struct State {
    calls: HashMap<String, Call>,
    recordings: HashMap<String, Recording>,
    last_recording: u32,
    /// Commands that are being started, and cannot be asked to end yet.
    starting: u32,
    is_ending: bool,
}

/// A request that has no answer yet, and can be canceled.
#[derive(Default)]
struct Call {
    is_canceled: bool,
    /// The command that works on it. It has not been waited for, so the ID is its own.
    child: Option<u32>,
    records: bool,
}

struct Recording {
    serial: String,
    /// The command ends the recording once this is closed.
    input: Option<ChildStdin>,
    has_started: bool,
    /// The clips are safe and the device is free, though frames may still be drawn.
    is_over: bool,
    /// The call that waits for its end.
    stopped_by: Option<String>,
    answer: Option<Answer>,
}

/// The data of a command, or why there is none.
type Answer = std::result::Result<Value, Failure>;

/// Nothing is said about a call that was canceled.
enum Stop {
    Canceled,
    Failed(Failure),
}

impl From<Failure> for Stop {
    fn from(failure: Failure) -> Self {
        Self::Failed(failure)
    }
}

type Outcome = std::result::Result<Value, Stop>;

impl Server {
    fn new(sdk: &SdkOptions, cancel: &'static Cancel) -> Self {
        let named = [("--sdk", &sdk.sdk), ("--adb", &sdk.adb)];
        let options = named.into_iter().filter_map(|(name, path)| {
            let path = path.as_ref()?.to_string_lossy();
            Some(format!("{name}={path}"))
        });
        Self {
            options: options.collect(),
            state: Mutex::default(),
            changed: Condvar::new(),
            is_mute: Mutex::new(false),
            cancel,
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|it| it.into_inner())
    }

    fn change<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let result = change(&mut self.state());
        self.changed.notify_all();
        result
    }

    // The protocol

    fn handle(self: &Arc<Self>, line: &[u8]) {
        if line.trim_ascii().is_empty() {
            return;
        }
        let Ok(request) = serde_json::from_slice::<Value>(line) else {
            return self.refuse(&Value::Null, PARSE_ERROR, "Invalid JSON-RPC input.");
        };
        let id = &request["id"];
        let method = request["method"].as_str().unwrap_or_default();
        let has_id = id.is_string() || id.is_number();
        if request["jsonrpc"] != "2.0" || method.is_empty() || !(has_id || id.is_null()) {
            // A client's answer, which nobody asked for.
            if has_id && method.is_empty() && request["jsonrpc"] == "2.0" {
                return;
            }
            return self.refuse(id, INVALID_REQUEST, "Invalid JSON-RPC request.");
        }
        let params = &request["params"];
        if !has_id {
            if method == "notifications/cancelled" {
                self.cancel(&params["requestId"]);
            }
            return;
        }
        match method {
            "initialize" => {
                let wanted = params["protocolVersion"].as_str().unwrap_or_default();
                let version = VERSIONS.iter().find(|version| **version == wanted);
                let result = json!({
                    "protocolVersion": version.unwrap_or(&VERSIONS[0]),
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": "adbuddy", "version": env!("CARGO_PKG_VERSION") },
                });
                self.answer(id, result);
            }
            "ping" => self.answer(id, json!({})),
            "tools/list" => self.answer(id, json!({ "tools": *tools::TOOLS })),
            "tools/call" => self.call(id.clone(), params.clone()),
            _ => self.refuse(
                id,
                UNKNOWN_METHOD,
                &format!("Unknown MCP method: {method}."),
            ),
        }
    }

    fn answer(&self, id: &Value, result: Value) {
        self.write(&json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    }

    fn refuse(&self, id: &Value, code: i32, message: &str) {
        let error = json!({ "code": code, "message": message });
        self.write(&json!({ "jsonrpc": "2.0", "id": id, "error": error }));
    }

    fn write(&self, message: &Value) {
        let line = format!("{message}\n");
        let mut is_mute = self.is_mute.lock().unwrap_or_else(|it| it.into_inner());
        if *is_mute {
            return;
        }
        let deadline = Instant::now() + PRINT_LIMIT;
        let output = std::io::stdout();
        // Each piece fits into a pipe at once, so one that failed has not been written.
        let is_lost = line.as_bytes().chunks(512).any(|piece| {
            let write = |deadline, cancel| {
                process::write_all(output.as_fd(), piece, deadline, cancel).is_err()
            };
            write(deadline, Some(self.cancel))
                && write(deadline.min(Instant::now() + LAST_LIMIT), None)
        });
        if is_lost {
            // After half a line nothing more makes sense.
            *is_mute = true;
            self.cancel.request();
        }
    }

    fn call(self: &Arc<Self>, id: Value, params: Value) {
        let key = id.to_string();
        let is_new = self.change(|state| {
            let is_new = !state.calls.contains_key(&key);
            if is_new {
                state.calls.insert(key.clone(), Call::default());
            }
            is_new
        });
        if !is_new {
            return self.refuse(&id, INVALID_REQUEST, "This request ID is in use.");
        }
        let server = self.clone();
        std::thread::spawn(move || {
            let outcome = server.run_tool(&key, &params);
            let was_canceled = server.change(|state| {
                let call = state.calls.remove(&key);
                call.is_some_and(|call| call.is_canceled)
            });
            let (payload, is_error) = match outcome {
                Err(Stop::Canceled) => return,
                _ if was_canceled => return,
                Ok(payload) => (payload, false),
                Err(Stop::Failed(failure)) => (failure.payload(), true),
            };
            let result = json!({
                "content": [{ "type": "text", "text": payload.to_string() }],
                "structuredContent": payload,
                "isError": is_error,
            });
            server.answer(&id, result);
        });
    }

    fn cancel(&self, id: &Value) {
        self.change(|state| {
            if let Some(call) = state.calls.get_mut(&id.to_string()) {
                call.is_canceled = true;
                ask_to_end(call);
            }
        });
    }

    /// The client is gone. Emulators and unfinished frames go on without this program.
    fn end(&self) {
        self.change(|state| state.is_ending = true);
        let is_starting = |state: &mut State| state.starting > 0;
        let state = self.changed.wait_while(self.state(), is_starting);
        drop(state);
        self.change(|state| {
            // A second request would leave out the frames of a recording.
            state
                .calls
                .values()
                .filter(|it| !it.records)
                .for_each(ask_to_end);
            for recording in state.recordings.values_mut() {
                recording.input = None;
            }
        });
        let is_recording = |state: &mut State| state.recordings.values().any(|it| !it.is_over);
        let _ = self
            .changed
            .wait_timeout_while(self.state(), SAVE_LIMIT, is_recording);
        // Answers that were begun are finished, and none can be cut off after this.
        self.cancel.request();
        *self.is_mute.lock().unwrap_or_else(|it| it.into_inner()) = true;
    }

    // The tools

    fn run_tool(self: &Arc<Self>, key: &str, params: &Value) -> Outcome {
        let usage = |message: &str| Failure::new("USAGE", message);
        let name = params["name"].as_str().unwrap_or_default();
        if name.is_empty() {
            return Err(usage("tools/call requires a non-empty tool name.").into());
        }
        let none = Value::Object(Map::new());
        let arguments = params.get("arguments").unwrap_or(&none).as_object();
        let arguments = arguments.ok_or_else(|| usage("Tool arguments must be a JSON object."))?;
        tools::check(name, arguments)?;
        let text = |name: &str| arguments.get(name).and_then(Value::as_str).map(str::trim);
        let serial = text("serial").unwrap_or_default();
        let device = format!("--device={serial}");
        match name {
            "list_devices" => Ok(tools::devices(&self.run(key, &["devices"], true)?)),
            "list_emulators" => {
                let avds = self.run(key, &["avds"], false)?;
                let devices = self.run(key, &["devices"], true)?;
                Ok(tools::emulators(&avds, &devices))
            }
            "start_emulator" => {
                let name = text("name").unwrap_or_default();
                let mode = text("mode").unwrap_or("quick_boot");
                let options: &[_] = if mode == "cold_boot" {
                    &["--mode=cold"]
                } else {
                    &["--mode=quick", "--reuse"]
                };
                let command = [&["emulator", "start"], options].concat();
                // After `--` it cannot be taken for an option.
                let data = self.run_with(key, &command, true, &["--", name])?;
                Ok(tools::started(name, mode, &data))
            }
            "stop_emulator" => {
                self.run(key, &["emulator", "stop", &device], true)?;
                Ok(json!({ "serial": serial, "state": "stopped" }))
            }
            "take_screenshot" => {
                let (settings, folder) = settings()?;
                let wanted = settings.screenshot;
                let mut command = vec!["screenshot", &device, &folder];
                command.extend(wanted.frame.then_some("--frame"));
                command.extend((wanted.frame && wanted.keep_original).then_some("--original"));
                command.extend(wanted.label.then_some("--label"));
                command.extend(wanted.half_size.then_some("--half-size"));
                Ok(tools::screenshot(serial, &self.run(key, &command, true)?))
            }
            "start_screen_recording" => {
                let (settings, folder) = settings()?;
                let wanted = settings.recording;
                let number = |name: &str, otherwise: u32| {
                    let number = arguments.get(name).and_then(Value::as_f64);
                    number.map_or(otherwise, |number| number as u32)
                };
                let rate = number("bitRateMegabitsPerSecond", wanted.bit_rate);
                let scale = number("resolutionPercentage", wanted.scale);
                let shows_taps = arguments.get("showsTaps").and_then(Value::as_bool);
                let mut command = vec!["record".into(), device, folder];
                command.push(format!("--bit-rate={rate}"));
                command.push(format!("--scale={scale}"));
                if wanted.frame {
                    command.push("--frame".into());
                    command.extend(settings.screenshot.label.then(|| "--label".into()));
                }
                if shows_taps.unwrap_or(wanted.show_taps) {
                    command.push("--show-taps".into());
                    command.extend(text("lease").map(|lease| format!("--lease={lease}")));
                }
                self.start_recording(key, serial, &command)
            }
            "stop_screen_recording" => {
                self.stop_recording(key, text("recordingId").unwrap_or_default())
            }
            _ => unreachable!("`check` refuses it"),
        }
    }

    fn run(&self, key: &str, command: &[&str], uses_adb: bool) -> Outcome {
        self.run_with(key, command, uses_adb, &[])
    }

    /// Runs a command to its end, and gives the data it answers with.
    fn run_with(&self, key: &str, command: &[&str], uses_adb: bool, last: &[&str]) -> Outcome {
        let mut all: Vec<_> = command.iter().map(|it| (*it).to_owned()).collect();
        if uses_adb {
            all.extend(self.options.iter().cloned());
        }
        all.extend(last.iter().map(|it| (*it).to_owned()));
        let mut child = self.start(key, &all, None)?;
        let output = child.stdout.take();
        let last = output.and_then(|output| last_line(output, |_| {}));
        let was_canceled = self.change(|state| {
            let call = state.calls.get_mut(key)?;
            // Once it has been waited for, its ID can be somebody else's.
            call.child = None;
            Some(call.is_canceled)
        });
        let _ = child.wait();
        if was_canceled == Some(true) {
            return Err(Stop::Canceled);
        }
        Ok(answer_in(last)?)
    }

    /// Starts the command that a call needs, unless nobody waits for it anymore.
    fn start(
        &self,
        key: &str,
        arguments: &[String],
        recording: Option<&str>,
    ) -> std::result::Result<Child, Stop> {
        self.change(|state| {
            let is_canceled = state.calls.get(key).is_none_or(|call| call.is_canceled);
            if is_canceled || state.is_ending {
                return Err(Stop::Canceled);
            }
            state.starting += 1;
            Ok(())
        })?;
        let mut child = spawn(arguments, recording.is_some());
        self.change(|state| {
            state.starting -= 1;
            let Ok(child) = &mut child else { return };
            if let Some(recording) = recording.and_then(|id| state.recordings.get_mut(id)) {
                recording.input = child.stdin.take();
            }
            if let Some(call) = state.calls.get_mut(key) {
                call.child = Some(child.id());
                call.records = recording.is_some();
                // It was canceled meanwhile.
                if call.is_canceled {
                    ask_to_end(call);
                }
            }
        });
        child.map_err(|error| {
            let message = format!("adbuddy could not run itself: {error}");
            Failure::new("COMMAND_FAILED", message).into()
        })
    }

    fn start_recording(self: &Arc<Self>, key: &str, serial: &str, command: &[String]) -> Outcome {
        let id = self.change(|state| {
            if state
                .recordings
                .values()
                .any(|it| it.serial == serial && !it.is_over)
            {
                let message = format!(
                    "A screen recording is already active for {serial}. Stop it before starting \
                     another recording."
                );
                return Err(Failure::new("RECORDING_ACTIVE", message));
            }
            state.last_recording += 1;
            let id = format!("recording-{}-{}", std::process::id(), state.last_recording);
            let recording = Recording {
                serial: serial.into(),
                input: None,
                has_started: false,
                is_over: false,
                stopped_by: None,
                answer: None,
            };
            state.recordings.insert(id.clone(), recording);
            Ok(id)
        })?;
        let command = [command, &self.options[..]].concat();
        let child = self.start(key, &command, Some(&id));
        let child = child.inspect_err(|_| {
            self.change(|state| state.recordings.remove(&id));
        })?;
        let (server, own_id, own_key) = (self.clone(), id.clone(), key.to_owned());
        std::thread::spawn(move || server.follow(&own_id, &own_key, child));

        // The command itself gives up if there is no picture.
        let is_waiting = |state: &mut State| {
            let is_canceled = state.calls.get(key).is_some_and(|call| call.is_canceled);
            let recording = state.recordings.get(&id);
            recording.is_some_and(|it| it.answer.is_none() && (is_canceled || !it.has_started))
        };
        let state = self.changed.wait_while(self.state(), is_waiting);
        let mut state = state.unwrap_or_else(|it| it.into_inner());
        if state.calls.get(key).is_some_and(|call| call.is_canceled) {
            // Nobody was told its ID.
            state.recordings.remove(&id);
            return Err(Stop::Canceled);
        }
        // It gets its answer. Canceled any later, a recording would run that nobody can stop.
        state.calls.remove(key);
        let has_started = state.recordings.get(&id).is_some_and(|it| it.has_started);
        if !has_started && let Some(recording) = state.recordings.remove(&id) {
            let data = recording.answer.unwrap_or_else(|| answer_in(None))?;
            // It never said that it had begun, but there are clips.
            return Ok(tools::recording(&id, &data));
        }
        Ok(json!({ "recordingId": id, "serial": serial, "state": "recording" }))
    }

    /// Reads what a recording says until it has ended.
    fn follow(&self, id: &str, key: &str, mut child: Child) {
        let change = |change: &dyn Fn(&mut Recording)| {
            self.change(|state| state.recordings.get_mut(id).map(change));
        };
        let last = child.stdout.take().and_then(|output| {
            last_line(output, |line| match line["event"].as_str() {
                Some("ready") => change(&|it| it.has_started = true),
                Some("stopped") => change(&|it| it.is_over = true),
                _ => {}
            })
        });
        self.change(|state| {
            let own = Some(child.id());
            if let Some(call) = state.calls.get_mut(key).filter(|call| call.child == own) {
                call.child = None;
            }
            if let Some(recording) = state.recordings.get_mut(id) {
                recording.is_over = true;
                recording.input = None;
                recording.answer = Some(answer_in(last));
            }
        });
        let _ = child.wait();
    }

    /// Also gives the result of a recording that has ended by itself.
    fn stop_recording(&self, key: &str, id: &str) -> Outcome {
        self.change(|state| {
            let Some(recording) = state.recordings.get_mut(id) else {
                let message = format!("No active screen recording has ID {id}.");
                return Err(Failure::new("RECORDING_NOT_FOUND", message));
            };
            let is_waiting =
                |call: &String| state.calls.get(call).is_some_and(|it| !it.is_canceled);
            if recording.stopped_by.as_ref().is_some_and(is_waiting) {
                let message = format!("Screen recording {id} is already stopping.");
                return Err(Failure::new("RECORDING_STOPPING", message));
            }
            recording.stopped_by = Some(key.into());
            recording.input = None;
            Ok(())
        })?;
        let is_canceled = |state: &State| state.calls.get(key).is_some_and(|call| call.is_canceled);
        let is_waiting = |state: &mut State| {
            let recording = state.recordings.get(id);
            !is_canceled(state) && recording.is_some_and(|it| it.answer.is_none())
        };
        let state = self.changed.wait_while(self.state(), is_waiting);
        let mut state = state.unwrap_or_else(|it| it.into_inner());
        if is_canceled(&state) {
            // It has stopped all the same, and can be asked for again.
            return Err(Stop::Canceled);
        }
        // It gets its answer, as this can only be asked for once.
        state.calls.remove(key);
        let recording = state.recordings.remove(id);
        let answer = recording.and_then(|recording| recording.answer);
        let data = answer.unwrap_or_else(|| answer_in(None))?;
        Ok(tools::recording(id, &data))
    }
}

/// Runs this program once more. Only a recording has an input.
fn spawn(arguments: &[String], has_input: bool) -> std::io::Result<Child> {
    let program = std::env::current_exe()?;
    let input = if has_input {
        Stdio::piped()
    } else {
        Stdio::null()
    };
    // Another child would keep a recording's input open.
    let _turn = process::spawn_lock();
    Command::new(program)
        .args(arguments)
        // Ctrl-C ends this program, which then ends them in the right way.
        .process_group(0)
        .stdin(input)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
}

/// Its commands clean up by themselves. Only used with the state locked, so that its child
/// cannot be waited for meanwhile.
fn ask_to_end(call: &Call) {
    if let Some(child) = call.child {
        // SAFETY: `kill` takes no pointers. The child has not been waited for.
        unsafe { libc::kill(child as i32, libc::SIGTERM) };
    }
}

/// How the user wants captures, and the option that names the folder for them.
fn settings() -> std::result::Result<(Settings, String), Failure> {
    let host = Host::from_process();
    let read = || {
        let settings = Store::new(&host)?.read()?.unwrap_or_default();
        let folder = settings.folder(&host)?;
        Ok((settings, format!("--folder={}", folder.display())))
    };
    read().map_err(|error: adbuddy_core::Error| {
        Failure::of(&json!({
            "code": error.code, "message": error.message, "details": error.details,
            "hint": hints::for_error(&error),
        }))
    })
}

/// Hands over every line but the last, which is returned.
fn last_line(output: ChildStdout, mut each: impl FnMut(&Value)) -> Option<Value> {
    for line in BufReader::new(output).split(b'\n') {
        let line: Value = serde_json::from_slice(&line.ok()?).ok()?;
        if line["ok"].is_boolean() {
            return Some(line);
        }
        each(&line);
    }
    None
}

fn answer_in(last: Option<Value>) -> Answer {
    match last {
        Some(line) if line["ok"] == true => Ok(line["data"].clone()),
        Some(line) => Err(Failure::of(&line["error"])),
        None => Err(Failure::new(
            "COMMAND_FAILED",
            "adbuddy ended without an answer.",
        )),
    }
}
