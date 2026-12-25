//! What one lock section sees of the Mac and its emulators.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use crate::Code;
use crate::avds::{self, Avd};
use crate::error::Refusal;
use crate::fleet::MARKER;
use crate::host::{self, Lookup, Process};
use crate::records::{Identity, Launch, Place, Record, Session, name_key};
use crate::world::World;

/// A question that a decision depends on had no answer. The kind says how much it affects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CannotTell {
    /// Nothing can be said about any emulator.
    Fleet(String),
    /// Nothing can be said about the emulator with this serial.
    Device { serial: String, message: String },
    /// The emulator is known, but Android on it does not answer.
    Guest { serial: String, message: String },
}

impl CannotTell {
    pub(crate) fn refusal(self) -> Refusal {
        match self {
            Self::Fleet(message) => Refusal::new(Code::AdbQueryFailed, message),
            Self::Device { serial, message } => {
                Refusal::new(Code::AdbQueryFailed, message).with("serial", serial)
            }
            Self::Guest { serial, message } => {
                Refusal::new(Code::LeaseBootUnconfirmed, message).with("serial", serial)
            }
        }
    }

    /// For a failure on a device that is known to be the right one.
    fn about_guest(self) -> Self {
        match self {
            Self::Device { serial, message } => Self::Guest { serial, message },
            other => other,
        }
    }
}

impl From<CannotTell> for crate::Error {
    fn from(cannot: CannotTell) -> Self {
        match cannot {
            CannotTell::Fleet(message) => Self::CannotTell(message),
            about_one => about_one.refusal().into(),
        }
    }
}

const BOOT_ID: &str = "/proc/sys/kernel/random/boot_id";
/// Neither a mark nor a boot ID has this in it.
const BETWEEN: &str = "==";

pub(crate) type Seen<T> = std::result::Result<T, CannotTell>;

/// Proof that this emulator was just found to be the one a record is about. Only the
/// checks in this file make one, and only for its emulator can a stop be sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Serving {
    port: u16,
}

impl Serving {
    pub(crate) fn port(self) -> u16 {
        self.port
    }
}

/// An emulator that adb lists.
#[derive(Clone, Debug)]
struct Emulator {
    serial: String,
    /// The name its console gave. `None` for a program that only looks like an emulator.
    avd: Option<String>,
    /// Its AVD's folder. `None` if this Mac has no such AVD.
    path: Option<String>,
}

pub(crate) struct View<'a> {
    world: &'a dyn World,
    avds: Vec<Avd>,
    emulators: RefCell<Option<Rc<[Emulator]>>>,
    processes: RefCell<Option<Rc<[host::Listed]>>>,
}

impl<'a> View<'a> {
    pub(crate) fn new(world: &'a dyn World) -> Seen<Self> {
        Ok(Self {
            world,
            avds: world.avds().map_err(CannotTell::Fleet)?,
            emulators: RefCell::default(),
            processes: RefCell::default(),
        })
    }

    /// Forgets what was seen, because time has passed.
    pub(crate) fn refresh(&self) {
        self.emulators.take();
        self.processes.take();
    }

    pub(crate) fn avds(&self) -> &[Avd] {
        &self.avds
    }

    /// Every name of the AVD folder at `path`, in the form for comparing.
    pub(crate) fn aliases(&self, path: &str) -> HashSet<String> {
        self.avds
            .iter()
            .filter(|avd| avd.path == path)
            .map(|avd| name_key(&avd.name))
            .collect()
    }

    pub(crate) fn host_boot(&self) -> Seen<String> {
        self.world.host_boot().map_err(CannotTell::Fleet)
    }

    fn processes(&self) -> Seen<Rc<[host::Listed]>> {
        if let Some(processes) = &*self.processes.borrow() {
            return Ok(processes.clone());
        }
        let processes: Rc<[_]> = self.world.processes().map_err(CannotTell::Fleet)?.into();
        *self.processes.borrow_mut() = Some(processes.clone());
        Ok(processes)
    }

    fn emulators(&self) -> Seen<Rc<[Emulator]>> {
        if let Some(emulators) = &*self.emulators.borrow() {
            return Ok(emulators.clone());
        }
        let mut emulators = Vec::new();
        for device in self.world.devices().map_err(CannotTell::Fleet)? {
            if let Some(port) = emulator_port(&device.serial) {
                // If one does not answer, it could run any AVD, so nothing is known about
                // any of them.
                emulators.push(self.identify(device.serial, port)?);
            }
        }
        let emulators: Rc<[_]> = emulators.into();
        *self.emulators.borrow_mut() = Some(emulators.clone());
        Ok(emulators)
    }

    /// Asks an emulator which AVD it runs. This works for one that adb lists as offline too.
    fn identify(&self, serial: String, port: u16) -> Seen<Emulator> {
        let avd = match self.world.avd_name(port) {
            Ok(name) => Some(name),
            Err(_) if self.is_other_program(port) => None,
            Err(error) => {
                return Err(CannotTell::Device {
                    message: format!("Cannot tell which AVD {serial} runs: {error}"),
                    serial,
                });
            }
        };
        let path = avd
            .as_deref()
            .and_then(|name| avds::find(&self.avds, name))
            .map(|avd| avd.path.clone());
        Ok(Emulator { serial, avd, path })
    }

    /// Some programs, such as DroidSim, register with adb under an emulator's serial but
    /// have no console. An emulator whose console hangs still has its own process on the
    /// adb port, so it is never taken for one of these.
    fn is_other_program(&self, console: u16) -> bool {
        let (Ok(pids), Ok(processes)) = (
            self.world.listeners(console.saturating_add(1)),
            self.processes(),
        ) else {
            return false;
        };
        let Some(pid) = only(&pids) else {
            return false;
        };
        processes
            .iter()
            .find(|process| process.pid == pid)
            .is_some_and(|process| {
                !process.args.contains("qemu-system") && avd_arguments(&process.args).is_empty()
            })
    }

    /// Fails if nothing can be known about any emulator.
    pub(crate) fn check_fleet(&self) -> Seen<()> {
        self.emulators()?;
        self.processes()?;
        Ok(())
    }

    /// Whether adb lists the emulator with this serial, and it runs the AVD at `path`.
    pub(crate) fn lists(&self, path: &str, serial: &str) -> Seen<bool> {
        Ok(self.serials_of(path)?.iter().any(|it| it == serial))
    }

    /// As [`View::lists`], but asks no other emulator, so it does not matter if one hangs.
    pub(crate) fn lists_this(&self, path: &str, serial: &str) -> Seen<bool> {
        let running = self.avd_of_this(serial)?.and_then(|(_, path)| path);
        Ok(running.as_deref() == Some(path))
    }

    /// The serials of the emulators that adb lists for the AVD at `path`.
    pub(crate) fn serials_of(&self, path: &str) -> Seen<Vec<String>> {
        Ok(self
            .emulators()?
            .iter()
            .filter(|emulator| emulator.path.as_deref() == Some(path))
            .map(|emulator| emulator.serial.clone())
            .collect())
    }

    /// The name and folder of the AVD that a listed emulator runs, as far as there are any.
    /// `None` if adb does not list it.
    pub(crate) fn avd_of(&self, serial: &str) -> Seen<Option<(Option<String>, Option<String>)>> {
        let emulators = self.emulators()?;
        let found = emulators.iter().find(|emulator| emulator.serial == serial);
        Ok(found.map(|emulator| (emulator.avd.clone(), emulator.path.clone())))
    }

    /// As [`View::avd_of`], but asks no other emulator, so it does not matter if one hangs.
    pub(crate) fn avd_of_this(
        &self,
        serial: &str,
    ) -> Seen<Option<(Option<String>, Option<String>)>> {
        if self.emulators.borrow().is_some() {
            return self.avd_of(serial);
        }
        let devices = self.world.devices().map_err(CannotTell::Fleet)?;
        let is_listed = devices.iter().any(|device| device.serial == serial);
        let Some(port) = emulator_port(serial).filter(|_| is_listed) else {
            return Ok(None);
        };
        let emulator = self.identify(serial.into(), port)?;
        Ok(Some((emulator.avd, emulator.path)))
    }

    /// As [`View::avd_of_this`], but also asks an emulator that adb does not list right now,
    /// such as just after its server started.
    pub(crate) fn avd_at(&self, serial: &str) -> Seen<Option<(Option<String>, Option<String>)>> {
        let listed = self.avd_of_this(serial)?;
        let Some(port) = emulator_port(serial).filter(|_| listed.is_none()) else {
            return Ok(listed);
        };
        let listeners = self.world.listeners(port);
        let listeners = listeners.map_err(|error| CannotTell::Device {
            serial: serial.into(),
            message: format!("Cannot tell whether {serial} runs: {error}"),
        })?;
        if listeners.is_empty() {
            return Ok(None);
        }
        let emulator = self.identify(serial.into(), port)?;
        Ok(Some((emulator.avd, emulator.path)))
    }

    pub(crate) fn lists_port(&self, port: u16) -> Seen<bool> {
        Ok(self
            .emulators()?
            .iter()
            .any(|emulator| emulator_port(&emulator.serial) == Some(port)))
    }

    /// Whether anything runs the AVD folder at `path`, by any of `names`. Both adb and the
    /// list of processes have to say no.
    pub(crate) fn is_running(&self, path: &str, names: &HashSet<String>) -> Seen<bool> {
        let listed = self.emulators()?.iter().any(|emulator| {
            match (&emulator.path, &emulator.avd) {
                (Some(running), _) => running == path,
                // A deleted AVD that still runs is known only by its name.
                (None, Some(avd)) => names.contains(&name_key(avd)),
                (None, None) => false,
            }
        });
        Ok(listed
            || self
                .processes()?
                .iter()
                .any(|process| runs_any(process, names)))
    }

    pub(crate) fn matches(&self, identity: Identity) -> bool {
        matches!(self.world.look_up(identity.pid), Lookup::Running(process) if process.identity == identity)
    }

    pub(crate) fn group_members(&self, pgid: u64) -> Seen<Vec<u64>> {
        Ok(self
            .processes()?
            .iter()
            .filter(|process| process.pgid == pgid)
            .map(|process| process.pid)
            .collect())
    }

    /// The process that listens on the emulator's console port and runs one of `names`.
    pub(crate) fn emulator_process(&self, place: &Place, names: &HashSet<String>) -> Seen<Process> {
        let cannot = |message: String| CannotTell::Device {
            serial: place.serial.clone(),
            message,
        };
        let pids = self.world.listeners(console_port(place)).map_err(|error| {
            cannot(format!("Cannot tell what serves {}: {error}", place.serial))
        })?;
        let processes = self.processes()?;
        only(&pids)
            .and_then(|pid| processes.iter().find(|process| process.pid == pid))
            .filter(|process| runs_any(process, names))
            .and_then(|process| match self.world.look_up(process.pid) {
                Lookup::Running(process) => Some(process),
                Lookup::Gone | Lookup::Hidden => None,
            })
            .ok_or_else(|| {
                cannot(format!(
                    "Cannot tell which process serves {}. These listen on its port: {pids:?}.",
                    place.serial
                ))
            })
    }

    /// Whether this very process serves the emulator. If it does, that takes no list of all
    /// processes.
    pub(crate) fn is_served_by(
        &self,
        identity: Identity,
        place: &Place,
        names: &HashSet<String>,
    ) -> Seen<bool> {
        let listeners = self.world.listeners(console_port(place)).ok();
        if listeners.and_then(|pids| only(&pids)) == Some(identity.pid) && self.matches(identity) {
            return Ok(true);
        }
        Ok(self.emulator_process(place, names)?.identity == identity)
    }

    /// What an emulator is marked with, its boot ID and its connection to adb. The mark is read
    /// first, so that a restart in between shows. A missing boot ID does not hide the mark, which
    /// counts first.
    pub(crate) fn mark_and_boot(&self, serial: &str) -> Seen<(String, Seen<String>, u64)> {
        let command = format!("cat {MARKER} 2>/dev/null; echo {BETWEEN}; cat {BOOT_ID}");
        let output = self.world.shell(serial, &command);
        let output = output.map_err(|reason| CannotTell::Guest {
            serial: serial.into(),
            message: format!("Cannot read the lease marker: {reason}"),
        })?;
        let text = String::from_utf8_lossy(&output.stdout);
        let (mark, boot) = text.split_once(BETWEEN).unwrap_or((&text, ""));
        let boot = boot_id(serial, boot, output.exit_code);
        Ok((mark.trim().into(), boot, output.transport))
    }

    /// Changes each time Android starts, but not when a snapshot is loaded.
    pub(crate) fn guest_boot(&self, serial: &str) -> Seen<String> {
        let output = self.world.shell(serial, &format!("cat {BOOT_ID}"));
        let output = output.map_err(|reason| no_boot_id(serial, &reason))?;
        let text = String::from_utf8_lossy(&output.stdout);
        boot_id(serial, &text, output.exit_code)
    }

    /// Whether the emulator is still in this session: the same Android boot, in the same
    /// process. Asked only once the fleet can be seen, so what fails is the device.
    pub(crate) fn in_session(
        &self,
        record: &Record,
        names: &HashSet<String>,
        session: &Session,
    ) -> Seen<Option<Serving>> {
        let (Some(place), Some(boot)) = (record.place(), &session.boot_id) else {
            return Ok(None);
        };
        self.check_fleet()?;
        if !self.lists(&record.path, &place.serial)? {
            return Ok(None);
        }
        let process = self
            .emulator_process(place, names)
            .map_err(CannotTell::about_guest)?;
        let same = process.identity == session.process && self.guest_boot(&place.serial)? == *boot;
        Ok(same.then(|| Serving::on(place)))
    }

    /// Whether the emulator is served by the process of the record's session. This needs
    /// no answer from Android, so it works while that hangs.
    pub(crate) fn in_process_of_session(
        &self,
        record: &Record,
        names: &HashSet<String>,
    ) -> Seen<Option<Serving>> {
        let (Some(place), Some(session)) = (record.place(), record.session()) else {
            return Ok(None);
        };
        if !self.lists(&record.path, &place.serial)? {
            return Ok(None);
        }
        let process = self.emulator_process(place, names)?;
        Ok((process.identity == session.process).then(|| Serving::on(place)))
    }

    /// Whether anything of the launch still runs.
    pub(crate) fn is_launch_alive(&self, launch: &Launch) -> Seen<bool> {
        let Some(process) = launch.process else {
            return Ok(false);
        };
        Ok(launch.host_boot == self.host_boot()?
            && (self.matches(process.identity) || !self.group_members(process.pgid)?.is_empty()))
    }

    /// The emulator on the record's serial, if it came from the record's own launch.
    pub(crate) fn launched(
        &self,
        record: &Record,
        names: &HashSet<String>,
    ) -> Seen<Option<Serving>> {
        let (Some(place), Some(launch)) = (record.place(), record.launch()) else {
            return Ok(None);
        };
        self.launched_as(&record.path, place, launch, names)
    }

    /// As [`View::launched`], for a launch whose record may be gone.
    pub(crate) fn launched_as(
        &self,
        path: &str,
        place: &Place,
        launch: &Launch,
        names: &HashSet<String>,
    ) -> Seen<Option<Serving>> {
        let Some(launcher) = launch.process else {
            return Ok(None);
        };
        if !self.is_launch_alive(launch)? || !self.lists(path, &place.serial)? {
            return Ok(None);
        }
        let process = self.emulator_process(place, names)?;
        // Becoming another program keeps the process ID and start time, so the launcher
        // itself counts whatever it runs now.
        let ours = process.identity == launcher.identity
            || (process.pgid == launcher.pgid
                && process.path.as_deref() == Some(launch.qemu.path.as_ref())
                // An ID is reused only once its group is empty. If the launcher's now
                // belongs to another process, so does the group.
                && match self.world.look_up(launcher.identity.pid) {
                    Lookup::Gone => true,
                    Lookup::Hidden => false,
                    Lookup::Running(process) => process.identity == launcher.identity,
                });
        Ok(ours.then(|| Serving::on(place)))
    }
}

fn no_boot_id(serial: &str, reason: &str) -> CannotTell {
    CannotTell::Guest {
        serial: serial.into(),
        message: format!("Cannot read the boot ID of {serial}: {reason}"),
    }
}

fn boot_id(serial: &str, text: &str, exit_code: u8) -> Seen<String> {
    let id = text.trim();
    let is_valid = id.len() == 36
        && id
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f' | b'-'));
    if exit_code != 0 || !is_valid {
        return Err(no_boot_id(serial, "it gave none"));
    }
    Ok(id.into())
}

impl Serving {
    fn on(place: &Place) -> Self {
        Self {
            port: console_port(place),
        }
    }
}

/// Port 0, which nothing has, if the record does not name an emulator.
fn console_port(place: &Place) -> u16 {
    emulator_port(&place.serial).unwrap_or(0)
}

pub(crate) fn emulator_port(serial: &str) -> Option<u16> {
    serial.strip_prefix("emulator-")?.parse().ok()
}

/// The one process listed, however often, or `None` if there are others or none.
fn only(pids: &[u64]) -> Option<u64> {
    let first = *pids.first()?;
    pids.iter().all(|pid| *pid == first).then_some(first)
}

fn runs_any(process: &host::Listed, names: &HashSet<String>) -> bool {
    avd_arguments(&process.args)
        .iter()
        .any(|name| names.contains(&name_key(name)))
}

/// The AVDs named by `-avd NAME` or `@NAME`.
fn avd_arguments(args: &str) -> Vec<&str> {
    let words: Vec<&str> = args.split_whitespace().collect();
    words
        .iter()
        .enumerate()
        .filter_map(|(at, word)| {
            if *word == "-avd" {
                words.get(at + 1).copied()
            } else {
                word.strip_prefix('@').filter(|name| !name.is_empty())
            }
        })
        .collect()
}
