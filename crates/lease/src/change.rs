//! Making, replacing and deleting AVDs, which nobody may be using meanwhile.
//!
//! The older tool runs `avdmanager` while it holds the lock, and files a record for it. Here
//! only the moves into place and out of it happen under the lock, so there is no record.

use std::collections::HashSet;
use std::path::Path;

use adbuddy_core::avd_files::{Built, Deleted};

use crate::acquire::in_use;
use crate::avds::{self, Avd};
use crate::engine::Engine;
use crate::error::Refusal;
use crate::fleet::Fleet;
use crate::ordinary::no_avd;
use crate::records::{Kind, name_key};
use crate::view::CannotTell;
use crate::{Code, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    Create,
    /// Also makes one that is not there.
    Replace,
    Delete,
}

/// What the AVD home has under a name.
#[derive(Clone, Debug)]
pub struct Files {
    /// The name as the `.ini` file has it, if there is one.
    pub name: Option<String>,
    /// Where the folder of a new AVD would be, with symbolic links resolved.
    pub folder: String,
    pub has_folder: bool,
}

impl Engine<'_> {
    /// Makes an AVD with `build`, which runs without the lock. Returns its name.
    pub fn create_avd(
        &self,
        name: &str,
        replace: bool,
        build: impl FnOnce(&Path, &str) -> adbuddy_core::Result<Built>,
    ) -> Result<String> {
        let change = if replace {
            Change::Replace
        } else {
            Change::Create
        };
        // Said before the work rather than after it.
        let name = {
            let fleet = Fleet::open_unless_paused(self)?;
            check(&fleet, name, change)?
        };
        let built = build(&self.world.avd_home(), &name)?;
        let trash = {
            let fleet = Fleet::open_unless_paused(self)?;
            check(&fleet, &name, change)?;
            self.refuse_if_canceled()?;
            self.world.swap(fleet.section(), &name, Some(&built))?
        };
        // This takes time, and nobody has to wait for it.
        drop(trash);
        Ok(name)
    }

    /// Deletes an AVD, or what is left of one.
    pub fn delete_avd(&self, name: &str) -> Result<Deleted> {
        let (avd, trash) = {
            let fleet = Fleet::open_unless_paused(self)?;
            let name = check(&fleet, name, Change::Delete)?;
            self.refuse_if_canceled()?;
            let trash = self.world.swap(fleet.section(), &name, None)?;
            (name, trash)
        };
        drop(trash);
        Ok(Deleted { avd, deleted: true })
    }
}

/// Makes sure that nobody has the AVD or anything its files would replace. Returns the name as
/// the files have it.
fn check(fleet: &Fleet, name: &str, change: Change) -> Result<String> {
    let files = fleet.engine.world.avd_files(name);
    let files = files.map_err(CannotTell::Fleet)?;
    let avds = fleet.view.avds();
    let avd = avds::find(avds, name);
    // Most Macs take small and capital letters for the same.
    let is_target = |path: &str| path.to_lowercase() == files.folder.to_lowercase();

    match avd {
        Some(avd) => {
            fleet.reconcile(&avd.path)?;
            fleet.check_conflict(&avd.path)?;
            // Whoever wants a new AVD does not have to know who uses this one.
            if change == Change::Create {
                return Err(adbuddy_core::emulator::already_exists(name).into());
            }
            check_unused(fleet, avd)?;
        }
        None => check_name(fleet, name)?,
    }
    let user = avds.iter().find(|avd| is_target(&avd.path));
    let check_records = || {
        let records = fleet.records();
        let mut records = records.valid.iter().map(|stored| &stored.record);
        match records.find(|record| is_target(&record.path)) {
            Some(record) => {
                let avd = &record.avd;
                let message = format!("A record of {avd} is about {}.", files.folder);
                Err(Refusal::new(Code::LeaseReserved, message)
                    .with("avd", avd.clone())
                    .with("path", files.folder.clone()))
            }
            None => Ok(()),
        }
    };
    if change == Change::Delete {
        let name = files.name.clone().ok_or_else(|| no_avd(name))?;
        // A folder that no other AVD has goes too, even if this one's is elsewhere.
        if user.is_none() && files.has_folder {
            check_records()?;
        }
        return Ok(name);
    }

    let has_files = files.name.is_some() || files.has_folder;
    if change == Change::Create && user.is_none() && has_files {
        return Err(adbuddy_core::emulator::already_exists(name).into());
    }
    if !avd.is_some_and(|avd| is_target(&avd.path)) {
        if let Some(user) = user {
            let message = format!("{} is the folder of {}.", files.folder, user.name);
            return Err(Refusal::new(Code::AvdFolderShared, message)
                .with("avd", name)
                .with("sharedWith", user.name.clone())
                .with("path", files.folder)
                .into());
        }
        check_records()?;
    }
    Ok(files.name.unwrap_or_else(|| name.into()))
}

fn check_unused(fleet: &Fleet, avd: &Avd) -> Result<()> {
    let held = fleet.held_of(&avd.path).pop();
    if let Some(refusal) = held.and_then(|held| in_use(fleet, &avd.name, &held)) {
        return Err(refusal.into());
    }
    if fleet.is_running(&avd.path)? {
        let serial = fleet.view.serials_of(&avd.path)?.into_iter().next();
        return Err(is_running(&avd.name).with("serial", serial).into());
    }
    Ok(())
}

/// No AVD has the name. One that was deleted may still run, or have a record, and only
/// `recover` can tell whether that can go.
fn check_name(fleet: &Fleet, name: &str) -> Result<()> {
    let is_name = |other: &str| name_key(other) == name_key(name);
    {
        let records = fleet.records();
        if let Some(corrupt) = records.corrupt.iter().find(|it| is_name(&it.name)) {
            let message = format!(
                "The record filed under {name} is corrupt: {}",
                corrupt.reason
            );
            return Err(Refusal::new(Code::LeaseCorruptRecord, message)
                .with("file", corrupt.file.to_string_lossy())
                .into());
        }
    }
    let found = {
        let records = fleet.records();
        let mut records = records.valid.iter().map(|stored| &stored.record);
        let found = records.find(|record| is_name(&record.avd));
        found.map(|record| record.id.clone())
    };
    if let Some(held) = found.and_then(|id| fleet.hold(&id)) {
        return Err(match in_use(fleet, name, &held) {
            Some(refusal) if matches!(held.kind, Kind::Lease { .. }) => refusal,
            _ => has_record(name),
        }
        .into());
    }
    if fleet
        .view
        .is_running("", &HashSet::from([name_key(name)]))?
    {
        return Err(is_running(name).with("deleted", true).into());
    }
    Ok(())
}

fn has_record(name: &str) -> Refusal {
    let message = format!("There is a record of {name}, which is not an AVD.");
    Refusal::new(Code::LeaseReserved, message)
        .with("avd", name)
        .with("recover", true)
}

fn is_running(name: &str) -> Refusal {
    let message = format!("{name} is running.");
    Refusal::new(Code::EmulatorAlreadyRunning, message).with("avd", name)
}
