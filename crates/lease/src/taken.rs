//! Whether someone without a lease may change a device.

use crate::acquire::in_use;
use crate::engine::Engine;
use crate::error::Refusal;
use crate::fleet::Fleet;
use crate::records::{Record, name_key};
use crate::store::{Records, Stored};
use crate::view::{View, emulator_port};
use crate::{Code, Result};

impl Engine<'_> {
    /// Refuses if the device is leased, reserved or on hold, or if nobody can tell. `serial`
    /// is what adb calls it. This changes nothing, and what it says is true only for now: a
    /// lease that someone takes a moment later does not stop what the caller then does.
    pub fn refuse_if_taken(&self, serial: &str) -> Result<()> {
        let is_emulator = emulator_port(serial).is_some();
        // A phone's name can also hide an emulator that was added by its address.
        if self.store.read()?.is_empty() && (is_emulator || self.store.read_phones()?.is_empty()) {
            return Ok(());
        }
        if is_emulator {
            self.refuse_if_emulator_is_taken(serial)
        } else {
            self.refuse_if_phone_is_taken(serial)
        }
    }

    fn refuse_if_emulator_is_taken(&self, serial: &str) -> Result<()> {
        let fleet = Fleet::open(self)?;
        let Some((name, path)) = fleet.view.avd_of_this(serial)? else {
            let refusal = Refusal::new(
                Code::EmulatorNotRunning,
                format!("{serial} is not a running emulator."),
            );
            return Err(refusal.with("serial", serial).into());
        };
        // Only a program that looks like an emulator has no AVD.
        let Some(name) = name else { return Ok(()) };
        let records = fleet.records();
        let found = records.about(&fleet.view, serial, &name, path.as_deref())?;
        let ids: Vec<String> = found.iter().map(|it| it.record.id.clone()).collect();
        drop(records);
        let held = ids.iter().filter_map(|id| fleet.hold(id));
        match held.filter_map(|held| in_use(&fleet, &name, &held)).next() {
            Some(refusal) => Err(refusal.into()),
            None => Ok(()),
        }
    }
}

impl Records<Record> {
    /// The records about the emulator that runs as `serial` and gave this AVD name. `path` is
    /// the AVD's folder, if this Mac has it. Refuses if they do not say who has it.
    pub(crate) fn about(
        &self,
        view: &View,
        serial: &str,
        name: &str,
        path: Option<&str>,
    ) -> std::result::Result<Vec<&Stored<Record>>, Refusal> {
        if let Some(path) = path {
            let found = self.only_one(path, &view.aliases(path))?;
            return Ok(found.into_iter().collect());
        }
        // An AVD that this Mac does not have, or that was renamed or deleted while it ran.
        let key = name_key(name);
        if let Some(corrupt) = self.corrupt.iter().find(|it| name_key(&it.name) == key) {
            return Err(Refusal::new(
                Code::LeaseCorruptRecord,
                format!("The record of {name} is corrupt: {}", corrupt.reason),
            )
            .with("file", corrupt.file.to_string_lossy()));
        }
        let found = self.valid.iter();
        Ok(found
            .filter(|it| name_key(&it.record.avd) == key || it.record.is_on(serial))
            .collect())
    }
}
