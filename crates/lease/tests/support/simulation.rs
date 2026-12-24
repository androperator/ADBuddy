//! A Mac that exists only as data, for putting the engine in any situation.
//!
//! `tests/old-engines/simulate.mjs` gives the published versions the same Mac. Keep the
//! two in step.

#![allow(dead_code, reason = "each test file uses part of this")]

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs::{self, File, TryLockError};
use std::path::PathBuf;
use std::time::Duration;

use adbuddy_core::process::Cancel;
use adbuddy_core::wire;
use adbuddy_lease::avds::{Avd, Form};
use adbuddy_lease::engine::Engine;
use adbuddy_lease::host::{Listed, Lookup, Process};
use adbuddy_lease::records::{Identity, SdkOperation};
use adbuddy_lease::store::Store;
use adbuddy_lease::time::Time;
use adbuddy_lease::world::{Answer, Signal, World};
use adbuddy_lease::{Error, Result};
use serde_json::{Map, Value, json};

const MARKER: &str = "/data/local/tmp/androperator-lease";

/// What a run panics with at the moment it is to die.
pub struct Died;

type OnSleep = Box<dyn Fn(&Simulation)>;

pub struct Simulation {
    store: Store,
    /// At how many more questions or actions the run dies, as if killed.
    pub dies_after: Cell<Option<u32>>,
    /// How far the clock on the wall was moved.
    pub wall: Cell<i64>,
    pub on_sleep: RefCell<Option<OnSleep>>,
    /// The scenario's `world`, changed as things happen.
    world: RefCell<Value>,
    start: i64,
    clock: Cell<i64>,
    events: RefCell<Vec<String>>,
    /// When a group of processes ends.
    timers: RefCell<Vec<(i64, u64)>>,
    ids: Cell<u32>,
}

impl Simulation {
    fn new(world: &Value, store: Store) -> Self {
        let clock = world["clock"].as_i64().unwrap();
        Self {
            store,
            dies_after: Cell::new(None),
            wall: Cell::new(0),
            on_sleep: RefCell::default(),
            world: RefCell::new(world.clone()),
            start: clock,
            clock: Cell::new(clock),
            events: RefCell::default(),
            timers: RefCell::default(),
            ids: Cell::new(0),
        }
    }

    pub fn events(&self) -> Vec<String> {
        self.events.borrow().clone()
    }

    pub fn has_emulator(&self) -> bool {
        !self.list("emulators").is_empty()
    }

    fn step(&self) {
        match self.dies_after.get() {
            Some(0) => std::panic::resume_unwind(Box::new(Died)),
            Some(left) => self.dies_after.set(Some(left - 1)),
            None => {}
        }
    }

    fn check_lock_is_held(&self) {
        // Asked of the kernel, because `Store::lock` also finds out who holds it.
        let lock = File::open(self.store.root().join("fleet.lock")).unwrap();
        assert!(matches!(lock.try_lock(), Err(TryLockError::WouldBlock)));
    }

    /// Whoever comes next has to find that this was being stopped, or they might give it
    /// to someone. So this must be on disk, and the lock held, before anything is sent.
    fn check_stop_is_on_record(&self, is_target: impl Fn(&Value) -> bool) {
        self.check_lock_is_held();
        let records = self.store.read().unwrap().valid;
        assert!(records.iter().any(|stored| {
            let record = stored.record.to_json();
            record["state"] == "stopping" && is_target(&record)
        }));
    }

    fn list(&self, name: &str) -> Vec<Value> {
        self.world.borrow()[name].as_array().unwrap().clone()
    }

    fn emulator(&self, port: u16) -> Option<Value> {
        let serial = format!("emulator-{port}");
        self.list("emulators")
            .into_iter()
            .find(|emulator| emulator["serial"] == serial)
    }

    fn change_emulator(&self, serial: &str, change: impl Fn(&mut Value)) {
        let mut world = self.world.borrow_mut();
        let emulators = world["emulators"].as_array_mut().unwrap();
        emulators
            .iter_mut()
            .filter(|emulator| emulator["serial"] == serial)
            .for_each(change);
    }

    fn end_group(&self, pgid: u64) {
        let mut world = self.world.borrow_mut();
        let processes = world["processes"].as_array_mut().unwrap();
        processes.retain(|process| process["pgid"] != pgid);
        let left: Vec<Value> = processes
            .iter()
            .map(|process| process["pid"].clone())
            .collect();
        let emulators = world["emulators"].as_array_mut().unwrap();
        emulators.retain(|emulator| left.contains(&emulator["pid"]));
    }

    fn run_timers(&self) {
        let (due, later) = self
            .timers
            .take()
            .into_iter()
            .partition(|(at, _)| *at <= self.clock.get());
        self.timers.replace(later);
        for (_, pgid) in due {
            self.end_group(pgid);
        }
    }

    fn check(&self, fault: &str) -> Answer<()> {
        if self.list("faults").iter().any(|name| name == fault) {
            return Err(fault.into());
        }
        Ok(())
    }
}

fn text(value: &Value) -> String {
    value.as_str().unwrap().to_owned()
}

fn number(value: &Value) -> u64 {
    value.as_u64().unwrap()
}

fn is(value: &Value) -> bool {
    value.as_bool().unwrap()
}

impl World for Simulation {
    fn prepare(&self, _: Option<&Cancel>) -> Result<()> {
        self.check("server").map_err(Error::CannotTell)
    }

    fn endpoint(&self) -> String {
        "tcp:127.0.0.1:5037".into()
    }

    fn now(&self) -> Time {
        self.step();
        Time::from_millis(self.clock.get() + self.wall.get())
    }

    fn elapsed(&self) -> Duration {
        Duration::from_millis((self.clock.get() - self.start) as u64)
    }

    fn sleep(&self, time: Duration) {
        self.step();
        self.clock.set(self.clock.get() + time.as_millis() as i64);
        self.run_timers();
        if let Some(on_sleep) = &*self.on_sleep.borrow() {
            on_sleep(self);
        }
    }

    fn random_hex(&self) -> Answer<String> {
        self.step();
        self.ids.set(self.ids.get() + 1);
        Ok(format!("{:08x}", self.ids.get()))
    }

    fn host_name(&self) -> String {
        "test-mac".into()
    }

    fn host_boot(&self) -> Answer<String> {
        self.step();
        self.check("hostBoot")?;
        Ok("BOOT".into())
    }

    fn is_missing(&self, path: &str) -> bool {
        self.step();
        self.list("missing").iter().any(|missing| missing == path)
    }

    fn sha256(&self, path: &str) -> Answer<String> {
        self.step();
        let hash = &self.world.borrow()["hashes"][path];
        Ok(hash.as_str().map_or("0".repeat(64), str::to_owned))
    }

    fn avds(&self) -> Answer<Vec<Avd>> {
        self.step();
        self.check_lock_is_held();
        self.check("avds")?;
        let avd = |avd: Value| Avd {
            name: text(&avd["name"]),
            path: text(&avd["path"]),
            api: Some(35),
            form: Form::Phone,
            play_store: false,
        };
        Ok(self.list("avdList").into_iter().map(avd).collect())
    }

    fn sdk_files_consistent(&self, _: SdkOperation, _: &str, _: &str) -> Answer<bool> {
        self.step();
        Ok(is(&self.world.borrow()["sdkFilesWhole"]))
    }

    fn processes(&self) -> Answer<Vec<Listed>> {
        self.step();
        self.check("ps")?;
        let listed = |process: Value| Listed {
            pid: number(&process["pid"]),
            pgid: number(&process["pgid"]),
            args: text(&process["args"]),
        };
        Ok(self.list("processes").into_iter().map(listed).collect())
    }

    fn look_up(&self, pid: u64) -> Lookup {
        self.step();
        self.list("processes")
            .into_iter()
            .find(|process| process["pid"] == pid)
            .map_or(Lookup::Gone, |process| {
                if process["hidden"] == true {
                    return Lookup::Hidden;
                }
                Lookup::Running(Process {
                    identity: Identity {
                        pid,
                        start_sec: number(&process["startSec"]),
                        start_usec: number(&process["startUsec"]),
                    },
                    pgid: number(&process["pgid"]),
                    path: Some(text(&process["path"]).into()),
                })
            })
    }

    fn listeners(&self, port: u16) -> Answer<Vec<u64>> {
        self.step();
        self.check("listeners")?;
        Ok([port, port - 1]
            .into_iter()
            .filter_map(|port| self.emulator(port))
            .flat_map(|emulator| [emulator["pid"].as_u64(), emulator["sharedWith"].as_u64()])
            .flatten()
            .collect())
    }

    fn signal_group(&self, pgid: u64, signal: Signal) {
        self.step();
        self.check_stop_is_on_record(|record| record["launch"]["pgid"] == pgid);
        let signal = match signal {
            Signal::Terminate => "SIGTERM",
            Signal::Kill => "SIGKILL",
        };
        self.events.borrow_mut().push(format!("{signal} {pgid}"));
        if !self.list("ignored").iter().any(|name| name == signal) {
            self.end_group(pgid);
        }
    }

    fn devices(&self) -> Answer<Vec<wire::Listed>> {
        self.step();
        self.check("adb")?;
        Ok(self
            .list("emulators")
            .into_iter()
            .filter(|emulator| is(&emulator["listed"]))
            .map(|emulator| wire::Listed {
                serial: text(&emulator["serial"]),
                state: if is(&emulator["offline"]) {
                    "offline"
                } else {
                    "device"
                }
                .into(),
            })
            .collect())
    }

    fn avd_name(&self, port: u16) -> Answer<String> {
        self.step();
        let emulator = self.emulator(port).unwrap();
        if is(&emulator["consoleDead"]) {
            return Err("console".into());
        }
        Ok(text(&emulator["avd"]))
    }

    fn kill_emulator(&self, port: u16) {
        self.step();
        let serial = format!("emulator-{port}");
        self.check_stop_is_on_record(|record| record["serial"] == *serial);
        self.events.borrow_mut().push(format!("kill {serial}"));
        let Some(emulator) = self.emulator(port) else {
            return;
        };
        if is(&emulator["consoleDead"]) || is(&emulator["ignoresKill"]) {
            return;
        }
        self.change_emulator(&serial, |emulator| {
            emulator["offline"] = true.into();
            emulator["consoleDead"] = true.into();
        });
        let processes = self.list("processes");
        let process = processes.iter().find(|it| it["pid"] == emulator["pid"]);
        let pgid = number(&process.unwrap()["pgid"]);
        let at = self.clock.get() + emulator["lingers"].as_i64().unwrap();
        self.timers.borrow_mut().push((at, pgid));
        self.run_timers();
    }

    fn shell(&self, serial: &str, command: &str) -> Answer<wire::ShellOutput> {
        self.step();
        let emulator = self
            .list("emulators")
            .into_iter()
            .find(|emulator| emulator["serial"] == serial)
            .filter(|it| is(&it["listed"]) && !is(&it["offline"]) && !is(&it["guestHangs"]))
            .ok_or("guest")?;
        let marker = text(&emulator["marker"]);
        let ok = |stdout: String| {
            Ok(wire::ShellOutput {
                stdout: stdout.into_bytes(),
                stderr: Vec::new(),
                exit_code: 0,
            })
        };
        if command == "cat /proc/sys/kernel/random/boot_id" {
            return ok(format!("{}\n", text(&emulator["bootId"])));
        }
        if command == format!("cat {MARKER} 2>/dev/null") {
            return ok(format!("{marker}\n"));
        }
        let clear = format!("if [ \"$(cat {MARKER} 2>/dev/null)\" = \"");
        assert!(command.starts_with(&clear), "unknown command: {command}");
        self.check("clearMarker")?;
        if command == format!("{clear}{marker}\" ]; then rm -f {MARKER}; fi") {
            self.change_emulator(serial, |emulator| emulator["marker"] = "".into());
        }
        ok(String::new())
    }
}

/// A Mac with some records, for operations to run on one after another.
pub struct Situation {
    folder: tempfile::TempDir,
    pub store: Store,
    pub world: Simulation,
    pub cancel: std::rc::Rc<Cancel>,
}

impl Situation {
    pub fn new(scenario: &Value) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::without_syncing(folder.path());
        drop(store.lock(Duration::from_secs(5), None).unwrap());
        let situation = Self {
            world: Simulation::new(&scenario["world"], store.clone()),
            folder,
            store,
            cancel: Cancel::new().unwrap().into(),
        };
        for (name, record) in scenario["records"].as_object().unwrap() {
            let text = record.as_str().map_or(record.to_string(), str::to_owned);
            fs::write(situation.leases().join(format!("{name}.json")), text).unwrap();
        }
        situation
    }

    fn leases(&self) -> PathBuf {
        self.folder.path().join("leases")
    }

    pub fn engine(&self) -> Engine<'_> {
        Engine {
            world: &self.world,
            store: self.store.clone(),
            cancel: Some(&self.cancel),
        }
    }

    /// The files as they are now.
    pub fn records(&self) -> Value {
        fs::read_dir(self.leases())
            .unwrap()
            .map(|file| {
                let file = file.unwrap();
                let text = fs::read_to_string(file.path()).unwrap();
                let name = file.file_name().into_string().unwrap();
                (name, serde_json::from_str(&text).unwrap_or(text.into()))
            })
            .collect::<BTreeMap<String, Value>>()
            .into_iter()
            .collect::<Map<_, _>>()
            .into()
    }

    /// Runs an operation. The result has the form `simulate.mjs` prints.
    pub fn run(&self, operation: &Value) -> Value {
        let engine = self.engine();
        let lease = operation["lease"].as_str().unwrap_or_default();
        let expires =
            |expires: adbuddy_lease::engine::Expiry| (expires.at.to_string(), expires.in_seconds);
        let done: Result<Value> = match operation["name"].as_str().unwrap() {
            "check" => engine.check(lease, None, &[]).map(|it| {
                let (at, seconds) = expires(it.expires);
                json!({
                    "lease": it.lease, "avd": it.avd, "serial": it.serial, "bootId": it.boot_id,
                    "expiresAt": at, "expiresInSeconds": seconds,
                })
            }),
            "renew" => engine.renew(lease, Duration::from_secs(600)).map(|it| {
                let (at, seconds) = expires(it.expires);
                json!({
                    "lease": it.lease, "avd": it.avd, "expiresAt": at, "expiresInSeconds": seconds,
                })
            }),
            "release" => engine
                .release(lease, operation["stop"] == true)
                .map(|it| json!({ "released": it.lease, "avd": it.avd, "stopped": it.stopped })),
            "recover" => engine
                .recover(operation["avd"].as_str().unwrap())
                .map(|entries| {
                    let entries: Vec<Value> = entries.iter().map(|entry| entry.to_json()).collect();
                    json!({ "avd": operation["avd"], "recovered": true, "records": entries })
                }),
            other => panic!("unknown operation {other}"),
        };
        match done {
            Ok(value) => json!({ "ok": value }),
            Err(error) => {
                let details = match &error {
                    Error::Refused(refusal) => refusal.details.clone(),
                    _ => Map::new(),
                };
                json!({ "code": error.code().as_str(), "details": details })
            }
        }
    }
}

/// Runs a scenario's operation, and returns all that `simulate.mjs` prints.
pub fn run(scenario: &Value) -> Value {
    let situation = Situation::new(scenario);
    let result = situation.run(&scenario["operation"]);
    let world = &situation.world;
    let markers: BTreeMap<String, Value> = world
        .list("emulators")
        .into_iter()
        .map(|emulator| (text(&emulator["serial"]), emulator["marker"].clone()))
        .collect();
    let corrupt = situation.store.read().unwrap().corrupt;
    json!({
        "result": result,
        "records": situation.records(),
        "events": world.events(),
        "markers": markers,
        "clock": world.clock.get(),
        "corrupt": corrupt.iter().map(|corrupt| &corrupt.name).collect::<Vec<_>>(),
    })
}
