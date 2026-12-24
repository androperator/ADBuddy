//! Whether someone without a lease may change a device.

use crate::acquire::in_use;
use crate::engine::Engine;
use crate::error::Refusal;
use crate::fleet::{Fleet, texts};
use crate::records::name_key;
use crate::view::emulator_port;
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
        if let Some(path) = path {
            fleet.check_conflict(&path)?;
            let refusal = fleet
                .held_of(&path)
                .pop()
                .and_then(|held| in_use(&fleet, &name, &held));
            return refusal.map_or(Ok(()), |refusal| Err(refusal.into()));
        }

        // An AVD that this Mac does not have, or that was renamed or deleted while it ran.
        let records = fleet.records();
        let key = name_key(&name);
        let corrupt = records.corrupt.iter().find(|it| name_key(&it.name) == key);
        if let Some(corrupt) = corrupt {
            return Err(Refusal::new(
                Code::LeaseCorruptRecord,
                format!("The record of {name} is corrupt: {}", corrupt.reason),
            )
            .with("file", texts(std::slice::from_ref(&corrupt.file)).pop())
            .into());
        }
        let found = records.valid.iter().map(|stored| &stored.record);
        let ids: Vec<String> = found
            .filter(|record| {
                name_key(&record.avd) == key
                    || record.place().is_some_and(|place| place.serial == serial)
            })
            .map(|record| record.id.clone())
            .collect();
        drop(records);
        let held = ids.iter().filter_map(|id| fleet.hold(id));
        match held.filter_map(|held| in_use(&fleet, &name, &held)).next() {
            Some(refusal) => Err(refusal.into()),
            None => Ok(()),
        }
    }
}
