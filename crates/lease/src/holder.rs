//! Who has leased one device.
//!
//! This takes no lock and asks no other device, so that it neither waits for anyone nor
//! fails because of them. It says that nobody has the device only if that is certain.
//!
//! Without the lock, records can change at any time. So they are read until they stay the
//! same. If the records alone do not answer, the device is asked what it is, and then they are
//! read again: a lease that somebody got meanwhile has to show.

use std::time::Duration;

use adbuddy_core::wire::Listed;
use serde::Serialize;

use crate::engine::{self, Engine};
use crate::error::Refusal;
use crate::fleet::texts;
use crate::phones::{Named, cannot_identify, hold_of, record_of};
use crate::records::{Kind, PhoneRecord, Record};
use crate::status::{self, Hold};
use crate::store::{Records, Stored};
use crate::view::{View, emulator_port};
use crate::{Code, Error, Result, marks};

/// How often, and how long apart, to read records that keep changing.
const TRIES: u32 = 100;
const PAUSE: Duration = Duration::from_millis(5);

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DeviceHolder {
    /// The serial that was asked for.
    pub device: String,
    /// `None` if nobody has leased it.
    pub holder: Option<LeaseOn>,
    pub hold: Option<Hold>,
}

/// A lease, as [`Engine::status`] has it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum LeaseOn {
    Emulator(status::Record),
    Phone(engine::Holder),
}

impl Engine<'_> {
    /// Who has leased the device that adb calls `serial`. A lease that is no longer in force
    /// counts, because its holder may still renew it. Changes nothing.
    pub fn holder(&self, serial: &str) -> Result<DeviceHolder> {
        self.refuse_if_canceled()?;
        let (holder, hold) = if emulator_port(serial).is_some() {
            (self.emulator_lease(serial)?.map(LeaseOn::Emulator), None)
        } else {
            let record = self.phone_record_of(serial)?;
            let holder = record.as_ref().and_then(|record| self.phone_holder(record));
            (
                holder.map(LeaseOn::Phone),
                record.as_ref().and_then(hold_of),
            )
        };
        Ok(DeviceHolder {
            device: serial.into(),
            holder,
            hold,
        })
    }

    pub(crate) fn settled<T: PartialEq>(
        &self,
        read: impl Fn() -> Result<Records<T>>,
    ) -> Result<Records<T>> {
        settle(read, || {
            self.refuse_if_canceled()?;
            self.world.sleep(PAUSE);
            Ok(())
        })
    }

    /// The emulators' records, without those that a newer one has replaced. Whoever wrote
    /// the newer one may not have removed them yet.
    fn emulator_records(&self) -> Result<Records<Record>> {
        let mut records = self.settled(|| self.store.read())?;
        let is_replaced = |old: &Stored<Record>| {
            let mut others = records.valid.iter().filter(|it| it.file != old.file);
            others.any(|it| it.record.replaces() == Some(&old.record.id))
                && marks::is_replaceable(self.world, &old.record)
        };
        let replaced = records.valid.iter().map(is_replaced).collect::<Vec<_>>();
        let mut replaced = replaced.into_iter();
        records.valid.retain(|_| replaced.next() == Some(false));
        Ok(records)
    }

    fn emulator_lease(&self, serial: &str) -> Result<Option<status::Record>> {
        let as_status = |record: &Record| status::record(self.world, record);
        let records = self.emulator_records()?;
        if records.is_empty() {
            return Ok(None);
        }
        if let Some(record) = self.lease_that_still_runs(&records, serial)? {
            return Ok(Some(as_status(record)));
        }

        self.world.prepare(self.cancel)?;
        let view = View::new(self.world)?;
        let running = view.avd_at(serial)?;
        let records = self.emulator_records()?;
        let found = match running {
            Some((Some(name), path)) => records.about(&view, serial, &name, path.as_deref())?,
            // Only a program that looks like an emulator has no AVD.
            Some((None, _)) => return Ok(None),
            None => records.of_absent(serial)?,
        };
        let is_lease = |it: &&Stored<Record>| matches!(it.record.kind, Kind::Lease { .. });
        let leases: Vec<_> = found.into_iter().filter(is_lease).collect();
        if leases.len() > 1 {
            let files: Vec<_> = leases.iter().map(|it| it.file.clone()).collect();
            return Err(Refusal::new(
                Code::LeaseConflictingRecords,
                format!("More than one lease could be the one on {serial}."),
            )
            .with("avd", leases[0].record.avd.clone())
            .with("files", texts(&files))
            .into());
        }
        Ok(leases.first().map(|it| as_status(&it.record)))
    }

    /// The lease on `serial`, if its record alone proves that. No emulator is asked.
    ///
    /// Only for leases: that nobody has an emulator needs more proof, because its process
    /// may be ending while another one already has its port.
    fn lease_that_still_runs<'r>(
        &self,
        records: &'r Records<Record>,
        serial: &str,
    ) -> Result<Option<&'r Record>> {
        let here = records.valid.iter().map(|stored| &stored.record);
        let mut here = here.filter(|record| record.is_on(serial));
        let (Some(record), None) = (here.next(), here.next()) else {
            return Ok(None);
        };
        let process = match (record.session(), record.launch()) {
            (Some(session), _) => Some(session.process),
            (None, Some(launch)) => launch.process.map(|process| process.identity),
            (None, None) => None,
        };
        let view = View::new(self.world)?;
        let still_runs = process.is_some_and(|process| view.matches(process));
        if !still_runs || !matches!(record.kind, Kind::Lease { .. }) {
            return Ok(None);
        }
        records.only_one(&record.path, &view.aliases(&record.path))?;
        Ok(Some(record))
    }

    fn phone_record_of(&self, serial: &str) -> Result<Option<PhoneRecord>> {
        let read = || self.settled(|| self.store.read_phones());
        let recorded = |records, phone: &str| {
            let stored = record_of(records, phone)?;
            Ok::<_, Error>(stored.map(|stored| stored.record))
        };
        let records = read()?;
        let no_phone_is_held = records.is_empty();
        // A phone's name can also hide an emulator that was added by its address.
        if no_phone_is_held && self.settled(|| self.store.read())?.is_empty() {
            return Ok(None);
        }
        // Over USB, adb knows a phone by its hardware serial.
        if let Some(record) = recorded(records, serial)? {
            return Ok(Some(record));
        }

        let listed = self.world.devices();
        // Only what adb lists: `localhost` alone means an emulator at `localhost:5555`.
        let is_listed = |devices: &Vec<Listed>| devices.iter().any(|it| it.serial == serial);
        if no_phone_is_held && is_usb_name(serial) && listed.as_ref().is_ok_and(is_listed) {
            return Ok(None);
        }
        let had_server = listed.is_ok();
        match self.named(serial)? {
            Named::Phone(phone) => recorded(read()?, &phone),
            Named::Unleasable => Ok(None),
            Named::Emulator => {
                self.refuse_unless_no_avd_is_leased(serial)?;
                Ok(None)
            }
            Named::Nothing if !had_server => Err(Error::CannotTell(format!(
                "The adb server started just now, and may not list {serial} yet. Try again."
            ))),
            Named::Nothing => {
                let listed = self.world.devices().map_err(Error::CannotTell)?;
                if listed.iter().any(|it| it.serial == serial)
                    || is_other_name(serial, listed.iter().map(|it| it.serial.as_str()))
                {
                    let what = "is not listed by adb, but may be another name of a leased device.";
                    return Err(cannot_identify(serial, what).into());
                }
                Ok(None)
            }
        }
    }
}

fn settle<T: PartialEq>(
    read: impl Fn() -> Result<Records<T>>,
    pause: impl Fn() -> Result<()>,
) -> Result<Records<T>> {
    let mut last = read()?;
    for _ in 0..TRIES {
        let next = read()?;
        if next == last && !next.has_gap {
            return Ok(next);
        }
        last = next;
        pause()?;
    }
    let message = "The lease records keep changing.";
    Err(Refusal::new(Code::LeaseLockTimeout, message)
        .with("retryable", true)
        .into())
}

/// Whether a serial that adb lists is surely that of a device on USB, which no emulator is.
/// Over the network, adb lists a device by its address, with a colon, or by its mDNS name,
/// which begins with `adb-` and has dots.
fn is_usb_name(serial: &str) -> bool {
    let is_plain = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    serial.chars().all(is_plain)
        && !["adb-", "emulator-"]
            .iter()
            .any(|it| serial.starts_with(it))
}

/// Whether adb may take `name` for a device that it lists under another name: by what it is,
/// such as `model:Pixel_9`, or by its address without the port.
fn is_other_name<'s>(name: &str, mut listed: impl Iterator<Item = &'s str>) -> bool {
    let kinds = ["usb:", "product:", "model:", "device:", "tcp:", "udp:"];
    kinds.iter().any(|kind| name.starts_with(kind))
        || listed.any(|serial| {
            let rest = serial.strip_prefix(name);
            rest.is_some_and(|rest| rest.starts_with(':'))
        })
}

impl Records<Record> {
    /// The records that name an emulator that does not run. Refuses if one that cannot be
    /// read may do so.
    fn of_absent(&self, serial: &str) -> std::result::Result<Vec<&Stored<Record>>, Refusal> {
        let found: Vec<_> = self
            .valid
            .iter()
            .filter(|it| it.record.is_on(serial))
            .collect();
        match self.corrupt.first() {
            Some(corrupt) if found.is_empty() => Err(Refusal::new(
                Code::LeaseCorruptRecord,
                format!(
                    "{serial} does not run, and a corrupt record may be about it: {}",
                    corrupt.reason
                ),
            )
            .with("file", corrupt.file.to_string_lossy())),
            _ => Ok(found),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    /// Reads these in turn, over and over: how many records there are, and whether one was
    /// gone. Returns how many there were in the end.
    fn settle_on(looks: &[(u32, bool)]) -> Result<usize> {
        let turn = Cell::new(0);
        let read = || {
            let (count, has_gap) = looks[turn.get() % looks.len()];
            turn.set(turn.get() + 1);
            let stored = |record| Stored {
                file: "/f".into(),
                record,
            };
            Ok(Records {
                valid: (0..count).map(stored).collect(),
                corrupt: Vec::new(),
                has_gap,
            })
        };
        Ok(settle(read, || Ok(()))?.valid.len())
    }

    #[test]
    fn records_count_once_they_stay_the_same() {
        assert_eq!(settle_on(&[(1, false)]).unwrap(), 1);
        // The old file was gone and the new one not listed, once or twice in a row.
        let looks = [(0, false), (0, true), (0, true), (2, false), (2, false)];
        assert_eq!(settle_on(&looks).unwrap(), 2);
        for looks in [&[(1, false), (2, false)][..], &[(0, true)]] {
            let error = settle_on(looks).unwrap_err();
            assert_eq!(error.code(), Code::LeaseLockTimeout);
        }
    }
}
