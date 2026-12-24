//! Clears records that cannot clear themselves, when someone asks for it by AVD name.

use std::path::PathBuf;
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};

use crate::avds;
use crate::engine::Engine;
use crate::error::Refusal;
use crate::fleet::{DeviceState, Fleet, GONE_WAIT, Gone, Held, Waivers, texts};
use crate::host::Lookup;
use crate::records::{Kind, OrdinaryState, name_key};
use crate::store::Corrupt;
use crate::view::CannotTell;
use crate::world::Signal;
use crate::{Code, Error, Result};

/// How long an emulator gets to end after each thing done to end it.
const STEP_WAIT: Duration = Duration::from_secs(20);

const WAIVERS: Waivers = Waivers {
    containment: true,
    leader_gone: true,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    /// Its emulator was stopped, and the record removed.
    Stopped,
    /// Another emulator runs its AVD now. Only the record was removed.
    Discarded,
    Removed,
    /// It is not for `recover` to touch.
    Skipped,
    /// It could not be cleared.
    Kept,
}

/// What became of one record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub kind: &'static str,
    pub id: String,
    pub file: PathBuf,
    /// Its state beforehand. `None` for a corrupt record.
    pub state: Option<&'static str>,
    pub action: Action,
    /// Why it was skipped or kept.
    pub code: Option<Code>,
    pub signaled: Vec<Signal>,
    /// What an interrupted SDK command may have left behind.
    pub inconsistent: Option<String>,
    /// Processes that still have the group ID of the removed launch or command.
    pub group_members: Vec<u64>,
}

impl Entry {
    fn new(held: &Held, action: Action) -> Self {
        let (kind, state) = held.labels();
        Self {
            kind,
            id: held.id.clone(),
            file: held.file(),
            state: Some(state),
            action,
            code: None,
            signaled: Vec::new(),
            inconsistent: None,
            group_members: Vec::new(),
        }
    }

    fn corrupt(corrupt: Corrupt) -> Self {
        Self {
            kind: "corrupt",
            id: corrupt.name,
            file: corrupt.file,
            state: None,
            action: Action::Skipped,
            code: Some(Code::LeaseCorruptRecord),
            signaled: Vec::new(),
            inconsistent: None,
            group_members: Vec::new(),
        }
    }

    fn keep(&mut self, code: Code) {
        self.action = Action::Kept;
        self.code = Some(code);
    }
}

impl Engine<'_> {
    /// Stops what the AVD's records say is running, as firmly as needed, and removes them.
    /// Leases in force are left alone. Fails unless every record is cleared.
    pub fn recover(&self, avd: &str) -> Result<Vec<Entry>> {
        // A launch on record can be ended without adb.
        let server = match self.world.prepare(self.cancel) {
            Err(Error::Canceled) => return Err(Error::Canceled),
            Err(error) => error.to_string(),
            Ok(()) => return self.recover_records(avd),
        };
        self.recover_records(avd).map_err(|error| {
            let mut refusal = Refusal::from(error);
            // Only adb can show that an emulator is gone, and nobody could ask it.
            if refusal.code == Code::LeaseNotGone && !names_sdk_record(&refusal) {
                refusal.code = Code::AdbQueryFailed;
            }
            refusal.with("adbServer", server).into()
        })
    }

    fn recover_records(&self, avd: &str) -> Result<Vec<Entry>> {
        let fleet = Fleet::open_without_adb(self)?;
        let filed: Vec<(String, String)> = fleet
            .records()
            .valid
            .iter()
            .filter(|stored| name_key(&stored.record.avd) == name_key(avd))
            .map(|stored| (stored.record.id.clone(), stored.record.path.clone()))
            .collect();
        let known = |path: &&String| fleet.view.avds().iter().any(|avd| avd.path == **path);
        let path = avds::find(fleet.view.avds(), avd)
            .map(|avd| avd.path.clone())
            // The name may be gone while the folder is still there under another.
            .or_else(|| filed.iter().map(|(_, path)| path).find(known).cloned());
        let Some(path) = path else {
            return recover_orphans(&fleet, avd, filed.into_iter().map(|(id, _)| id).collect());
        };

        let (before, corrupt) = fleet.records_of(&path);
        if before.is_empty() && corrupt.is_empty() {
            return Err(nothing_to_recover(avd));
        }
        let before: Vec<Entry> = before
            .iter()
            .filter_map(|id| Some(Entry::new(&fleet.hold(id)?, Action::Removed)))
            .collect();
        // Without an answer, what the records say exactly can still be acted on.
        if let Err(error) = fleet.reconcile(&path)
            && error.code() != Code::AdbQueryFailed
        {
            return Err(error);
        }
        let mut entries: Vec<Entry> = before
            .into_iter()
            .filter(|entry| fleet.hold(&entry.id).is_none())
            .collect();
        entries.extend(corrupt.into_iter().map(Entry::corrupt));
        for id in fleet.records_of(&path).0 {
            if let Some(held) = fleet.hold(&id) {
                entries.push(recover_record(&fleet, held, clear)?);
            }
        }
        let files = fleet.files_of(&path);
        finish(avd, entries, &files)
    }
}

/// Whether an SDK command is what is left. That does not take adb to find out.
fn names_sdk_record(refusal: &Refusal) -> bool {
    let records = refusal.details.get("records").and_then(Value::as_array);
    let mut left = records.into_iter().flatten();
    left.any(|entry| entry["kind"] == "sdk" && entry["code"] == json!(Code::LeaseNotGone))
}

fn nothing_to_recover(avd: &str) -> crate::Error {
    Refusal::new(Code::LeaseNotFound, format!("{avd} has no records.")).into()
}

fn finish(avd: &str, entries: Vec<Entry>, files: &[PathBuf]) -> Result<Vec<Entry>> {
    let left = entries
        .iter()
        .filter(|entry| matches!(entry.action, Action::Skipped | Action::Kept));
    let Some(code) = left.filter_map(|entry| entry.code).next() else {
        return Ok(entries);
    };
    let code = if files.len() > 1 {
        Code::LeaseConflictingRecords
    } else {
        code
    };
    Err(
        Refusal::new(code, format!("Not every record of {avd} could be cleared."))
            .with("records", json!(entries))
            .with("files", texts(files))
            .with("recover", code == Code::LeaseNotGone)
            .into(),
    )
}

/// Decides whether a record may be cleared at all, then clears it. What cannot be known
/// about one record goes into its entry, so that the others are still dealt with.
fn recover_record<'s>(
    fleet: &'s Fleet<'s>,
    held: Held<'s>,
    clear: impl FnOnce(&'s Fleet<'s>, Held<'s>, &mut Entry) -> Result<()>,
) -> Result<Entry> {
    let mut entry = Entry::new(&held, Action::Skipped);
    let in_use = match &held.kind {
        Kind::Lease { .. } if fleet.stale_reason(&held).is_none() => Some(Code::LeaseHeld),
        Kind::Ordinary {
            state: OrdinaryState::Booting { deadline, .. },
            ..
        } if *deadline > fleet.now() => Some(Code::LeaseReserved),
        Kind::Sdk { .. } => None,
        _ => {
            (held.endpoint != fleet.engine.world.endpoint()).then_some(Code::LeaseEndpointMismatch)
        }
    };
    if in_use.is_some() {
        entry.code = in_use;
        return Ok(entry);
    }
    let cleared = if matches!(held.kind, Kind::Sdk { .. }) {
        clear_sdk(fleet, held, &mut entry)
    } else {
        entry.action = Action::Kept;
        clear(fleet, held, &mut entry)
    };
    match cleared {
        Err(error) if error.code() == Code::AdbQueryFailed => entry.keep(Code::AdbQueryFailed),
        Err(error) => return Err(error),
        Ok(()) => {}
    }
    Ok(entry)
}

/// Reconciling did not remove it, so if the command has ended it left the files broken.
fn clear_sdk(fleet: &Fleet, held: Held, entry: &mut Entry) -> Result<()> {
    let Some(ended) = held.writer_gone()? else {
        entry.code = Some(Code::LeaseNotGone);
        return Ok(());
    };
    if let Kind::Sdk {
        name,
        pgid,
        host_boot,
        ..
    } = &held.kind
    {
        entry.inconsistent = Some(format!("The AVD files of {name} are not whole."));
        if *host_boot == fleet.view.host_boot()? {
            entry.group_members = fleet.view.group_members(*pgid)?;
        }
    }
    held.remove_sdk(ended)?;
    entry.action = Action::Removed;
    Ok(())
}

fn clear<'s>(fleet: &'s Fleet<'s>, held: Held<'s>, entry: &mut Entry) -> Result<()> {
    let (held, state) = held.classify()?;
    let (held, state) = match state {
        Ok(state) => (held, Some(state)),
        // A launch on record can be ended without knowing anything about its emulator. So
        // can an emulator that is known but hangs.
        Err(cannot) => {
            if !matches!(cannot, CannotTell::Guest { .. }) && !held.is_launch_alive()? {
                entry.keep(Code::AdbQueryFailed);
                return Ok(());
            }
            (held, None)
        }
    };
    if !held.is_stopping()
        && let Some(DeviceState::Foreign(not_ours)) = state
    {
        held.disown(not_ours)?;
        entry.action = Action::Discarded;
        return Ok(());
    }

    let stopping = held.mark_stopping()?;
    entry.id = stopping.id.clone();
    entry.kind = stopping.labels().0;
    let (stopping, target) = stopping.target()?;
    let mut gone = None;
    if let Some(serving) = target {
        stopping.kill(serving);
        entry.action = Action::Stopped;
        if stopping.launch().is_some() {
            gone = stopping.wait_until_gone(STEP_WAIT, WAIVERS);
        }
    }
    if gone.is_none() {
        fleet.view.refresh();
        // If that cannot be told, the signal's own check decides.
        if stopping.is_launch_alive().unwrap_or(true) {
            signal_launch(fleet, &stopping, entry)?;
        }
        gone = stopping.wait_until_gone(GONE_WAIT, WAIVERS);
    }
    let Some(gone) = gone else {
        entry.keep(Code::LeaseNotGone);
        return Ok(());
    };
    if let Some(launch) = stopping.launch()
        && let Some(process) = launch.process
        && launch.host_boot == fleet.view.host_boot()?
    {
        entry.group_members = fleet.view.group_members(process.pgid)?;
    }
    stopping.remove_gone(gone)?;
    if entry.action == Action::Kept {
        entry.action = Action::Removed;
    }
    Ok(())
}

/// Ends a launch by signals: first a request, then by force. Each is sent only if the
/// process on record still runs and still leads its group.
fn signal_launch(fleet: &Fleet, held: &Held, entry: &mut Entry) -> Result<Option<Gone>> {
    let Some(process) = held.launch().and_then(|launch| launch.process) else {
        return Ok(None);
    };
    let world = fleet.engine.world;
    let leads_its_group = || {
        // Group 1 would be every process.
        process.pgid == process.identity.pid
            && process.pgid > 1
            && matches!(world.look_up(process.identity.pid), Lookup::Running(now)
                if now.identity == process.identity && now.pgid == process.pgid)
    };
    for signal in [Signal::Terminate, Signal::Kill] {
        // Without the list of processes, nothing would show whether the signal worked.
        fleet.view.group_members(process.pgid)?;
        // Someone who cancels cuts a wait short. That is no reason to use more force.
        if fleet.engine.is_canceled() || !leads_its_group() {
            return Ok(None);
        }
        world.signal_group(process.pgid, signal);
        entry.signaled.push(signal);
        entry.action = Action::Stopped;
        if signal == Signal::Terminate
            && let Some(gone) = held.wait_until_gone(STEP_WAIT, WAIVERS)
        {
            return Ok(Some(gone));
        }
    }
    Ok(None)
}

/// Records of an AVD that was deleted. There is no folder to look at, so an emulator is
/// known only by name, and one that is not the record's own launch is never stopped.
fn recover_orphans(fleet: &Fleet, avd: &str, ids: Vec<String>) -> Result<Vec<Entry>> {
    let corrupt = fleet.records().corrupt.clone();
    let mut entries: Vec<Entry> = corrupt
        .into_iter()
        .filter(|corrupt| name_key(&corrupt.name) == name_key(avd))
        .map(Entry::corrupt)
        .collect();
    if ids.is_empty() && entries.is_empty() {
        return Err(nothing_to_recover(avd));
    }
    for id in ids {
        if let Some(held) = fleet.hold(&id) {
            entries.push(recover_record(fleet, held, clear_orphan)?);
        }
    }
    finish(avd, entries, &[])
}

fn clear_orphan<'s>(fleet: &'s Fleet<'s>, held: Held<'s>, entry: &mut Entry) -> Result<()> {
    if !held.is_launch_alive()? {
        match held.wait_until_gone(Duration::ZERO, WAIVERS) {
            Some(gone) => {
                held.remove_gone(gone)?;
                entry.action = Action::Removed;
            }
            None => entry.keep(Code::LeaseNotGone),
        }
        return Ok(());
    }
    let stopping = held.mark_stopping()?;
    let gone = signal_launch(fleet, &stopping, entry)?.or_else(|| {
        // Only a signal gives a reason to wait.
        let time = if entry.signaled.is_empty() {
            Duration::ZERO
        } else {
            STEP_WAIT
        };
        stopping.wait_until_gone(time, WAIVERS)
    });
    match gone {
        Some(gone) => {
            stopping.remove_gone(gone)?;
            if entry.action == Action::Kept {
                entry.action = Action::Removed;
            }
        }
        None => entry.keep(Code::LeaseNotGone),
    }
    Ok(())
}
