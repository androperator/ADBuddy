//! One lock section: the records, and the only ways to change them.
//!
//! The rules that keep two people off one emulator are built into the types here:
//!
//! - [`Held`] is a record under the lock. It cannot outlive the section, so nothing read
//!   before a wait is acted on after it.
//! - A stop can be sent only for a record already marked as [`Stopping`], and only to an
//!   emulator just found to be the record's own ([`Serving`]).
//! - A record goes away only with proof: its emulator is [`Gone`], or is [`NotOurs`].
//! - A question without an answer is a [`CannotTell`], never a "no".

use std::cell::{Ref, RefCell};
use std::collections::HashSet;
use std::ops::Deref;
use std::path::PathBuf;
use std::time::Duration;

use crate::containment;
use crate::engine::{Engine, why_ended};
use crate::error::Refusal;
use crate::launch::{Journal, Outcome};
use crate::records::{
    Kind, Launch, LaunchProcess, LeaseState, OrdinaryState, Phase, Place, Record, Session, Terms,
    name_key,
};
use crate::store::{Corrupt, LOCK_WAIT, Records, Section, Stored};
use crate::time::Time;
use crate::view::{CannotTell, Seen, Serving, View, emulator_port};
use crate::{Code, Error, Result};

/// Where the holder's lease ID is kept on the device.
pub(crate) const MARKER: &str = "/data/local/tmp/androperator-lease";

/// How long to wait for a stopped emulator to be gone.
pub(crate) const GONE_WAIT: Duration = Duration::from_secs(30);
const GONE_POLL: Duration = Duration::from_secs(1);

/// After this long, a stop that never finished no longer protects its lease.
const STUCK: Duration = Duration::from_secs(5 * 60);

pub(crate) struct Fleet<'a> {
    pub(crate) engine: &'a Engine<'a>,
    pub(crate) view: View<'a>,
    lock: Section<'a>,
    records: RefCell<Records<Record>>,
}

/// Proof that nothing of a record's emulator is left.
#[derive(Debug)]
pub(crate) struct Gone(());

/// Proof that the emulator running a record's AVD is not the record's.
#[derive(Debug)]
pub(crate) struct NotOurs(());

/// Proof that an SDK command has ended.
#[derive(Debug)]
pub(crate) struct WriterGone(());

/// What runs the AVD of a record.
#[derive(Debug)]
pub(crate) enum DeviceState {
    /// The emulator, still in the session on record.
    Ours(Serving),
    /// The emulator this record launched, before it was confirmed or while it stops.
    OwnRegistered(Serving),
    /// The launch still runs, but was never seen as an emulator.
    OwnUnregistered,
    Foreign(NotOurs),
    Absent,
}

/// What may be overlooked when a person asks to clear a record that is stuck.
#[derive(Clone, Copy, Default)]
pub(crate) struct Waivers {
    /// That a launch never seen as an emulator may have left something outside its group.
    pub(crate) containment: bool,
    /// That processes remain in the launch's group, once its first process has ended.
    pub(crate) leader_gone: bool,
}

enum Barrier {
    Gone(Gone),
    NotYet,
    /// Nothing can be seen, but something may be left. Waiting cannot change that.
    Unproven,
}

impl<'a> Fleet<'a> {
    pub(crate) fn open(engine: &'a Engine<'a>) -> Result<Self> {
        engine.world.prepare(engine.cancel)?;
        Self::open_without_adb(engine)
    }

    /// For what begins something new, which has to wait while leases are paused.
    pub(crate) fn open_unless_paused(engine: &'a Engine<'a>) -> Result<Self> {
        let fleet = Self::open(engine)?;
        engine.refuse_if_paused()?;
        Ok(fleet)
    }

    /// As [`Fleet::open`], but does not make sure that adb answers.
    pub(crate) fn open_without_adb(engine: &'a Engine<'a>) -> Result<Self> {
        Self::open_within(LOCK_WAIT, engine)
    }

    /// As [`Fleet::open_without_adb`], with another limit on the wait for the lock.
    pub(crate) fn open_within(wait: Duration, engine: &'a Engine<'a>) -> Result<Self> {
        let lock = engine.store.lock(wait, engine.cancel)?;
        Ok(Self {
            // They justify what the section decides, so they are read under the lock.
            view: View::new(engine.world)?,
            records: RefCell::new(engine.store.read()?),
            engine,
            lock,
        })
    }

    /// The lock, for what may only be done while holding it.
    pub(crate) fn section(&self) -> &Section<'a> {
        &self.lock
    }

    pub(crate) fn now(&self) -> Time {
        self.engine.world.now()
    }

    pub(crate) fn random_hex(&self) -> Result<String> {
        self.engine.world.random_hex().map_err(Error::CannotTell)
    }

    pub(crate) fn records(&self) -> Ref<'_, Records<Record>> {
        self.records.borrow()
    }

    pub(crate) fn hold(&self, id: &str) -> Option<Held<'_>> {
        let stored = self
            .records()
            .valid
            .iter()
            .find(|stored| stored.record.id == id)
            .cloned()?;
        Some(Held {
            fleet: self,
            stored,
        })
    }

    pub(crate) fn lease(&self, id: &str) -> Result<(Held<'_>, Terms)> {
        if let Some(held) = self.hold(id)
            && let Kind::Lease { terms, .. } = &held.kind
        {
            let terms = terms.clone();
            return Ok((held, terms));
        }
        let (phone, _) = self.engine.phone_lease(&self.lock, id)?;
        Err(Refusal::new(
            Code::LeaseWrongDevice,
            format!("Lease {id} is for a phone, which leases never start or stop."),
        )
        .with("phone", phone.record.phone)
        .with("lease", id)
        .into())
    }

    /// The IDs of an AVD folder's records, and its corrupt files. A record belongs to a
    /// folder by its path, or by being filed under one of the folder's names.
    pub(crate) fn records_of(&self, path: &str) -> (Vec<String>, Vec<Corrupt>) {
        let names = self.view.aliases(path);
        let records = self.records();
        (
            records
                .valid
                .iter()
                .filter(|stored| {
                    stored.record.path == path || names.contains(&name_key(&stored.record.avd))
                })
                .map(|stored| stored.record.id.clone())
                .collect(),
            records
                .corrupt
                .iter()
                .filter(|corrupt| names.contains(&name_key(&corrupt.name)))
                .cloned()
                .collect(),
        )
    }

    /// Every file that [`Fleet::records_of`] finds.
    pub(crate) fn files_of(&self, path: &str) -> Vec<PathBuf> {
        let (ids, corrupt) = self.records_of(path);
        ids.iter()
            .filter_map(|id| Some(self.hold(id)?.stored.file))
            .chain(corrupt.into_iter().map(|corrupt| corrupt.file))
            .collect()
    }

    fn first_name_of(&self, path: &str) -> Option<String> {
        let (ids, corrupt) = self.records_of(path);
        let record = ids.first().and_then(|id| self.hold(id));
        record
            .map(|held| held.avd.clone())
            .or_else(|| Some(corrupt.first()?.name.clone()))
    }

    /// Refuses a folder with a corrupt record, or with more than one.
    pub(crate) fn check_conflict(&self, path: &str) -> Result<()> {
        let files = self.files_of(path);
        if files.len() > 1 {
            return Err(Refusal::new(
                Code::LeaseConflictingRecords,
                "There is more than one record for this AVD.",
            )
            .with("avd", self.first_name_of(path))
            .with("files", texts(&files))
            .into());
        }
        if let Some(corrupt) = self.records_of(path).1.first() {
            return Err(Refusal::new(
                Code::LeaseCorruptRecord,
                format!("This AVD's record is corrupt: {}", corrupt.reason),
            )
            .with("file", corrupt.file.to_string_lossy())
            .into());
        }
        Ok(())
    }

    /// The folder's own names, and those its records are filed under.
    pub(crate) fn names(&self, path: &str) -> HashSet<String> {
        let mut names = self.view.aliases(path);
        let records = self.records();
        let filed = records.valid.iter().map(|stored| &stored.record);
        names.extend(
            filed
                .filter(|record| record.path == path)
                .map(|record| name_key(&record.avd)),
        );
        names
    }

    pub(crate) fn is_running(&self, path: &str) -> Seen<bool> {
        self.view.is_running(path, &self.names(path))
    }

    /// Why a lease no longer protects its emulator, or `None` while it does.
    pub(crate) fn stale_reason(&self, record: &Record) -> Option<&'static str> {
        let Kind::Lease { terms, state, .. } = &record.kind else {
            return None;
        };
        match state {
            LeaseState::Failed { .. } => return Some("failed"),
            LeaseState::Stopping { since, .. } => {
                return (self.now() > since.after(STUCK)).then_some("stuck stopping");
            }
            LeaseState::Booting { .. } | LeaseState::Ready { .. } => {}
        }
        why_ended(self.engine.world, &terms.owner, terms.expires_at)
    }

    /// Finishes what earlier operations on this AVD folder left behind, as far as that can
    /// be done at once.
    pub(crate) fn reconcile(&self, path: &str) -> Result<()> {
        // A replacement is decided when the new record is written. Only removing the old
        // one was left to do.
        for held in self.held_of(path) {
            let replaceable = matches!(held.kind, Kind::Idle { .. })
                || (!held.is_stopping() && self.stale_reason(&held).is_some());
            let replaced = self.held_of(path).iter().any(|other| {
                other.stored.file != held.stored.file && other.replaces() == Some(&held.id)
            });
            if replaceable && replaced {
                held.remove()?;
            }
        }
        for held in self.held_of(path) {
            match &held.kind {
                Kind::Lease { .. } => {}
                Kind::Idle { .. } => {
                    if !self.is_running(&held.path)? {
                        held.remove()?;
                    }
                }
                Kind::Ordinary {
                    state: OrdinaryState::Stopping { .. },
                    ..
                } => {
                    let stopping = held.mark_stopping()?;
                    if let (stopping, Some(gone)) = stopping.finish(Duration::ZERO)? {
                        stopping.remove_gone(gone)?;
                    }
                }
                // The start succeeded, or nothing is left of it.
                Kind::Ordinary { .. } => {
                    if self
                        .view
                        .launched(&held, &self.names(&held.path))?
                        .is_some()
                        || matches!(held.barrier(Waivers::default())?, Barrier::Gone(_))
                    {
                        held.remove()?;
                    }
                }
                Kind::Sdk {
                    operation, name, ..
                } => {
                    let world = self.engine.world;
                    if held.writer_gone()?.is_some()
                        && world
                            .sdk_files_consistent(*operation, name, &held.path)
                            .map_err(CannotTell::Fleet)?
                    {
                        held.remove()?;
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn held_of(&self, path: &str) -> Vec<Held<'_>> {
        let (ids, _) = self.records_of(path);
        ids.iter().filter_map(|id| self.hold(id)).collect()
    }

    /// The console port for a new launch: `wanted`, or else the first free one. Only the
    /// record with the ID `own` may already have it.
    pub(crate) fn find_port(&self, wanted: Option<u16>, own: Option<&str>) -> Seen<Option<u16>> {
        // Android tools look for emulators only here.
        for port in (5554..=5584).step_by(2) {
            if wanted.is_none_or(|wanted| wanted == port) && self.is_port_free(port, own)? {
                return Ok(Some(port));
            }
        }
        Ok(None)
    }

    fn is_port_free(&self, port: u16, own: Option<&str>) -> Seen<bool> {
        let is_reserved = self.records().valid.iter().any(|stored| {
            let record = &stored.record;
            Some(record.id.as_str()) != own
                && record.place().is_some_and(|place| {
                    place.port == u64::from(port) || emulator_port(&place.serial) == Some(port)
                })
        });
        let world = self.engine.world;
        // An emulator talks to people on the first port and to adb on the next.
        Ok(!is_reserved
            && !self.view.lists_port(port)?
            && world.is_port_free(port)
            && world.is_port_free(port + 1))
    }

    /// Files a new record. It takes the place of `replaced`, which must be of the same AVD.
    /// A lease may be on disk even if this fails, so the error names it.
    pub(crate) fn file(&self, record: Record, replaced: Option<Held>) -> Result<Held<'_>> {
        let is_lease = matches!(record.kind, Kind::Lease { .. });
        let lease = record.id.clone();
        let log = record.launch().map(|launch| launch.log.clone());
        let filed = || {
            let held = self.write(record)?;
            // Under the same name it has replaced the file already.
            if let Some(replaced) = replaced
                && name_key(&replaced.avd) != name_key(&held.avd)
            {
                replaced.remove()?;
            }
            Ok(held)
        };
        filed().map_err(|error| {
            if is_lease {
                name_lease(error, &lease, log.as_deref())
            } else {
                error
            }
        })
    }

    fn write(&self, mut record: Record) -> Result<Held<'_>> {
        record.updated_at = self.now();
        self.lock.write(&record)?;
        *self.records.borrow_mut() = self.engine.store.read()?;
        self.hold(&record.id)
            .ok_or_else(|| not_found(&record.id).into())
    }
}

/// Whatever went wrong, the caller has a lease to deal with, and may not know its ID yet.
/// Only for the caller's own: the ID is all it takes to release a lease.
pub(crate) fn name_lease(error: Error, lease: &str, log: Option<&str>) -> Error {
    let mut refusal = Refusal::from(error);
    for (name, value) in [("lease", Some(lease)), ("log", log)] {
        if let Some(value) = value
            && !refusal.details.contains_key(name)
        {
            refusal = refusal.with(name, value);
        }
    }
    refusal.into()
}

pub(crate) fn not_found(id: &str) -> Refusal {
    Refusal::new(Code::LeaseNotFound, format!("Record {id} is gone.")).with("lease", id)
}

pub(crate) fn texts(files: &[PathBuf]) -> Vec<String> {
    files
        .iter()
        .map(|file| file.to_string_lossy().into_owned())
        .collect()
}

/// How the start of a record's launch went.
pub(crate) enum Started<'s> {
    Launched(Held<'s>),
    /// The program never ran.
    Refused(Held<'s>, Gone, Error),
}

/// Keeps a record in step with its launch.
struct Progress<'s> {
    fleet: &'s Fleet<'s>,
    id: &'s str,
}

impl Progress<'_> {
    fn note(&self, change: impl FnOnce(&mut Launch)) -> Result<()> {
        let held = self.fleet.hold(self.id).ok_or_else(|| not_found(self.id))?;
        held.update(|record| {
            if let Some(launch) = record.launch_mut() {
                change(launch);
            }
        })
        .map(drop)
    }
}

impl Journal for Progress<'_> {
    fn identified(&mut self, process: LaunchProcess) -> Result<()> {
        self.note(|launch| {
            launch.process = Some(process);
            launch.phase = Phase::Identified;
        })
    }

    fn granted(&mut self) -> Result<()> {
        self.note(|launch| launch.phase = Phase::Granted)
    }
}

/// A record, for as long as this section lasts. Changing it gives back the new one.
pub(crate) struct Held<'s> {
    fleet: &'s Fleet<'s>,
    stored: Stored<Record>,
}

impl Deref for Held<'_> {
    type Target = Record;

    fn deref(&self) -> &Record {
        &self.stored.record
    }
}

impl<'s> Held<'s> {
    pub(crate) fn file(&self) -> PathBuf {
        self.stored.file.clone()
    }

    fn update(self, change: impl FnOnce(&mut Record)) -> Result<Self> {
        let mut record = self.stored.record;
        change(&mut record);
        self.fleet.write(record)
    }

    fn remove(self) -> Result<()> {
        self.fleet.lock.remove(&self.stored)?;
        *self.fleet.records.borrow_mut() = self.fleet.engine.store.read()?;
        Ok(())
    }

    pub(crate) fn remove_gone(self, _: Gone) -> Result<()> {
        self.remove()
    }

    pub(crate) fn remove_sdk(self, _: WriterGone) -> Result<()> {
        self.remove()
    }

    /// Leaves an emulator to whoever wants it: a start's, once it is up, or an idle one,
    /// which counts as in use from here.
    pub(crate) fn let_run(self) -> Result<()> {
        // Whether these still have an emulator is seen without them.
        assert!(
            matches!(self.kind, Kind::Idle { .. } | Kind::Ordinary { .. }) && !self.is_stopping()
        );
        self.remove()
    }

    /// Gives up a record whose AVD another emulator runs now, and leaves that alone.
    pub(crate) fn disown(self, _: NotOurs) -> Result<()> {
        // The stop that was sent may not have worked yet.
        assert!(!self.is_stopping(), "a stopping record needs proof");
        self.remove()
    }

    pub(crate) fn renew(self, until: Time) -> Result<Self> {
        self.update(|record| {
            if let Kind::Lease { terms, .. } = &mut record.kind {
                terms.expires_at = until;
            }
        })
    }

    /// Keeps a record whose emulator is in doubt, for its holder or `recover` to deal with.
    pub(crate) fn mark_failed(self, note: &str) -> Result<Self> {
        self.update(|record| {
            let session = record.session().cloned();
            match &mut record.kind {
                Kind::Lease { state, .. } => *state = LeaseState::Failed { session },
                Kind::Ordinary { state, .. } => {
                    if let OrdinaryState::Booting { launch, deadline } = state {
                        *state = OrdinaryState::Failed {
                            launch: launch.clone(),
                            deadline: *deadline,
                        };
                    }
                }
                Kind::Idle { .. } | Kind::Sdk { .. } => return,
            }
            record.note = Some(note.into());
        })
    }

    /// Starts the emulator that this record plans to launch.
    pub(crate) fn start(self) -> Result<Started<'s>> {
        let (Some(place), Some(launch)) = (self.place(), self.launch()) else {
            return Err(not_found(&self.id).into());
        };
        let fleet = self.fleet;
        let mut progress = Progress {
            fleet,
            id: &self.id,
        };
        let outcome = fleet.engine.world.launch(
            &fleet.lock,
            &self.avd,
            place.port as u16,
            launch,
            &mut progress,
        );
        let error = match outcome {
            Ok(Outcome::PossiblyLaunched) => {
                progress.note(|launch| launch.phase = Phase::PossiblyLaunched)?;
                None
            }
            Ok(Outcome::ExecFailed(error)) => {
                progress.note(|launch| launch.phase = Phase::ExecFailed)?;
                Some(Error::LaunchFailed(format!(
                    "Cannot run {}: {error}",
                    launch.launcher.path
                )))
            }
            Err(error) => Some(error),
        };
        let held = fleet.hold(&self.id).ok_or_else(|| not_found(&self.id))?;
        Ok(match error {
            None => Started::Launched(held),
            Some(error) => Started::Refused(held, Gone(()), error),
        })
    }

    /// Plans another launch for a lease whose last emulator is gone.
    pub(crate) fn plan_again(self, _: Gone, port: u16, next: Launch) -> Result<Self> {
        self.update(|record| {
            if let Kind::Lease {
                place,
                terms,
                launch,
                state,
            } = &mut record.kind
            {
                *place = Place::on(port);
                terms.replaces = None;
                *launch = Some(next);
                *state = LeaseState::Booting { expected: None };
                record.note = None;
            }
        })
    }

    pub(crate) fn mark_ready(self, session: Session) -> Result<Self> {
        self.update(|record| {
            if let Kind::Lease { state, .. } = &mut record.kind {
                *state = LeaseState::Ready { session };
            }
        })
    }

    /// Whether the emulator is still in the session on record.
    pub(crate) fn is_in_session(&self) -> Seen<bool> {
        let Some(session) = self.session() else {
            return Ok(false);
        };
        let names = self.fleet.names(&self.path);
        let serving = self.fleet.view.in_session(self, &names, session)?;
        Ok(serving.is_some())
    }

    /// Leaves a released emulator running for the next holder.
    pub(crate) fn into_idle(self) -> Result<Self> {
        let id = format!("idle-{}", self.fleet.random_hex()?);
        let now = self.fleet.now();
        let released_by = self.id.clone();
        let fleet = self.fleet;
        let mut record = self.stored.record;
        let (Some(place), Some(session)) = (record.place().cloned(), record.session().cloned())
        else {
            return Err(not_found(&released_by).into());
        };
        record.id = id;
        record.note = None;
        record.created_at = now;
        record.kind = Kind::Idle {
            place,
            session,
            released_by,
        };
        // It has the same name, so it replaces the lease's file.
        fleet.write(record)
    }

    /// From here the emulator is only ever stopped. Written before anything is sent to it.
    pub(crate) fn mark_stopping(self) -> Result<Stopping<'s>> {
        if self.is_stopping() {
            return Ok(Stopping(self));
        }
        let since = self.fleet.now();
        let new_id = format!("res-{}", self.fleet.random_hex()?);
        // The last moment at which nothing has happened yet.
        self.fleet.engine.refuse_if_canceled()?;
        self.update(|record| {
            let session = record.session().cloned();
            match &mut record.kind {
                Kind::Lease { state, .. } => *state = LeaseState::Stopping { session, since },
                Kind::Ordinary { state, .. } => {
                    let launch = match state {
                        OrdinaryState::Booting { launch, deadline }
                        | OrdinaryState::Failed { launch, deadline } => {
                            Some((launch.clone(), *deadline))
                        }
                        OrdinaryState::Stopping { launch, .. } => launch.clone(),
                    };
                    *state = OrdinaryState::Stopping {
                        session,
                        launch,
                        since,
                    };
                }
                // Nobody holds it, so it becomes a stop without a lease.
                Kind::Idle { place, .. } => {
                    record.kind = Kind::Ordinary {
                        place: place.clone(),
                        replaces: None,
                        state: OrdinaryState::Stopping {
                            session,
                            launch: None,
                            since,
                        },
                    };
                    record.id = new_id;
                }
                Kind::Sdk { .. } => {}
            }
        })
        .map(Stopping)
    }

    /// Finds out what runs this record's AVD. The first section to see the record's own
    /// launch running notes that, whatever it goes on to do: whoever started it may have
    /// died before they could.
    pub(crate) fn classify(self) -> Result<(Self, Seen<DeviceState>)> {
        let mut held = self;
        if held.launch().is_some_and(|launch| !launch.registered) {
            match held.launched() {
                Err(cannot) => return Ok((held, Err(cannot))),
                Ok(None) => {}
                Ok(Some(_)) => {
                    held = held.update(|record| {
                        if let Some(launch) = record.launch_mut() {
                            launch.registered = true;
                        }
                    })?;
                }
            }
        }
        let state = held.device_state();
        Ok((held, state))
    }

    fn launched(&self) -> Seen<Option<Serving>> {
        self.fleet
            .view
            .launched(self, &self.fleet.names(&self.path))
    }

    fn device_state(&self) -> Seen<DeviceState> {
        let view = &self.fleet.view;
        view.check_fleet()?;
        if let Some(session) = self.session() {
            match view.in_session(self, &self.fleet.names(&self.path), session) {
                Ok(Some(serving)) => return Ok(DeviceState::Ours(serving)),
                Ok(None) => {}
                // A stop goes on without knowing which Android boot this is.
                Err(_) if self.is_stopping() => {}
                Err(cannot) => return Err(cannot),
            }
        }
        let registered = self.launched()?;
        if let Some(serving) = registered
            && (self.session().is_none() || self.is_stopping())
        {
            return Ok(DeviceState::OwnRegistered(serving));
        }
        let unlisted = |place: &crate::records::Place| CannotTell::Device {
            serial: place.serial.clone(),
            message: format!(
                "The emulator for {} still runs, but adb does not list it right now. Try again.",
                self.avd
            ),
        };
        if let (None, Some(launch), Some(place)) = (registered, self.launch(), self.place())
            && view.is_launch_alive(launch)?
        {
            return if launch.registered {
                Err(unlisted(place))
            } else {
                Ok(DeviceState::OwnUnregistered)
            };
        }
        // The same for an emulator that something else started.
        if let (Some(session), Some(place)) = (self.session(), self.place())
            && !view.lists(&self.path, &place.serial)?
            && view.matches(session.process)
        {
            return Err(unlisted(place));
        }
        Ok(if self.fleet.is_running(&self.path)? {
            DeviceState::Foreign(NotOurs(()))
        } else {
            DeviceState::Absent
        })
    }

    pub(crate) fn is_launch_alive(&self) -> Seen<bool> {
        match self.launch() {
            Some(launch) => self.fleet.view.is_launch_alive(launch),
            None => Ok(false),
        }
    }

    fn barrier(&self, waivers: Waivers) -> Seen<Barrier> {
        let view = &self.fleet.view;
        view.refresh();
        if self.fleet.is_running(&self.path)? {
            return Ok(Barrier::NotYet);
        }
        let Some((launch, process)) = self
            .launch()
            .and_then(|launch| Some((launch, launch.process?)))
        else {
            return Ok(Barrier::Gone(Gone(())));
        };
        if launch.phase == Phase::ExecFailed || launch.host_boot != view.host_boot()? {
            return Ok(Barrier::Gone(Gone(())));
        }
        if view.is_launch_alive(launch)? && (!waivers.leader_gone || view.matches(process.identity))
        {
            return Ok(Barrier::NotYet);
        }
        let may_have_run = matches!(launch.phase, Phase::Granted | Phase::PossiblyLaunched);
        if may_have_run
            && !launch.registered
            && !waivers.containment
            && !containment::covers(launch, self.fleet.engine.world)
        {
            return Ok(Barrier::Unproven);
        }
        Ok(Barrier::Gone(Gone(())))
    }

    /// Waits until nothing of the record's emulator is left. `None` if that did not happen
    /// or cannot be known, or the caller canceled.
    pub(crate) fn wait_until_gone(&self, wait: Duration, waivers: Waivers) -> Option<Gone> {
        let world = self.fleet.engine.world;
        let end = world.elapsed().saturating_add(wait);
        loop {
            match self.barrier(waivers) {
                Ok(Barrier::Gone(gone)) => return Some(gone),
                Ok(Barrier::Unproven) => return None,
                // While an emulator shuts down, its console closes before it is gone.
                Ok(Barrier::NotYet) | Err(_) => {}
            }
            if world.elapsed() >= end || self.fleet.engine.is_canceled() {
                return None;
            }
            world.sleep(GONE_POLL);
        }
    }

    /// Whether the SDK command has ended. The lock is held, and any part of the command
    /// that could still write would have kept it from us.
    pub(crate) fn writer_gone(&self) -> Seen<Option<WriterGone>> {
        let Kind::Sdk {
            helper,
            child,
            host_boot,
            ..
        } = &self.kind
        else {
            return Ok(None);
        };
        let view = &self.fleet.view;
        let gone = *host_boot != view.host_boot()?
            || !(view.matches(*helper) || child.is_some_and(|child| view.matches(child)));
        Ok(gone.then_some(WriterGone(())))
    }

    /// Removes the holder's ID from the device, unless someone else's is there.
    pub(crate) fn clear_marker(&self) -> Seen<()> {
        let Some(place) = self.place() else {
            return Ok(());
        };
        let command = format!(
            "if [ \"$(cat {MARKER} 2>/dev/null)\" = \"{}\" ]; then rm -f {MARKER}; fi",
            self.id
        );
        let reason = match self.fleet.engine.world.shell(&place.serial, &command) {
            Ok(output) if output.exit_code == 0 => return Ok(()),
            Ok(output) => format!("it ended with status {}", output.exit_code),
            Err(reason) => reason,
        };
        Err(CannotTell::Device {
            serial: place.serial.clone(),
            message: format!(
                "Cannot clear the lease marker on {}: {reason}",
                place.serial
            ),
        })
    }

    /// Stops an emulator just found to be this record's.
    pub(crate) fn stop(
        self,
        serving: Serving,
        wait: Duration,
    ) -> Result<(Stopping<'s>, Option<Gone>)> {
        let is_lease = matches!(self.kind, Kind::Lease { .. });
        let stopping = self.mark_stopping()?;
        // The emulator is going away, and the marker with it unless a snapshot keeps it.
        if is_lease && stopping.session().is_some() {
            let _ = stopping.clear_marker();
        }
        stopping.kill(serving);
        let gone = stopping.wait_until_gone(wait, Waivers::default());
        Ok((stopping, gone))
    }
}

/// A record whose emulator is being stopped, which nothing undoes.
pub(crate) struct Stopping<'s>(Held<'s>);

impl<'s> Deref for Stopping<'s> {
    type Target = Held<'s>;

    fn deref(&self) -> &Held<'s> {
        &self.0
    }
}

impl<'s> Stopping<'s> {
    pub(crate) fn kill(&self, serving: Serving) {
        self.0.fleet.engine.world.kill_emulator(serving.port());
    }

    pub(crate) fn classify(self) -> Result<(Self, Seen<DeviceState>)> {
        let (held, state) = self.0.classify()?;
        Ok((Self(held), state))
    }

    /// Finds the emulator to stop, if it still runs. One that cannot be identified gets no
    /// stop: it may be someone else's by now.
    pub(crate) fn target(self) -> Result<(Self, Option<Serving>)> {
        if self.launch().is_none() {
            let fleet = self.0.fleet;
            let serving = fleet
                .view
                .in_process_of_session(&self, &fleet.names(&self.path));
            return Ok((self, serving.unwrap_or(None)));
        }
        let (stopping, state) = self.classify()?;
        let serving = match state {
            Ok(DeviceState::Ours(serving) | DeviceState::OwnRegistered(serving)) => Some(serving),
            _ => None,
        };
        Ok((stopping, serving))
    }

    /// Carries on with a stop that may have been interrupted.
    pub(crate) fn finish(self, wait: Duration) -> Result<(Self, Option<Gone>)> {
        let (stopping, serving) = self.target()?;
        if let Some(serving) = serving {
            stopping.kill(serving);
        }
        let gone = stopping.wait_until_gone(wait, Waivers::default());
        Ok((stopping, gone))
    }

    pub(crate) fn remove_gone(self, gone: Gone) -> Result<()> {
        self.0.remove_gone(gone)
    }

    /// The stop is over, so the record can serve again.
    pub(crate) fn over(self, _: &Gone) -> Held<'s> {
        self.0
    }
}
