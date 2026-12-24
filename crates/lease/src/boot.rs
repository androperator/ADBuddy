//! Starting a lease's emulator, and waiting for it without holding the lock.
//!
//! While nobody holds the lock, anyone may change the record. So a [`Boot`] only remembers
//! which launch of which lease it waits for, and each time the lock is taken, the record is
//! read again.

use std::time::Duration;

use serde::Serialize;

use crate::acquire::port_busy;
use crate::engine::{Ended, Engine, Expiry, check_endpoint, end_emulator, expired};
use crate::error::Refusal;
use crate::fleet::{
    DeviceState, Fleet, GONE_WAIT, Held, MARKER, Started, Waivers, name_lease, not_found,
};
use crate::records::{Binary, Kind, Launch, Phase, Place, Session};
use crate::view::{CannotTell, Seen, Serving, View};
use crate::{Code, Error, Result};

pub(crate) const POLL: Duration = Duration::from_secs(3);
/// How long someone who canceled still waits, to note that on the record.
pub(crate) const LAST_LOCK_WAIT: Duration = Duration::from_secs(5);

/// How to start an emulator.
#[derive(Clone, Debug)]
pub struct Start {
    pub window: bool,
    pub audio: bool,
    /// More options for the emulator, from a short list.
    pub options: Vec<String>,
    pub boot_limit: Duration,
}

impl Default for Start {
    fn default() -> Self {
        Self {
            window: false,
            audio: false,
            options: Vec::new(),
            boot_limit: Duration::from_secs(180),
        }
    }
}

impl Start {
    /// Any other option could undo what leases depend on, such as the port or the AVD.
    pub(crate) fn emulator_options(&self) -> Result<Vec<String>> {
        const WITH_VALUE: [&str; 8] = [
            "-gpu",
            "-memory",
            "-cores",
            "-camera-back",
            "-camera-front",
            "-netdelay",
            "-netspeed",
            "-feature",
        ];
        const ALONE: [&str; 4] = ["-no-window", "-no-audio", "-no-boot-anim", "-verbose"];
        let mut rest = self.options.iter().map(String::as_str);
        while let Some(option) = rest.next() {
            let is_allowed = ALONE.contains(&option)
                || (WITH_VALUE.contains(&option)
                    && rest.next().is_some_and(|value| !value.starts_with('-')));
            if !is_allowed {
                return Err(Refusal::new(
                    Code::LeaseOptionRefused,
                    format!("The emulator option {option} cannot be used here."),
                )
                .with("option", option)
                .into());
            }
        }
        // Every holder gets a fresh boot. The crash reporter would leave the process group,
        // by which a launch is known.
        let mut options = vec!["-no-snapshot", "-crash-report-mode", "disabled"];
        if !self.window {
            options.push("-no-window");
        }
        if !self.audio {
            options.push("-no-audio");
        }
        options.extend(self.options.iter().map(String::as_str));
        Ok(options.into_iter().map(str::to_owned).collect())
    }
}

/// A lease whose emulator is up and confirmed to be its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Ready {
    pub lease: String,
    pub avd: String,
    pub serial: String,
    #[serde(flatten)]
    pub expires: Expiry,
    /// `None` if something else started the emulator.
    pub launch: Option<Launched>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Launched {
    pub id: String,
    pub pid: u64,
    pub log: String,
}

impl Ready {
    /// Fails if the lease ran out meanwhile. It is still there to be renewed.
    pub(crate) fn of(fleet: &Fleet, held: &Held) -> Result<Self> {
        let Kind::Lease {
            place,
            terms,
            launch,
            ..
        } = &held.kind
        else {
            return Err(not_found(&held.id).into());
        };
        if terms.expires_at <= fleet.now() {
            return Err(Refusal::new(
                Code::LeaseExpired,
                format!(
                    "Lease {} expired before {} was ready. Renew it.",
                    held.id, held.avd
                ),
            )
            .with("lease", held.id.clone())
            .with("serial", place.serial.clone())
            .into());
        }
        Ok(Self {
            lease: held.id.clone(),
            avd: held.avd.clone(),
            serial: place.serial.clone(),
            expires: Expiry::new(terms.expires_at, fleet.now()),
            launch: launch.as_ref().and_then(|launch| {
                Some(Launched {
                    id: launch.id.clone(),
                    pid: launch.process?.identity.pid,
                    log: launch.log.clone(),
                })
            }),
        })
    }
}

/// What an emulator is started for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    NewLease,
    /// The lease was there before, so it outlives a failure.
    Restart,
    /// The record only reserves the AVD. Once adb lists the emulator, anyone may remove it.
    Unleased,
}

/// One launch of one record, to wait for.
pub(crate) struct Boot {
    /// The record's ID.
    pub(crate) id: String,
    pub(crate) path: String,
    pub(crate) place: Place,
    pub(crate) launch: Launch,
    purpose: Purpose,
}

impl Boot {
    /// Starts the emulator of a record that plans a launch.
    pub(crate) fn begin(held: Held, purpose: Purpose) -> Result<Self> {
        let (Some(place), Some(launch)) = (held.place(), held.launch()) else {
            return Err(not_found(&held.id).into());
        };
        let mut boot = Self {
            id: held.id.clone(),
            path: held.path.clone(),
            place: place.clone(),
            launch: launch.clone(),
            purpose,
        };
        // Even if noting it on the record fails, the emulator may run.
        match held.start().map_err(|error| boot.name_lease(error))? {
            Started::Launched(held) => {
                if let Some(launch) = held.launch() {
                    boot.launch = launch.clone();
                }
                Ok(boot)
            }
            Started::Refused(held, gone, error) => {
                let is_kept = if purpose == Purpose::Restart {
                    let _ = held.mark_failed("its launch failed");
                    true
                } else {
                    held.remove_gone(gone).is_err()
                };
                Err(if is_kept {
                    boot.name_lease(error)
                } else {
                    error
                })
            }
        }
    }

    pub(crate) fn name_lease(&self, error: Error) -> Error {
        if self.purpose == Purpose::Unleased {
            // Its reservation is of no use to the caller, but the emulator may run.
            return Refusal::from(error)
                .with("serial", self.place.serial.clone())
                .with("log", self.launch.log.clone())
                .into();
        }
        name_lease(error, &self.id, Some(&self.launch.log))
    }

    /// The record, if it is still about this launch.
    pub(crate) fn find<'s>(&self, fleet: &'s Fleet<'s>) -> Option<Held<'s>> {
        fleet
            .hold(&self.id)
            .filter(|held| held.launch().is_some_and(|it| it.id == self.launch.id))
    }

    fn hold<'s>(&self, fleet: &'s Fleet<'s>) -> Result<Held<'s>> {
        self.find(fleet).ok_or_else(|| {
            Refusal::new(
                Code::LeaseNotFound,
                format!(
                    "Someone else ended or restarted lease {} during its boot.",
                    self.id
                ),
            )
            .with("lease", self.id.clone())
            .into()
        })
    }

    /// The emulator of this launch, if adb lists it. This needs no record.
    pub(crate) fn serving(&self, fleet: &Fleet) -> Seen<Option<Serving>> {
        let names = fleet.names(&self.path);
        fleet
            .view
            .launched_as(&self.path, &self.place, &self.launch, &names)
    }

    fn is_registered(&self, fleet: &Fleet) -> Result<bool> {
        if self.purpose == Purpose::Unleased && self.find(fleet).is_none() {
            return Ok(self.serving(fleet)?.is_some());
        }
        // This also notes it on the record.
        let (held, _) = self.hold(fleet)?.classify()?;
        Ok(held.launch().is_some_and(|launch| launch.registered))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Waited {
    Booted,
    TimedOut,
    Exited,
}

impl Engine<'_> {
    /// Stops the lease's emulator and boots it again. The way out when Android on it hangs.
    pub fn restart(&self, lease: &str, start: &Start) -> Result<Ready> {
        let options = start.emulator_options()?;
        let boot = self.start_again(&Fleet::open_unless_paused(self)?, lease, &options)?;
        self.finish_boot(&boot, start.boot_limit)
    }

    pub(crate) fn start_again(
        &self,
        fleet: &Fleet,
        lease: &str,
        options: &[String],
    ) -> Result<Boot> {
        let (held, terms) = fleet.lease(lease)?;
        if terms.expires_at <= fleet.now()
            && let Some(place) = held.place()
        {
            return Err(expired(lease, place).into());
        }
        check_endpoint(fleet, &held)?;
        let path = held.path.clone();
        fleet.reconcile(&path)?;
        fleet.check_conflict(&path)?;
        // Before anything is stopped: a launch that cannot be planned must cost nothing.
        let (held, _) = fleet.lease(lease)?;
        let launch = self.plan_launch(fleet, &held.avd, "lease", options)?;
        let (held, state) = held.classify()?;
        let (held, gone) = match end_emulator(held, state)? {
            Ended::Stopped(held, gone) => (held, gone),
            Ended::WasGone(held, gone) => {
                // To make sure of that took time, and nothing has happened yet.
                self.refuse_if_canceled()?;
                (held, gone)
            }
            Ended::NotOurs(held, _) => {
                return Err(Refusal::new(
                    Code::LeaseWrongDevice,
                    format!("Something else runs {} now.", held.avd),
                )
                .with("lease", lease)
                .into());
            }
        };
        let last = held.place().map(|place| place.port as u16);
        let mut port = fleet.find_port(last, Some(lease))?;
        if port.is_none() && !terms.pinned {
            port = fleet.find_port(None, Some(lease))?;
        }
        let Some(port) = port else {
            let busy = port_busy(last.filter(|_| terms.pinned));
            return Err(busy.with("lease", lease).with("retryable", true).into());
        };
        Boot::begin(held.plan_again(gone, port, launch)?, Purpose::Restart)
    }

    pub(crate) fn plan_launch(
        &self,
        fleet: &Fleet,
        avd: &str,
        mode: &str,
        options: &[String],
    ) -> Result<Launch> {
        let (launcher, qemu) = self.world.emulator_programs(options)?;
        let binary = |path: String| {
            let sha256 = self.world.sha256(&path).map_err(Error::CannotTell)?;
            Ok::<_, Error>(Binary { path, sha256 })
        };
        let id = fleet.random_hex()?;
        let launch = Launch {
            mode: mode.into(),
            process: None,
            host_boot: fleet.view.host_boot()?,
            launcher: binary(launcher)?,
            qemu: binary(qemu)?,
            options: options.to_vec(),
            log: self.store.log_file(avd, &id).to_string_lossy().into_owned(),
            phase: Phase::Intent,
            registered: false,
            id,
        };
        // It takes a moment to read the programs, and nothing has happened yet.
        self.refuse_if_canceled()?;
        Ok(launch)
    }

    /// Waits for Android to be up, and makes the lease ready. If that fails, the emulator
    /// is stopped, or the lease says what is left.
    pub(crate) fn finish_boot(&self, boot: &Boot, limit: Duration) -> Result<Ready> {
        let done = self.wait_for_boot(boot, limit).and_then(|waited| {
            if waited == Waited::Booted {
                self.confirm_boot(boot)
            } else {
                Err(self.give_up(boot, waited)?)
            }
        });
        match done {
            Err(Error::Canceled) => Err(boot.name_lease(self.abandon(boot))),
            Err(error) => Err(boot.name_lease(error)),
            done => done,
        }
    }

    pub(crate) fn wait_for_boot(&self, boot: &Boot, limit: Duration) -> Result<Waited> {
        let end = self.world.elapsed().saturating_add(limit);
        let mut is_registered = false;
        let mut missed = 0;
        loop {
            if or_not_yet(self.is_up(boot, &mut is_registered))? {
                return Ok(Waited::Booted);
            }
            // A single look can miss it, so it takes two in a row, and then one with the
            // lock.
            let alive = View::new(self.world).and_then(|view| view.is_launch_alive(&boot.launch));
            missed = if alive == Ok(false) { missed + 1 } else { 0 };
            if missed == 2 {
                missed = 0;
                if or_not_yet(self.has_exited(boot))? {
                    return Ok(Waited::Exited);
                }
            }
            if self.world.elapsed() >= end {
                return Ok(Waited::TimedOut);
            }
            self.pause(POLL)?;
        }
    }

    fn is_up(&self, boot: &Boot, is_registered: &mut bool) -> Result<bool> {
        let serial = &boot.place.serial;
        match View::new(self.world)?.lists(&boot.path, serial) {
            Ok(true) => {}
            Ok(false) => return Ok(false),
            Err(CannotTell::Fleet(_)) => {
                // The ADB server may have ended, and nobody else may start another.
                self.world.prepare(self.cancel)?;
                return Ok(false);
            }
            Err(cannot) => return Err(cannot.into()),
        }
        if !*is_registered {
            *is_registered = boot.is_registered(&Fleet::open(self)?)?;
        }
        Ok(*is_registered && self.is_android_up(serial))
    }

    pub(crate) fn is_android_up(&self, serial: &str) -> bool {
        let output = self.world.shell(serial, "getprop sys.boot_completed");
        output.is_ok_and(|output| output.exit_code == 0 && output.stdout.trim_ascii() == b"1")
    }

    fn has_exited(&self, boot: &Boot) -> Result<bool> {
        let fleet = Fleet::open(self)?;
        Ok(!fleet.view.is_launch_alive(&boot.launch)? && !fleet.is_running(&boot.path)?)
    }

    fn confirm_boot(&self, boot: &Boot) -> Result<Ready> {
        // The lease has to be dealt with even if adb is broken by now.
        let fleet = Fleet::open_without_adb(self)?;
        let held = boot.hold(&fleet)?;
        if !held.is_booting() {
            // Someone took over, and what they began is not undone.
            let (_, state) = held.labels();
            if held.is_stopping()
                && let (stopping, Some(gone)) = held.mark_stopping()?.finish(GONE_WAIT)?
            {
                stopping.remove_gone(gone)?;
            }
            return Err(Refusal::new(
                Code::LeaseNotReady,
                format!("Lease {} is {state} since its boot.", boot.id),
            )
            .with("lease", boot.id.clone())
            .with("state", state)
            .into());
        }
        let (held, state) = held.classify()?;
        let session = match state {
            Ok(DeviceState::OwnRegistered(_)) => fleet.confirm(&boot.path, &boot.place, &boot.id),
            Ok(_) => Err(Refusal::new(
                Code::LeaseBootUnconfirmed,
                format!("{} is not this lease's emulator.", boot.place.serial),
            )),
            Err(cannot) => Err(Refusal::new(
                Code::LeaseBootUnconfirmed,
                cannot.refusal().message,
            )),
        };
        match session {
            Ok(session) => Ready::of(&fleet, &held.mark_ready(session)?),
            Err(refusal) => {
                held.mark_failed(&refusal.message)?;
                Err(refusal.with("lease", boot.id.clone()).into())
            }
        }
    }

    /// Deals with an emulator that did not boot. Returns the error to fail with.
    fn give_up(&self, boot: &Boot, waited: Waited) -> Result<Error> {
        // The lease has to be dealt with even if adb is broken by now.
        let fleet = Fleet::open_without_adb(self)?;
        let held = boot.hold(&fleet)?;
        let avd = held.avd.clone();
        let exited = waited == Waited::Exited;
        let (code, message) = if exited {
            let message = format!("The emulator for {avd} ended before Android was up.");
            (Code::EmulatorStartFailed, message)
        } else {
            let message = format!("Android on {avd} was not up in time.");
            (Code::EmulatorBootTimeout, message)
        };
        let failed = |may_be_left: bool| {
            let mut refusal = Refusal::new(code, &message)
                .with("lease", boot.id.clone())
                .with("avd", avd.clone())
                .with("leaseKept", fleet.hold(&boot.id).is_some())
                .with("log", boot.launch.log.clone());
            if exited {
                refusal = refusal.with("exited", true);
            }
            if may_be_left {
                refusal = refusal.with("recover", true);
            }
            Ok(refusal.into())
        };
        if !held.is_booting() {
            // Someone took over. What they left may be a launch that only `recover` clears.
            let held = if held.is_stopping() {
                let (stopping, gone) = held.mark_stopping()?.finish(GONE_WAIT)?;
                match gone {
                    Some(gone) => {
                        stopping.remove_gone(gone)?;
                        return failed(false);
                    }
                    None => return failed(!stopping.launch().is_some_and(|it| it.registered)),
                }
            } else {
                held
            };
            let is_gone = held
                .wait_until_gone(Duration::ZERO, Waivers::default())
                .is_some();
            return failed(!is_gone && !held.launch().is_some_and(|it| it.registered));
        }

        let note = if exited {
            "the emulator ended during its boot"
        } else {
            "the boot took too long"
        };
        let (held, state) = held.classify()?;
        let ended = match state {
            Ok(DeviceState::OwnRegistered(serving)) => {
                let (stopping, gone) = held.stop(serving, GONE_WAIT)?;
                let Some(gone) = gone else {
                    return Ok(Refusal::new(
                        Code::LeaseNotGone,
                        format!("{message} It was told to stop, but may still be running."),
                    )
                    .with("lease", boot.id.clone())
                    .with("avd", avd.clone())
                    .with("log", boot.launch.log.clone())
                    .with("recover", true)
                    .into());
                };
                Ended::Stopped(stopping.over(&gone), gone)
            }
            Ok(DeviceState::Foreign(not_ours)) => Ended::NotOurs(held, not_ours),
            Ok(DeviceState::Absent) => match held.wait_until_gone(GONE_WAIT, Waivers::default()) {
                Some(gone) => Ended::WasGone(held, gone),
                None => {
                    held.mark_failed(note)?;
                    return failed(true);
                }
            },
            Ok(DeviceState::Ours(_) | DeviceState::OwnUnregistered) | Err(_) => {
                held.mark_failed(note)?;
                return failed(true);
            }
        };
        match ended {
            Ended::Stopped(held, _) | Ended::WasGone(held, _) | Ended::NotOurs(held, _)
                if boot.purpose == Purpose::Restart =>
            {
                held.mark_failed(note)?;
            }
            Ended::Stopped(held, gone) | Ended::WasGone(held, gone) => held.remove_gone(gone)?,
            Ended::NotOurs(held, not_ours) => held.disown(not_ours)?,
        }
        failed(false)
    }

    /// The caller canceled, but the emulator goes on. Notes that, if it can be done soon,
    /// and returns the error to fail with.
    fn abandon(&self, boot: &Boot) -> Error {
        let engine = Engine {
            world: self.world,
            store: self.store.clone(),
            cancel: None,
        };
        let noted = Fleet::open_within(LAST_LOCK_WAIT, &engine).and_then(|fleet| {
            let held = boot.hold(&fleet)?;
            if held.is_booting() {
                held.mark_failed("canceled during its boot")?;
            }
            Ok(())
        });
        let state = match noted {
            Err(error) if error.code() == Code::LeaseNotFound => return Error::Canceled,
            Err(_) => "is still marked as booting",
            Ok(()) => "is kept",
        };
        Refusal::new(
            Code::Canceled,
            format!(
                "Canceled, but the emulator may go on. Lease {} {state}. Release it with a stop.",
                boot.id
            ),
        )
        .with("lease", boot.id.clone())
        .with("leaseKept", true)
        .into()
    }

    /// Sleeps outside the lock, unless the caller cancels.
    pub(crate) fn pause(&self, time: Duration) -> Result<()> {
        const STEP: Duration = Duration::from_millis(250);
        let mut left = time;
        while !left.is_zero() {
            self.refuse_if_canceled()?;
            let step = left.min(STEP);
            self.world.sleep(step);
            left -= step;
        }
        Ok(())
    }
}

/// While an emulator starts, questions about it often have no answer yet, and the lock may
/// be busy. The ADB server may also be away for a moment, and there may be no `adb` to start
/// another: one that ran was enough so far.
fn or_not_yet(answer: Result<bool>) -> Result<bool> {
    match answer {
        Err(error)
            if matches!(
                error.code(),
                Code::AdbQueryFailed
                    | Code::AdbNotFound
                    | Code::AdbInvalid
                    | Code::LeaseBootUnconfirmed
                    | Code::LeaseLockTimeout
            ) =>
        {
            Ok(false)
        }
        answer => answer,
    }
}

impl Fleet<'_> {
    /// Marks the emulator on this port for a lease, and finds out which boot it is in, all
    /// in one Android boot.
    pub(crate) fn confirm(
        &self,
        path: &str,
        place: &Place,
        lease: &str,
    ) -> std::result::Result<Session, Refusal> {
        let serial = &place.serial;
        let refuse =
            |code, message: String| Refusal::new(code, message).with("serial", serial.clone());
        // Whatever cannot be known here leaves the same doubt.
        let unsure = |message| refuse(Code::LeaseBootUnconfirmed, message);
        let cannot_tell = |cannot: CannotTell| unsure(cannot.refusal().message);
        let view = &self.view;
        if !view.lists(path, serial).map_err(cannot_tell)? {
            let message = format!("{serial} is not listed by adb, or runs another AVD.");
            return Err(unsure(message));
        }
        let before = view.guest_boot(serial).map_err(cannot_tell)?;
        let command = format!("echo {lease} > {MARKER} && cat {MARKER}");
        let output = self.engine.world.shell(serial, &command);
        let is_written = output.is_ok_and(|output| {
            output.exit_code == 0 && output.stdout.trim_ascii() == lease.as_bytes()
        });
        if !is_written {
            let message = format!("Cannot write the lease marker on {serial}.");
            return Err(refuse(Code::LeaseMarkerFailed, message));
        }
        let boot_id = view.guest_boot(serial).map_err(cannot_tell)?;
        if boot_id != before {
            return Err(unsure(format!("{serial} restarted just now. Try again.")));
        }
        let process = view
            .emulator_process(place, &self.names(path))
            .map_err(cannot_tell)?;
        Ok(Session {
            boot_id: Some(boot_id),
            process: process.identity,
        })
    }
}
