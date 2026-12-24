//! Everything that is leased, free or in trouble.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use serde::Serialize;

use crate::Result;
use crate::avds::{Avd, Form};
use crate::engine::{Engine, Expiry};
use crate::fleet::{Fleet, Held};
use crate::phones::{self, Unidentified};
use crate::records::{Kind, Owner, name_key};
use crate::time::Time;
use crate::view::emulator_port;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Status {
    pub root: PathBuf,
    /// The adb server that this looked at.
    pub endpoint: String,
    /// Whether new leases have to wait.
    pub maintenance: bool,
    pub avds: Vec<AvdStatus>,
    /// Records of AVDs that this Mac does not have.
    pub orphans: Vec<Orphan>,
    pub phones: Vec<PhoneStatus>,
    pub unidentified: Vec<Unidentified>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    Free,
    Leased,
    /// Its lease is no longer in force, but nobody took over yet.
    Stale,
    /// A finished lease left it running for the next holder.
    Idle,
    /// Something without a lease is starting, stopping or changing it.
    Reserved,
    Stopping,
    UnleasedRunning,
    /// A phone that its owner keeps others off.
    Hold,
    /// It has a record that cannot be read, or several.
    Corrupt,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AvdStatus {
    pub name: String,
    /// Other names of the same folder.
    pub aliases: Vec<String>,
    pub api: Option<u32>,
    pub form: Form,
    pub play_store: bool,
    pub serial: Option<String>,
    pub state: State,
    pub holder: Option<Record>,
    pub record_files: Vec<PathBuf>,
}

/// What a record says. For anything but a lease, nobody is named.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub lease: String,
    pub kind: &'static str,
    pub record_state: &'static str,
    pub owner: Option<Owner>,
    pub purpose: Option<String>,
    pub expires_at: Option<Time>,
    pub expires_in_seconds: Option<i64>,
    pub stale_reason: Option<&'static str>,
    pub note: Option<String>,
    /// The name it is filed under.
    pub held_as: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Orphan {
    /// `None` if the record cannot be read.
    pub holder: Option<Record>,
    pub record_files: Vec<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneStatus {
    /// The hardware serial.
    pub phone: String,
    pub model: Option<String>,
    /// The name to use with `adb -s`. `None` while it is not connected.
    pub serial: Option<String>,
    pub transports: Vec<String>,
    pub state: State,
    pub holder: Option<crate::engine::Holder>,
    pub hold: Option<Hold>,
    pub record_file: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hold {
    pub note: Option<String>,
    pub since: Time,
    pub ended_lease: Option<String>,
}

impl Engine<'_> {
    /// Changes nothing. `wait` limits only the wait for the lock.
    pub fn status(&self, wait: Duration) -> Result<Status> {
        let transports = self.transports()?;
        let fleet = Fleet::open_within(wait, self)?;
        let avds = fleet.view.avds();
        let rows = avds.iter().map(|avd| avd_status(&fleet, avd));
        let rows = rows.collect::<Result<_>>()?;
        let (phones, unidentified) = phones::status(self, &transports)?;
        Ok(Status {
            root: self.store.root().into(),
            endpoint: self.world.endpoint(),
            maintenance: self.store.maintenance()?,
            avds: rows,
            orphans: orphans(&fleet),
            phones,
            unidentified,
        })
    }
}

fn avd_status(fleet: &Fleet, avd: &Avd) -> Result<AvdStatus> {
    let view = &fleet.view;
    let files = fleet.files_of(&avd.path);
    let (_, corrupt) = fleet.records_of(&avd.path);
    let held = fleet.held_of(&avd.path).into_iter().next();
    let state = match held.as_ref() {
        _ if files.len() > 1 || !corrupt.is_empty() => State::Corrupt,
        Some(held) if held.is_stopping() => State::Stopping,
        Some(held) => match held.kind {
            Kind::Lease { .. } if fleet.stale_reason(held).is_some() => State::Stale,
            Kind::Lease { .. } => State::Leased,
            Kind::Ordinary { .. } | Kind::Sdk { .. } => State::Reserved,
            Kind::Idle { .. } if is_same_process(fleet, held)? => State::Idle,
            Kind::Idle { .. } => unrecorded(fleet, avd)?,
        },
        None => unrecorded(fleet, avd)?,
    };
    let mut serial = view.serials_of(&avd.path)?.into_iter().next();
    // While adb does not list the emulator, its record says where it is, unless something
    // else is there by now.
    if serial.is_none()
        && !matches!(state, State::Free | State::UnleasedRunning)
        && let Some(place) = held.as_ref().and_then(|held| held.place())
        && !emulator_port(&place.serial).is_some_and(|port| view.lists_port(port) == Ok(true))
    {
        serial = Some(place.serial.clone());
    }
    let others = view.avds().iter();
    let others = others.filter(|other| other.path == avd.path && other.name != avd.name);
    Ok(AvdStatus {
        name: avd.name.clone(),
        aliases: others.map(|other| other.name.clone()).collect(),
        api: avd.api,
        form: avd.form,
        play_store: avd.play_store,
        serial,
        state,
        holder: held.map(|held| record(fleet, &held)),
        record_files: files,
    })
}

fn is_same_process(fleet: &Fleet, held: &Held) -> Result<bool> {
    let names = fleet.names(&held.path);
    Ok(fleet.view.in_process_of_session(held, &names)?.is_some())
}

fn unrecorded(fleet: &Fleet, avd: &Avd) -> Result<State> {
    Ok(if fleet.is_running(&avd.path)? {
        State::UnleasedRunning
    } else {
        State::Free
    })
}

fn record(fleet: &Fleet, held: &Held) -> Record {
    let (kind, record_state) = held.labels();
    let terms = match &held.kind {
        Kind::Lease { terms, .. } => Some(terms),
        _ => None,
    };
    let expires = terms.map(|terms| Expiry::new(terms.expires_at, fleet.now()));
    Record {
        lease: held.id.clone(),
        kind,
        record_state,
        owner: terms.map(|terms| terms.owner.clone()),
        purpose: terms.map(|terms| terms.purpose.clone()),
        expires_at: expires.map(|expires| expires.at),
        expires_in_seconds: expires.map(|expires| expires.in_seconds),
        stale_reason: fleet.stale_reason(held),
        note: held.note.clone(),
        held_as: held.avd.clone(),
    }
}

fn orphans(fleet: &Fleet) -> Vec<Orphan> {
    let avds = fleet.view.avds();
    let paths: HashSet<&str> = avds.iter().map(|avd| avd.path.as_str()).collect();
    let names: HashSet<String> = avds.iter().map(|avd| name_key(&avd.name)).collect();
    let records = fleet.records();
    let is_orphan = |record: &crate::records::Record| {
        !paths.contains(record.path.as_str()) && !names.contains(&name_key(&record.avd))
    };
    let valid = records
        .valid
        .iter()
        .filter(|stored| is_orphan(&stored.record));
    let valid = valid.map(|stored| Orphan {
        holder: fleet
            .hold(&stored.record.id)
            .map(|held| record(fleet, &held)),
        record_files: vec![stored.file.clone()],
    });
    let corrupt = records.corrupt.iter();
    let corrupt = corrupt.filter(|corrupt| !names.contains(&name_key(&corrupt.name)));
    let corrupt = corrupt.map(|corrupt| Orphan {
        holder: None,
        record_files: vec![corrupt.file.clone()],
    });
    valid.chain(corrupt).collect()
}
