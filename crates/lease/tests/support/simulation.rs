//! A Mac that exists only as data, for putting the engine in any situation.
//!
//! `tests/old-engines/simulate.mjs` gives the published versions the same Mac. Keep the
//! two in step.

#![allow(dead_code, reason = "each test file uses part of this")]

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, TryLockError};
use std::path::PathBuf;
use std::time::Duration;

use adbuddy_core::Code;
use adbuddy_core::avd_files::{Built, Trash};
use adbuddy_core::emulator::{Mode, Which};
use adbuddy_core::process::Cancel;
use adbuddy_core::wire;
use adbuddy_lease::acquire::{Request, Wanted};
use adbuddy_lease::avds::{Avd, Form};
use adbuddy_lease::boot::Start;
use adbuddy_lease::change::Files;
use adbuddy_lease::engine::Engine;
use adbuddy_lease::host::{Listed, Lookup, Process};
use adbuddy_lease::launch::{Journal, Outcome};
use adbuddy_lease::ordinary;
use adbuddy_lease::phones;
use adbuddy_lease::records::{Identity, Launch, LaunchProcess, Owner, SdkOperation};
use adbuddy_lease::store::{Section, Store};
use adbuddy_lease::time::Time;
use adbuddy_lease::world::{Answer, Signal, World};
use adbuddy_lease::{Error, Result};
use serde_json::{Map, Value, json};

const MARKER: &str = "/data/local/tmp/androperator-lease";
const BOOT_ID: &str = "/proc/sys/kernel/random/boot_id";
const PROBE: &str = "getprop ro.serialno; getprop ro.product.model; getprop ro.kernel.qemu; getprop ro.boot.qemu; cat /proc/sys/kernel/random/boot_id";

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
    /// What happens once a launch has run, or was refused, before that is on record.
    pub on_launch: RefCell<Option<OnSleep>>,
    /// Called once, after so many more steps.
    pub on_step: RefCell<Option<(u32, OnSleep)>>,
    /// Called once, when the next ID is made up.
    pub on_id: RefCell<Option<OnSleep>>,
    /// Called once phones were read, each time.
    pub on_read: RefCell<Option<OnSleep>>,
    /// Called once, while an AVD is being made without the lock.
    pub on_build: RefCell<Option<OnSleep>>,
    /// Whether this runs an operation that takes no lock, so that someone else may have it.
    pub needs_no_lock: Cell<bool>,
    /// The scenario's `world`, changed as things happen.
    world: RefCell<Value>,
    start: i64,
    clock: Cell<i64>,
    events: RefCell<Vec<String>>,
    /// When a group of processes ends.
    timers: RefCell<Vec<(i64, u64, Ending)>>,
    ids: Cell<u32>,
    launches: Cell<u64>,
}

/// Which processes of a group end.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ending {
    All,
    /// Those that a tool can recognize as an emulator.
    Emulator,
}

impl Simulation {
    fn new(world: &Value, store: Store) -> Self {
        let clock = world["clock"].as_i64().unwrap();
        Self {
            store,
            dies_after: Cell::new(None),
            wall: Cell::new(0),
            on_sleep: RefCell::default(),
            on_launch: RefCell::default(),
            on_step: RefCell::default(),
            on_id: RefCell::default(),
            on_read: RefCell::default(),
            on_build: RefCell::default(),
            needs_no_lock: Cell::new(false),
            world: RefCell::new(world.clone()),
            start: clock,
            clock: Cell::new(clock),
            events: RefCell::default(),
            timers: RefCell::default(),
            ids: Cell::new(0),
            launches: Cell::new(0),
        }
    }

    pub fn events(&self) -> Vec<String> {
        self.events.borrow().clone()
    }

    pub fn has_emulator(&self) -> bool {
        !self.list("emulators").is_empty()
    }

    /// Changes part of the world, and returns what it was.
    pub fn replace(&self, part: &str, value: Value) -> Value {
        std::mem::replace(&mut self.world.borrow_mut()[part], value)
    }

    /// The groups of the processes that run an AVD.
    pub fn groups(&self) -> BTreeSet<u64> {
        self.list("processes")
            .iter()
            .filter(|process| text(&process["args"]).contains("-avd"))
            .map(|process| number(&process["pgid"]))
            .collect()
    }

    fn step(&self) {
        match self.dies_after.get() {
            Some(0) => std::panic::resume_unwind(Box::new(Died)),
            Some(left) => self.dies_after.set(Some(left - 1)),
            None => {}
        }
        let next = self.on_step.take();
        match next {
            Some((0, on_step)) => on_step(self),
            Some((left, on_step)) => {
                self.on_step.replace(Some((left - 1, on_step)));
            }
            None => {}
        }
    }

    pub fn is_locked(&self) -> bool {
        // Asked of the kernel, because `Store::lock` also finds out who holds it.
        File::open(self.store.root().join("fleet.lock"))
            .is_ok_and(|lock| matches!(lock.try_lock(), Err(TryLockError::WouldBlock)))
    }

    fn check_lock_is_held(&self) {
        assert!(self.is_locked());
    }

    fn check_lock_is_free(&self) {
        // Another test that starts a program shares every open file with it for a moment.
        let give_up = std::time::Instant::now() + Duration::from_secs(5);
        while !self.needs_no_lock.get() && self.is_locked() {
            assert!(std::time::Instant::now() < give_up, "the lock is held");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Whoever comes next has to find that this was being stopped, or they might give it
    /// to someone. So this must be on disk, and the lock held, before anything is sent.
    fn check_stop_is_on_record(&self, is_target: impl Fn(&Value) -> bool) {
        self.check_lock_is_held();
        // Not with `Store::read`, which one file that cannot be read stops.
        let mut files = std::fs::read_dir(self.store.root().join("leases")).unwrap();
        assert!(files.any(|file| {
            let text = std::fs::read(file.unwrap().path()).unwrap_or_default();
            let record: Value = serde_json::from_slice(&text).unwrap_or_default();
            record["state"] == "stopping" && is_target(&record)
        }));
    }

    fn list(&self, name: &str) -> Vec<Value> {
        let world = self.world.borrow();
        // Only the situations with phones have any.
        world[name].as_array().cloned().unwrap_or_default()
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

    fn is_listed(&self, emulator: &Value) -> bool {
        is(&emulator["listed"]) && self.clock.get() >= emulator["listedAt"].as_i64().unwrap_or(0)
    }

    fn end_group(&self, pgid: u64, ending: Ending) {
        let mut world = self.world.borrow_mut();
        let processes = world["processes"].as_array_mut().unwrap();
        processes.retain(|process| {
            let spared = ending == Ending::Emulator && !text(&process["args"]).contains("-avd");
            process["pgid"] != pgid || spared
        });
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
            .partition(|(at, ..)| *at <= self.clock.get());
        self.timers.replace(later);
        for (_, pgid, ending) in due {
            self.end_group(pgid, ending);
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
    fn prepare(&self, cancel: Option<&Cancel>) -> Result<()> {
        self.check_lock_is_free();
        self.step();
        if cancel.is_some_and(Cancel::is_requested) {
            return Err(Error::Canceled);
        }
        if self.check("adbProgram").is_err() {
            return Err(adbuddy_core::Error::new(Code::AdbNotFound, "adb was not found.").into());
        }
        self.check("server").map_err(Error::CannotTell)?;
        // Now there is another server.
        let mut world = self.world.borrow_mut();
        if let Some(faults) = world["faults"].as_array_mut() {
            faults.retain(|fault| fault != "serverGone");
        }
        Ok(())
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
        if let Some(on_id) = self.on_id.take() {
            on_id(self);
        }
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
        // The wait for a boot also looks without the lock, and then again with it.
        let events = self.events.borrow();
        let has_launched = events.iter().any(|event| event.starts_with("launch"));
        if !has_launched && !self.needs_no_lock.get() {
            self.check_lock_is_held();
        }
        self.check("avds")?;
        let avd = |avd: Value| Avd {
            name: text(&avd["name"]),
            path: text(&avd["path"]),
            api: avd["api"].as_u64().map(|api| api as u32),
            form: if avd["form"] == "wear" {
                Form::Wear
            } else {
                Form::Phone
            },
            play_store: is(&avd["playStore"]),
        };
        Ok(self.list("avdList").into_iter().map(avd).collect())
    }

    fn avd_home(&self) -> PathBuf {
        "/avds".into()
    }

    fn avd_files(&self, name: &str) -> Answer<Files> {
        self.check_lock_is_held();
        self.check("avdFiles")?;
        let folder = format!("/avds/{name}.avd");
        let avds = self
            .list("avdList")
            .into_iter()
            .map(|avd| text(&avd["name"]));
        let spelled = avds.into_iter().find(|avd| avd.eq_ignore_ascii_case(name));
        let has_name = !self.is_missing(&format!("/avds/{name}.ini"));
        Ok(Files {
            name: has_name.then(|| spelled.unwrap_or_else(|| name.into())),
            has_folder: !self.is_missing(&folder),
            folder,
        })
    }

    fn swap(&self, _: &Section, name: &str, built: Option<&Built>) -> Result<Trash> {
        self.step();
        self.check_lock_is_held();
        let folder = format!("/avds/{name}.avd");
        let mut avds = self.list("avdList");
        let path = avds.iter().find(|avd| avd["name"] == name);
        // The real one looks into more ways of sharing a folder. Without an AVD of its own, a
        // name can be deleted, which leaves the folder to the AVD that has it.
        let path = match path {
            Some(avd) => Some(text(&avd["path"])),
            None => built.is_some().then(|| folder.clone()),
        };
        if path.is_some_and(|path| {
            avds.iter()
                .any(|avd| avd["name"] != name && avd["path"] == *path)
        }) {
            let error = adbuddy_core::Error::new(Code::AvdFolderShared, "shared");
            return Err(error.into());
        }
        if self.check("swap").is_err() {
            let error = adbuddy_core::Error::new(Code::AndroidAvdCreateFailed, "swap");
            return Err(error.into());
        }
        avds.retain(|avd| avd["name"] != name);
        if built.is_some() {
            avds.push(json!({ "name": name, "path": folder, "playStore": false }));
        }
        self.replace("avdList", avds.into());
        let done = if built.is_some() { "create" } else { "delete" };
        self.events.borrow_mut().push(format!("{done} {name}"));
        Ok(Trash::default())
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
            self.end_group(pgid, Ending::All);
        }
    }

    fn emulator_programs(&self, options: &[String]) -> Result<(String, String)> {
        self.step();
        self.check("programs").map_err(Error::CannotTell)?;
        let suffix = if options.iter().any(|option| option == "-no-window") {
            "-headless"
        } else {
            ""
        };
        let qemu = format!("/sdk/emulator/qemu/darwin-aarch64/qemu-system-aarch64{suffix}");
        Ok(("/sdk/emulator/emulator".into(), qemu))
    }

    fn is_port_free(&self, port: u16) -> bool {
        self.step();
        !self.list("busyPorts").iter().any(|busy| *busy == port)
            && self.emulator(port).is_none()
            && self.emulator(port - 1).is_none()
    }

    fn launch(
        &self,
        _: &Section,
        avd: &str,
        port: u16,
        launch: &Launch,
        journal: &mut dyn Journal,
    ) -> Result<Outcome> {
        self.step();
        let plan = self.world.borrow()["launchPlan"].clone();
        let launched = || {
            if let Some(on_launch) = &*self.on_launch.borrow() {
                on_launch(self);
            }
        };
        if is(&plan["refused"]) {
            launched();
            return Err(Error::LaunchFailed("refused".into()));
        }
        let pid = 5000 + 10 * self.launches.get();
        self.launches.set(self.launches.get() + 1);
        let identity = Identity {
            pid,
            start_sec: (self.clock.get() / 1000) as u64,
            start_usec: pid,
        };
        journal.identified(LaunchProcess {
            identity,
            pgid: pid,
        })?;
        self.step();
        journal.granted()?;
        self.step();
        let args = format!("-avd {avd} -port {port} {}", launch.options.join(" "));
        self.events.borrow_mut().push(format!("launch {args}"));
        launched();
        if is(&plan["execFails"]) {
            return Ok(Outcome::ExecFailed(std::io::Error::from_raw_os_error(2)));
        }
        let process = |pid: u64, args: String, path: &str| {
            json!({
                "pid": pid, "pgid": identity.pid, "startSec": identity.start_sec,
                "startUsec": identity.start_usec, "args": args, "path": path,
            })
        };
        let (launcher, qemu) = (&launch.launcher.path, &launch.qemu.path);
        let becomes = is(&plan["becomes"]);
        let mut processes = Vec::new();
        if !becomes {
            processes.push(process(pid, format!("{launcher} {args}"), launcher));
        }
        let emulator_pid = if becomes { pid } else { pid + 1 };
        processes.push(process(emulator_pid, format!("{qemu} {args}"), qemu));
        let mut emulator = plan["emulator"].clone();
        let after = |time: &str| self.clock.get() + plan[time].as_i64().unwrap();
        emulator["serial"] = format!("emulator-{port}").into();
        emulator["avd"] = avd.into();
        emulator["pid"] = emulator_pid.into();
        emulator["listedAt"] = after("listedAfter").into();
        emulator["bootedAt"] = after("bootedAfter").into();
        if !plan["exitsAfter"].is_null() {
            if is(&plan["leaves"]) {
                let helper = "/sdk/emulator/helper";
                processes.push(process(pid + 2, helper.into(), helper));
            }
            let exit = (after("exitsAfter"), pid, Ending::Emulator);
            self.timers.borrow_mut().push(exit);
        }
        let mut world = self.world.borrow_mut();
        world["processes"].as_array_mut().unwrap().extend(processes);
        world["emulators"].as_array_mut().unwrap().push(emulator);
        Ok(Outcome::PossiblyLaunched)
    }

    fn devices(&self) -> Answer<Vec<wire::Listed>> {
        self.step();
        self.check("serverGone")?;
        self.check("adb")?;
        Ok(self
            .list("emulators")
            .into_iter()
            .filter(|emulator| self.is_listed(emulator))
            .map(|emulator| wire::Listed {
                serial: text(&emulator["serial"]),
                state: if is(&emulator["offline"]) {
                    "offline"
                } else {
                    "device"
                }
                .into(),
            })
            .chain(self.list("phones").iter().map(|phone| wire::Listed {
                serial: text(&phone["serial"]),
                state: phone["state"].as_str().unwrap_or("device").into(),
            }))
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
        self.timers.borrow_mut().push((at, pgid, Ending::All));
        self.run_timers();
    }

    /// Asked of phones, which are only read, and never while others wait for the lock.
    fn shell_each(&self, serials: &[String], command: &str) -> Vec<Answer<wire::ShellOutput>> {
        self.step();
        self.check_lock_is_free();
        assert_eq!(command, PROBE);
        if let Err(gone) = self.check("serverGone") {
            return serials.iter().map(|_| Err(gone.clone())).collect();
        }
        if !serials.is_empty() {
            let event = format!("read {}", serials.join(", "));
            self.events.borrow_mut().push(event);
        }
        let phones = self.list("phones");
        let ask = |serial: &String| {
            let at = phones.iter().position(|phone| phone["serial"] == **serial);
            let at = at.unwrap();
            let phone = &phones[at];
            if phone["silent"] == true {
                return Err("silent".to_owned());
            }
            let text = |name: &str| phone[name].as_str().unwrap_or_default();
            let answer = ["hardware", "model", "qemu", "none", "bootId"].map(text);
            Ok(wire::ShellOutput {
                transport: 100 + at as u64,
                stdout: answer.join("\n").into_bytes(),
                stderr: Vec::new(),
                exit_code: 0,
            })
        };
        let answers = serials.iter().map(ask).collect();
        if let Some(on_read) = &*self.on_read.borrow() {
            on_read(self);
        }
        answers
    }

    fn shell(&self, serial: &str, command: &str) -> Answer<wire::ShellOutput> {
        self.step();
        self.check("serverGone")?;
        let emulator = self
            .list("emulators")
            .into_iter()
            .find(|emulator| emulator["serial"] == serial)
            .filter(|it| self.is_listed(it) && !is(&it["offline"]) && !is(&it["guestHangs"]))
            .ok_or("guest")?;
        let marker = text(&emulator["marker"]);
        let ok = |stdout: String| {
            Ok(wire::ShellOutput {
                transport: 7,
                stdout: stdout.into_bytes(),
                stderr: Vec::new(),
                exit_code: 0,
            })
        };
        if command == format!("cat {BOOT_ID}") {
            return ok(format!("{}\n", text(&emulator["bootId"])));
        }
        if command == format!("cat {MARKER} 2>/dev/null; echo ==; cat {BOOT_ID}") {
            return ok(format!("{marker}\n==\n{}\n", text(&emulator["bootId"])));
        }
        if command == "getprop sys.boot_completed" {
            let is_up = self.clock.get() >= emulator["bootedAt"].as_i64().unwrap_or(0);
            return ok(if is_up { "1\n" } else { "\n" }.into());
        }
        if command.starts_with("settings put global ") {
            self.check_lock_is_held();
            assert_eq!(command.matches("settings put global ").count(), 2);
            self.check("settings")?;
            self.events.borrow_mut().push(format!("settings {serial}"));
            return ok(String::new());
        }
        if let Some(rest) = command.strip_prefix("echo ") {
            let lease = rest.split(' ').next().unwrap();
            assert_eq!(command, format!("echo {lease} > {MARKER} && cat {MARKER}"));
            self.check("writeMarker")?;
            self.change_emulator(serial, |emulator| {
                emulator["marker"] = lease.into();
                if let Some(next) = emulator.get("restartsAs").cloned() {
                    emulator["bootId"] = next;
                }
            });
            return ok(format!("{lease}\n"));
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
        for (name, record) in scenario["phones"].as_object().into_iter().flatten() {
            let text = record.as_str().map_or(record.to_string(), str::to_owned);
            fs::write(situation.phones().join(format!("{name}.json")), text).unwrap();
        }
        situation
    }

    fn leases(&self) -> PathBuf {
        self.folder.path().join("leases")
    }

    fn phones(&self) -> PathBuf {
        self.folder.path().join("phones")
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
        Self::files(self.leases())
    }

    pub fn phone_records(&self) -> Value {
        Self::files(self.phones())
    }

    pub fn files(folder: PathBuf) -> Value {
        fs::read_dir(folder)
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
        let serial = operation["serial"].as_str();
        let phone = || operation["phone"].as_str().unwrap();
        let time = Duration::from_secs(600);
        let done: Result<Value> = match operation["name"].as_str().unwrap() {
            "check" => engine.check(lease, None, &[]).map(|it| json!(it)),
            "renew" => engine.renew(lease, time).map(|it| json!(it)),
            "release" => engine
                .release(lease, operation["stop"] == true)
                .map(|it| json!(it)),
            "acquire" => engine.acquire(&request(operation)).map(|it| json!(it)),
            "restart" => engine.restart(lease, &Start::default()).map(|it| json!(it)),
            "start" => engine.start_emulator(&start(operation)).map(|it| json!(it)),
            "stop" => {
                let avd = operation["avd"].as_str().map(|avd| Which::Avd(avd.into()));
                let which = avd.unwrap_or_else(|| Which::Serial(text(&operation["serial"])));
                engine.stop_emulator(&which).map(|it| json!(it))
            }
            "create" => {
                let folder = self.leases().with_file_name("new");
                let build = |_: &std::path::Path, name: &str| {
                    self.world.check_lock_is_free();
                    if let Some(on_build) = self.world.on_build.take() {
                        on_build(&self.world);
                    }
                    Ok(Built::begin(&folder, name).unwrap())
                };
                let done = engine.create_avd(
                    &text(&operation["avd"]),
                    operation["replace"] == true,
                    build,
                );
                done.map(|_| json!({ "done": true }))
            }
            "delete" => {
                let done = engine.delete_avd(&text(&operation["avd"]));
                done.map(|_| json!({ "done": true }))
            }
            "recover" => engine.recover(operation["avd"].as_str().unwrap()).map(
                |entries| json!({ "avd": operation["avd"], "recovered": true, "records": entries }),
            ),
            "marks" => {
                let avds = self.world.list("avdList");
                let avds: Vec<_> = avds.iter().map(listed).collect();
                engine.marks(&avds).map(|it| json!(it))
            }
            "status" => engine.status(Duration::from_secs(5)).map(|it| json!(it)),
            "acquirePhone" => engine
                .acquire_phone(&phone_request(operation))
                .map(|it| json!(it)),
            "checkPhone" => engine.check_phone(lease, serial).map(|it| json!(it)),
            "renewPhone" => engine.renew_phone(lease, time).map(|it| json!(it)),
            "releasePhone" => engine.release_phone(lease).map(|it| json!(it)),
            "hold" => engine
                .hold_phone(phone(), operation["note"].as_str())
                .map(|it| json!(it)),
            "unhold" => engine.unhold_phone(phone()).map(|it| json!(it)),
            other => panic!("unknown operation {other}"),
        };
        match done {
            Ok(value) => json!({ "ok": value }),
            Err(error) => {
                let details = match &error {
                    Error::Refused(refusal) => refusal.details.clone(),
                    _ => Map::new(),
                };
                json!({ "code": error.code(), "details": details })
            }
        }
    }
}

fn listed(avd: &Value) -> adbuddy_core::avds::Avd {
    adbuddy_core::avds::Avd {
        name: text(&avd["name"]),
        path: text(&avd["path"]).into(),
        api_level: None,
        abi: None,
        play_store: None,
        device_profile: None,
        system_image: None,
        screen: None,
        problem: None,
    }
}

pub fn request(operation: &Value) -> Request {
    let flag = |name: &str| operation[name] == true;
    let seconds =
        |name: &str, default| Duration::from_secs(operation[name].as_u64().unwrap_or(default));
    let port = operation["port"].as_u64();
    Request {
        wanted: match operation["avd"].as_str() {
            Some(name) => Wanted::Avd {
                name: name.into(),
                take_running: flag("takeRunning"),
                reclaim: flag("reclaim"),
            },
            None => Wanted::Any {
                api: operation["api"].as_u64().map(|api| api as u32),
                form: (operation["form"] == "wear").then_some(Form::Wear),
                play_store: operation["playStore"].as_bool(),
            },
        },
        port: port.map(|port| port as u16),
        purpose: "test".into(),
        owner: Owner::default(),
        time: seconds("ttlSeconds", 600),
        wait: seconds("waitSeconds", 0),
        start: Start::default(),
    }
}

fn start(operation: &Value) -> ordinary::Request {
    ordinary::Request {
        avd: text(&operation["avd"]),
        mode: match operation["mode"].as_str() {
            None | Some("cold") => Mode::Cold,
            Some("quick") => Mode::Quick,
            Some("wipe") => Mode::Wipe,
            Some(mode) => panic!("unknown mode {mode}"),
        },
        headless: operation["headless"] == true,
        reuse: operation["reuse"] == true,
        lease: operation["lease"].as_str().map(str::to_owned),
        developer_options: operation["developerOptions"] == true,
        boot_limit: Duration::from_secs(180),
    }
}

fn phone_request(operation: &Value) -> phones::Request {
    let seconds =
        |name: &str, default| Duration::from_secs(operation[name].as_u64().unwrap_or(default));
    phones::Request {
        phone: text(&operation["phone"]),
        purpose: "test".into(),
        owner: Owner::default(),
        time: seconds("ttlSeconds", 600),
        wait: seconds("waitSeconds", 0),
        reclaim: operation["reclaim"] == true,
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
        "phones": situation.phone_records(),
        "events": world.events(),
        "markers": markers,
        "clock": world.clock.get(),
        "corrupt": corrupt.iter().map(|corrupt| &corrupt.name).collect::<Vec<_>>(),
    })
}
