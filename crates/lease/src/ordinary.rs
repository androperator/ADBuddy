//! Starting and stopping emulators outside `acquire` and `release`: for people who need no
//! lease, and for a lease's holder whose emulator is down.

use std::time::Duration;

use serde::Serialize;

use crate::acquire::{in_use, port_busy};
use crate::avds;
use crate::boot::{Boot, LAST_LOCK_WAIT, POLL, Purpose, Start, Waited};
use crate::engine::{Engine, check_endpoint, expired};
use crate::error::Refusal;
use crate::fleet::{DeviceState, Fleet, GONE_WAIT, Held, Waivers};
use crate::host::Lookup;
use crate::records::{Identity, Kind, LeaseState, OrdinaryState, Place, Record, Session, name_key};
use crate::view::emulator_port;
use crate::{Code, Error, Result};

/// How long past its time limit a start may still hold the AVD if it died.
const GRACE: Duration = Duration::from_secs(60);

/// How Android begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// As after a power cut, with the data kept.
    Cold,
    /// Where the emulator last stopped, if it saved that.
    Quick,
    /// As new.
    Wipe,
}

#[derive(Clone, Debug)]
pub struct Request {
    pub avd: String,
    pub mode: Mode,
    /// Without a window or sound.
    pub headless: bool,
    /// Be content with an emulator that runs already.
    pub reuse: bool,
    /// The caller's lease on the AVD. Its emulator starts as leases have it.
    pub lease: Option<String>,
    /// Turn on Developer Options and USB debugging.
    pub developer_options: bool,
    pub boot_limit: Duration,
}

/// An emulator with Android up.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Running {
    pub avd: String,
    pub serial: String,
    /// Whether it was this call that started it.
    pub started: bool,
    /// Where the emulator writes its output, if this call started it.
    pub log: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Which {
    Avd(String),
    Serial(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Stopped {
    pub avd: String,
    pub serial: String,
    pub stopped: bool,
}

/// An emulator that ran already.
struct Found {
    avd: String,
    path: String,
    place: Place,
    process: Identity,
}

#[allow(
    clippy::large_enum_variant,
    reason = "there is one at a time, and only for a moment"
)]
enum Begun {
    Found(Found),
    Launched(String, Boot),
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Self::Cold => "cold",
            Self::Quick => "quick",
            Self::Wipe => "wipe",
        }
    }

    fn options(self, headless: bool) -> Vec<String> {
        let mut options = match self {
            Self::Cold => vec!["-no-snapshot-load"],
            Self::Quick => vec![],
            Self::Wipe => vec!["-wipe-data"],
        };
        // The crash reporter would leave the process group, by which a launch is known.
        options.extend(["-no-boot-anim", "-crash-report-mode", "disabled"]);
        if headless {
            options.extend(["-no-window", "-no-audio"]);
        }
        options.into_iter().map(str::to_owned).collect()
    }
}

impl Engine<'_> {
    /// Starts an AVD's emulator, and returns once Android on it is up.
    pub fn start_emulator(&self, request: &Request) -> Result<Running> {
        if let Some(lease) = &request.lease {
            return self.start_leased(request, lease);
        }
        match self.begin(request)? {
            Begun::Found(found) => self.join(&found, request),
            Begun::Launched(avd, boot) => match self.wait_for_boot(&boot, request.boot_limit) {
                Ok(waited) => self.hand_over(&avd, &boot, waited, request),
                Err(Error::Canceled) => Err(self.leave(&avd, &boot)),
                Err(error) => Err(about(error, &avd, &boot)),
            },
        }
    }

    fn begin(&self, request: &Request) -> Result<Begun> {
        let fleet = Fleet::open_unless_paused(self)?;
        let avd = avds::find(fleet.view.avds(), &request.avd)
            .cloned()
            .ok_or_else(|| no_avd(&request.avd))?;
        fleet.reconcile(&avd.path)?;
        fleet.check_conflict(&avd.path)?;
        let idle = fleet.held_of(&avd.path).pop();
        if let Some(held) = &idle
            && let Some(refusal) = in_use(&fleet, &avd.name, held)
        {
            return Err(refusal.into());
        }

        let refuse = |what: &str| {
            Refusal::new(Code::EmulatorAlreadyRunning, format!("{} {what}", avd.name))
                .with("avd", avd.name.clone())
        };
        if let Some(serial) = fleet.view.serials_of(&avd.path)?.into_iter().next() {
            if !request.reuse {
                return Err(refuse("is running already.").with("serial", serial).into());
            }
            let place = Place::on(emulator_port(&serial).unwrap_or(0));
            let process = fleet
                .view
                .emulator_process(&place, &fleet.names(&avd.path))?;
            // An idle one stays that until Android is known to be up.
            return Ok(Begun::Found(Found {
                avd: avd.name,
                path: avd.path,
                place,
                process: process.identity,
            }));
        }
        if fleet.is_running(&avd.path)? {
            let refusal = refuse("is starting or stopping. Try again in a minute.");
            return Err(refusal.with("retryable", true).into());
        }

        let Some(port) = fleet.find_port(None, idle.as_ref().map(|held| held.id.as_str()))? else {
            return Err(port_busy(None).with("retryable", true).into());
        };
        let options = request.mode.options(request.headless);
        let launch = self.plan_launch(&fleet, &avd.name, request.mode.name(), &options)?;
        let deadline = fleet.now().after(request.boot_limit + GRACE);
        let state = OrdinaryState::Booting { launch, deadline };
        let record = reservation(&fleet, &avd.name, &avd.path, Place::on(port), &idle, state)?;
        let held = fleet.file(record, idle)?;
        let boot = Boot::begin(held, Purpose::Unleased)
            .map_err(|error| Refusal::from(error).with("avd", avd.name.clone()))?;
        Ok(Begun::Launched(avd.name, boot))
    }

    /// Waits for an emulator that something else started.
    fn join(&self, found: &Found, request: &Request) -> Result<Running> {
        let serial = &found.place.serial;
        let end = self.world.elapsed() + request.boot_limit;
        while !self.is_android_up(serial) {
            let has_ended = match self.world.look_up(found.process.pid) {
                Lookup::Running(process) => process.identity != found.process,
                Lookup::Gone => true,
                Lookup::Hidden => false,
            };
            if has_ended {
                return Err(ended(&found.avd).with("serial", serial.clone()).into());
            }
            if self.world.elapsed() >= end {
                return Err(too_slow(&found.avd, serial).into());
            }
            self.pause(POLL)?;
        }

        let fleet = Fleet::open(self)?;
        let idle = unused(&fleet, &found.avd, &found.path)?;
        let is_same = fleet.view.lists(&found.path, serial)?
            && fleet
                .view
                .emulator_process(&found.place, &fleet.names(&found.path))?
                .identity
                == found.process;
        if !is_same {
            return Err(replaced(&found.avd, serial).into());
        }
        if let Some(idle) = idle {
            idle.let_run()?;
        }
        let running = Running {
            avd: found.avd.clone(),
            serial: serial.clone(),
            started: false,
            log: None,
        };
        self.set_up(running, request)
    }

    /// Ends the reservation of a start, and with it the start's say over the emulator.
    fn hand_over(
        &self,
        avd: &str,
        boot: &Boot,
        waited: Waited,
        request: &Request,
    ) -> Result<Running> {
        let serial = &boot.place.serial;
        let with_log = |refusal: Refusal| refusal.with("log", boot.launch.log.clone());
        // The reservation has to be dealt with even if adb is broken by now.
        let fleet = Fleet::open_without_adb(self)?;
        let problem = || match waited {
            Waited::Exited => ended(avd).with("exited", true),
            Waited::TimedOut => too_slow(avd, serial),
            Waited::Booted => Refusal::new(
                Code::EmulatorStartFailed,
                format!("Cannot tell whether {serial} is the emulator that was started."),
            )
            .with("avd", avd),
        };

        match boot.find(&fleet) {
            Some(held) if is_booting(&held) => {
                let (held, state) = held.classify()?;
                let is_cleared = match state {
                    Ok(DeviceState::OwnRegistered(_)) => {
                        held.let_run()?;
                        if waited != Waited::Booted {
                            return Err(with_log(too_slow(avd, serial)).into());
                        }
                        let running = Running {
                            avd: avd.into(),
                            serial: serial.clone(),
                            started: true,
                            log: Some(boot.launch.log.clone()),
                        };
                        return self.set_up(running, request);
                    }
                    Ok(DeviceState::Foreign(not_ours)) => {
                        held.disown(not_ours)?;
                        true
                    }
                    Ok(DeviceState::Absent) => {
                        match held.wait_until_gone(GONE_WAIT, Waivers::default()) {
                            Some(gone) => {
                                held.remove_gone(gone)?;
                                true
                            }
                            None => held.mark_failed("not confirmed gone").map(|_| false)?,
                        }
                    }
                    Ok(DeviceState::Ours(_) | DeviceState::OwnUnregistered) | Err(_) => held
                        .mark_failed("its emulator did not come up")
                        .map(|_| false)?,
                };
                let mut refusal = with_log(problem());
                if !is_cleared {
                    refusal = refusal.with("recover", true);
                }
                Err(refusal.into())
            }
            Some(held) => {
                // Someone else ends this start, and what they began is not undone.
                let mut refusal = Refusal::new(
                    Code::EmulatorStartFailed,
                    format!("{avd} was stopped while it started."),
                )
                .with("avd", avd);
                let gone = if held.is_stopping() {
                    let (stopping, gone) = held.mark_stopping()?.finish(GONE_WAIT)?;
                    gone.map(|gone| stopping.remove_gone(gone)).transpose()?
                } else {
                    None
                };
                if gone.is_none() {
                    refusal = refusal.with("recover", true);
                }
                Err(with_log(refusal).into())
            }
            // Anyone may end a reservation once adb lists the emulator.
            None => {
                let idle = unused(&fleet, avd, &boot.path)?;
                if boot.serving(&fleet)?.is_none() {
                    let refusal = if waited == Waited::Exited {
                        problem()
                    } else {
                        replaced(avd, serial)
                    };
                    return Err(with_log(refusal).into());
                }
                if waited != Waited::Booted {
                    return Err(with_log(problem()).into());
                }
                if let Some(idle) = idle {
                    idle.let_run()?;
                }
                let running = Running {
                    avd: avd.into(),
                    serial: serial.clone(),
                    started: true,
                    log: Some(boot.launch.log.clone()),
                };
                self.set_up(running, request)
            }
        }
    }

    /// Changes settings on an emulator that was just found to be the right one. The lock is
    /// still held, so it is not someone else's yet.
    fn set_up(&self, running: Running, request: &Request) -> Result<Running> {
        const COMMAND: &str = "settings put global development_settings_enabled 1 && \
                               settings put global adb_enabled 1";
        if !request.developer_options {
            return Ok(running);
        }
        let problem = match self.world.shell(&running.serial, COMMAND) {
            Ok(output) if output.exit_code == 0 => return Ok(running),
            Ok(output) => format!("it ended with status {}", output.exit_code),
            Err(problem) => problem,
        };
        let refusal = Refusal::new(
            Code::EmulatorSetupFailed,
            format!(
                "{} runs, but Developer Options could not be turned on: {problem}",
                running.avd
            ),
        )
        .with("avd", running.avd)
        .with("serial", running.serial)
        .with("started", running.started);
        Err(match running.log {
            Some(log) => refusal.with("log", log),
            None => refusal,
        }
        .into())
    }

    /// The caller canceled, but the emulator goes on. If it is up already, its reservation
    /// ends here. Otherwise that is for whoever comes next.
    fn leave(&self, avd: &str, boot: &Boot) -> Error {
        let engine = Engine {
            world: self.world,
            store: self.store.clone(),
            cancel: None,
        };
        // If this fails, the reservation runs out by itself.
        let _ = Fleet::open_within(LAST_LOCK_WAIT, &engine).and_then(|fleet| {
            if let Some(held) = boot.find(&fleet).filter(is_booting)
                && let (held, Ok(DeviceState::OwnRegistered(_))) = held.classify()?
            {
                held.let_run()?;
            }
            Ok(())
        });
        let message = format!("Canceled, but the emulator for {avd} is still starting.");
        about(Refusal::new(Code::Canceled, message).into(), avd, boot)
    }

    fn start_leased(&self, request: &Request, lease: &str) -> Result<Running> {
        let start = Start {
            boot_limit: request.boot_limit,
            ..Start::default()
        };
        let options = start.emulator_options()?;
        // One section decides and launches, so that no other start of this lease can come
        // in between.
        let boot = {
            let fleet = Fleet::open_unless_paused(self)?;
            let (held, terms) = fleet.lease(lease)?;
            if terms.expires_at <= fleet.now()
                && let Some(place) = held.place()
            {
                return Err(expired(lease, place).into());
            }
            check_endpoint(&fleet, &held)?;
            fleet.reconcile(&held.path)?;
            fleet.check_conflict(&held.path)?;
            let (held, _) = fleet.lease(lease)?;
            // Not the names on record: an AVD that is gone cannot start.
            let names = fleet.view.aliases(&held.path);
            if !names.contains(&name_key(&request.avd)) {
                return Err(Refusal::new(
                    Code::LeaseWrongDevice,
                    format!("Lease {lease} is for {}.", held.avd),
                )
                .with("lease", lease)
                .with("avd", held.avd.clone())
                .into());
            }
            let (held, state) = held.classify()?;
            let state = state.map_err(|cannot| cannot.refusal().with("lease", lease))?;
            let is_booting = matches!(
                held.kind,
                Kind::Lease {
                    state: LeaseState::Booting { .. },
                    ..
                }
            );
            match state {
                DeviceState::Ours(_) if is_ready(&held) => {
                    let running = Running {
                        avd: held.avd.clone(),
                        serial: held.place().map(|it| it.serial.clone()).unwrap_or_default(),
                        started: false,
                        log: None,
                    };
                    return self.set_up_leased(&fleet, lease, running, request);
                }
                DeviceState::Ours(_) | DeviceState::OwnRegistered(_) => {
                    return Err(not_ready(lease, &held).into());
                }
                DeviceState::OwnUnregistered if is_booting => {
                    return Err(not_ready(lease, &held).into());
                }
                DeviceState::OwnUnregistered | DeviceState::Foreign(_) | DeviceState::Absent => {}
            }
            self.start_again(&fleet, lease, &options)?
        };
        let ready = self.finish_boot(&boot, request.boot_limit)?;

        let running = Running {
            avd: ready.avd,
            serial: ready.serial,
            started: true,
            log: ready.launch.map(|launch| launch.log),
        };
        if !request.developer_options {
            return Ok(running);
        }
        self.set_up_leased(&Fleet::open(self)?, lease, running, request)
    }

    fn set_up_leased(
        &self,
        fleet: &Fleet,
        lease: &str,
        running: Running,
        request: &Request,
    ) -> Result<Running> {
        if request.developer_options {
            self.check_in(fleet, lease, Some(&running.serial), &[])?;
        }
        self.set_up(running, request)
    }

    /// Stops an emulator that nobody has leased.
    pub fn stop_emulator(&self, which: &Which) -> Result<Stopped> {
        let fleet = Fleet::open_unless_paused(self)?;
        let (path, serial) = match which {
            Which::Avd(name) => {
                let avd = avds::find(fleet.view.avds(), name).ok_or_else(|| no_avd(name))?;
                (avd.path.clone(), None)
            }
            Which::Serial(serial) => (avd_on(&fleet, serial)?, Some(serial)),
        };
        fleet.reconcile(&path)?;
        fleet.check_conflict(&path)?;
        // The name as this Mac has it, not as the emulator's console spells it.
        let avds = fleet.view.avds();
        let avd = avds.iter().find(|avd| avd.path == path);
        let avd = avd.map(|avd| avd.name.clone()).unwrap_or_default();
        let found = fleet.held_of(&path).pop();
        if let Some(refusal) = found.as_ref().and_then(|held| in_use(&fleet, &avd, held)) {
            return Err(refusal.into());
        }
        let serials = fleet.view.serials_of(&path)?;
        let serial = serial.or(serials.first()).filter(|it| serials.contains(it));
        let Some(serial) = serial else {
            let is_running = fleet.is_running(&path)?;
            let what = if is_running {
                "is starting or stopping. Try again in a minute."
            } else {
                "is not running."
            };
            let refusal = Refusal::new(Code::EmulatorNotRunning, format!("{avd} {what}"));
            return Err(refusal
                .with("avd", avd)
                .with("retryable", is_running)
                .into());
        };

        // Which process it is has to be known before anything is written.
        let place = Place::on(emulator_port(serial).unwrap_or(0));
        let process = fleet.view.emulator_process(&place, &fleet.names(&path))?;
        let state = OrdinaryState::Stopping {
            session: Some(Session {
                boot_id: fleet.view.guest_boot(serial).ok(),
                process: process.identity,
            }),
            launch: None,
            since: fleet.now(),
        };
        let record = reservation(&fleet, &avd, &path, place, &found, state)?;
        let stopping = fleet.file(record, found)?.mark_stopping()?;
        let (stopping, Some(gone)) = stopping.finish(GONE_WAIT)? else {
            return Err(Refusal::new(
                Code::LeaseNotGone,
                format!("{avd} was told to stop, but may still be running."),
            )
            .with("avd", avd)
            .with("serial", serial.clone())
            .with("recover", true)
            .into());
        };
        stopping.remove_gone(gone)?;
        Ok(Stopped {
            avd,
            serial: serial.clone(),
            stopped: true,
        })
    }
}

fn reservation(
    fleet: &Fleet,
    avd: &str,
    path: &str,
    place: Place,
    replaced: &Option<Held>,
    state: OrdinaryState,
) -> Result<Record> {
    let now = fleet.now();
    Ok(Record {
        id: format!("res-{}", fleet.random_hex()?),
        avd: avd.into(),
        path: path.into(),
        endpoint: fleet.engine.world.endpoint(),
        note: None,
        created_at: now,
        updated_at: now,
        kind: Kind::Ordinary {
            place,
            replaces: replaced.as_ref().map(|held| held.id.clone()),
            state,
        },
    })
}

/// Makes sure that nobody has the AVD. Returns an idle record that is about to end.
fn unused<'s>(fleet: &'s Fleet<'s>, avd: &str, path: &str) -> Result<Option<Held<'s>>> {
    fleet.check_conflict(path)?;
    let Some(held) = fleet.held_of(path).pop() else {
        return Ok(None);
    };
    match in_use(fleet, avd, &held) {
        Some(refusal) => Err(refusal.into()),
        None => Ok(Some(held)),
    }
}

/// The folder of the AVD that an emulator runs.
fn avd_on(fleet: &Fleet, serial: &str) -> Result<String> {
    let refuse =
        |code, what: &str| Refusal::new(code, format!("{serial} {what}")).with("serial", serial);
    match fleet.view.avd_of(serial)? {
        Some((_, Some(path))) => Ok(path),
        Some((Some(name), None)) => {
            let refusal = refuse(
                Code::EmulatorUnknownAvd,
                &format!("runs {name}, which is not an AVD of this computer."),
            );
            Err(refusal.with("avd", name).into())
        }
        Some((None, None)) => {
            Err(refuse(Code::EmulatorUnknownAvd, "is not an emulator with an AVD.").into())
        }
        None => Err(refuse(Code::EmulatorNotRunning, "is not a running emulator.").into()),
    }
}

fn is_booting(held: &Held) -> bool {
    matches!(
        held.kind,
        Kind::Ordinary {
            state: OrdinaryState::Booting { .. },
            ..
        }
    )
}

fn is_ready(held: &Held) -> bool {
    matches!(
        held.kind,
        Kind::Lease {
            state: LeaseState::Ready { .. },
            ..
        }
    )
}

fn not_ready(lease: &str, held: &Held) -> Refusal {
    let (_, state) = held.labels();
    Refusal::new(Code::LeaseNotReady, format!("Lease {lease} is {state}."))
        .with("lease", lease)
        .with("state", state)
}

fn no_avd(name: &str) -> Refusal {
    Refusal::new(
        Code::EmulatorNotFound,
        format!("This Mac has no AVD named {name}."),
    )
    .with("avd", name)
}

fn ended(avd: &str) -> Refusal {
    Refusal::new(
        Code::EmulatorStartFailed,
        format!("The emulator for {avd} ended before Android was up."),
    )
    .with("avd", avd)
}

/// It may still come up.
fn too_slow(avd: &str, serial: &str) -> Refusal {
    Refusal::new(
        Code::EmulatorBootTimeout,
        format!("Android on {avd} was not up in time."),
    )
    .with("avd", avd)
    .with("serial", serial)
}

fn replaced(avd: &str, serial: &str) -> Refusal {
    Refusal::new(
        Code::EmulatorStartFailed,
        format!("{serial} does not run the emulator for {avd} any more that this waited for."),
    )
    .with("avd", avd)
    .with("serial", serial)
}

/// The caller has an emulator to deal with, and may not know its serial yet.
fn about(error: Error, avd: &str, boot: &Boot) -> Error {
    Refusal::from(error)
        .with("avd", avd)
        .with("serial", boot.place.serial.clone())
        .with("log", boot.launch.log.clone())
        .into()
}
