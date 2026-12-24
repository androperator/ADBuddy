//! What the records alone say about AVDs: enough for a list, without asking adb.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use adbuddy_core::avds::Avd;
use serde::Serialize;

use crate::engine::{Engine, Expiry, why_ended};
use crate::records::{Kind, LeaseState, OrdinaryState, Owner, Record, name_key};
use crate::status::State;
use crate::store::{Corrupt, Records, Stored};
use crate::world::World;
use crate::{Code, Result};

/// After this long, a stop that never finished no longer protects its lease.
const STUCK: Duration = Duration::from_secs(5 * 60);

/// Why others may not have an AVD, or have to clear up first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Mark {
    pub state: State,
    /// Whether there is a record that `recover` would try to clear.
    pub recoverable: bool,
    pub holder: Option<Holder>,
    pub record_files: Vec<PathBuf>,
}

/// Who has a lease. Its ID is left out: that is the holder's own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Holder {
    pub owner: Owner,
    pub purpose: String,
    #[serde(flatten)]
    pub expires: Expiry,
    pub stale_reason: Option<&'static str>,
}

impl Engine<'_> {
    /// One answer for each of `avds`: `None` if anybody may have it. Only reads the records,
    /// without the lock, so the answer can be out of date at once.
    pub fn marks(&self, avds: &[Avd]) -> Result<Vec<Option<Mark>>> {
        let records = self.store.read()?;
        let mut names: HashMap<_, Vec<String>> = HashMap::new();
        for avd in avds {
            names
                .entry(&avd.path)
                .or_default()
                .push(name_key(&avd.name));
        }
        let marks = avds.iter().map(|avd| {
            let path = avd.path.to_string_lossy();
            let filed = records.filed(&path, |name| names[&avd.path].contains(&name_key(name)));
            mark(self.world, &filed)
        });
        Ok(marks.collect())
    }
}

fn mark(world: &dyn World, (valid, corrupt): &Filed) -> Option<Mark> {
    let records: Vec<_> = valid.iter().map(|stored| &stored.record).collect();
    let state = recorded_state(world, &records, corrupt.len())?;
    let holder = records.iter().find_map(|record| match &record.kind {
        Kind::Lease { terms, .. } => Some(Holder {
            owner: terms.owner.clone(),
            purpose: terms.purpose.clone(),
            expires: Expiry::new(terms.expires_at, world.now()),
            stale_reason: stale_reason(world, record),
        }),
        _ => None,
    });
    let files = valid.iter().map(|stored| &stored.file);
    let files = files.chain(corrupt.iter().map(|corrupt| &corrupt.file));
    Some(Mark {
        state,
        recoverable: records
            .iter()
            .any(|record| in_force(world, record).is_none()),
        holder,
        record_files: files.cloned().collect(),
    })
}

/// The records of one AVD folder.
pub(crate) type Filed<'a> = (Vec<&'a Stored<Record>>, Vec<&'a Corrupt>);

impl Records<Record> {
    /// A record belongs to a folder by its path, or by being filed under one of the folder's
    /// names.
    pub(crate) fn filed(&self, path: &str, is_name: impl Fn(&str) -> bool) -> Filed<'_> {
        let valid = self.valid.iter();
        let corrupt = self.corrupt.iter();
        (
            valid
                .filter(|it| it.record.path == path || is_name(&it.record.avd))
                .collect(),
            corrupt.filter(|corrupt| is_name(&corrupt.name)).collect(),
        )
    }
}

/// What an AVD's records say about it. `None` if nobody has it, though it may be running.
pub(crate) fn recorded_state(
    world: &dyn World,
    records: &[&Record],
    corrupt: usize,
) -> Option<State> {
    if corrupt > 0 || records.len() > 1 {
        return Some(State::Corrupt);
    }
    let record = records.first()?;
    match record.kind {
        _ if record.is_stopping() => Some(State::Stopping),
        Kind::Lease { .. } if stale_reason(world, record).is_some() => Some(State::Stale),
        Kind::Lease { .. } => Some(State::Leased),
        Kind::Ordinary { .. } | Kind::Sdk { .. } => Some(State::Reserved),
        Kind::Idle { .. } => None,
    }
}

/// Why a lease no longer protects its emulator, or `None` while it does.
pub(crate) fn stale_reason(world: &dyn World, record: &Record) -> Option<&'static str> {
    let Kind::Lease { terms, state, .. } = &record.kind else {
        return None;
    };
    match state {
        LeaseState::Failed { .. } => return Some("failed"),
        LeaseState::Stopping { since, .. } => {
            return (world.now() > since.after(STUCK)).then_some("stuck stopping");
        }
        LeaseState::Booting { .. } | LeaseState::Ready { .. } => {}
    }
    why_ended(world, &terms.owner, terms.expires_at)
}

/// Why a record is not for `recover` to clear, as far as it says so itself.
pub(crate) fn in_force(world: &dyn World, record: &Record) -> Option<Code> {
    match &record.kind {
        Kind::Lease { .. } if stale_reason(world, record).is_none() => Some(Code::LeaseHeld),
        Kind::Ordinary {
            state: OrdinaryState::Booting { deadline, .. },
            ..
        } if *deadline > world.now() => Some(Code::LeaseReserved),
        _ => None,
    }
}
