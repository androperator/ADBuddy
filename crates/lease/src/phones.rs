//! Leases on phones.
//!
//! A phone is known by its hardware serial, so that USB and Wi-Fi are one phone. Leases only
//! ever read a phone, and never while they hold the lock. So each operation finds the phone
//! first, and then decides by its record in one lock section.
//!
//! The phone's owner can put it on hold. That ends its lease and keeps others off.

use std::collections::BTreeSet;
use std::time::Duration;

use serde::Serialize;
use serde_json::json;

use crate::acquire::RETRY;
use crate::engine::{Engine, Expiry, Holder, Permit, why_ended};
use crate::error::Refusal;
use crate::fleet::name_lease;
use crate::records::{Owner, PhoneKind, PhoneRecord, is_phone_serial};
use crate::status::{Hold, PhoneStatus, State};
use crate::store::{LOCK_WAIT, Records, Section, Stored};
use crate::time::Time;
use crate::view::emulator_port;
use crate::world::Answer;
use crate::{Code, Error, Result};

const PROBE: &str = "getprop ro.serialno; getprop ro.product.model; getprop ro.kernel.qemu; \
                     getprop ro.boot.qemu; cat /proc/sys/kernel/random/boot_id";

#[derive(Clone, Debug)]
pub struct Request {
    /// The hardware serial, or any name that adb has for the phone now.
    pub phone: String,
    pub purpose: String,
    /// Without a host, it is this Mac.
    pub owner: Owner,
    pub time: Duration,
    /// How long to wait for a phone that is in use or away.
    pub wait: Duration,
    /// Take over from a lease that is no longer in force.
    pub reclaim: bool,
}

/// A phone that answers now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Connected {
    /// The hardware serial.
    pub phone: String,
    pub model: Option<String>,
    /// The name to use with `adb -s`. It can change when the phone reconnects.
    pub serial: String,
    /// Every name that adb has for it.
    pub transports: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Checked {
    pub lease: String,
    #[serde(flatten)]
    pub phone: Connected,
    #[serde(flatten)]
    pub expires: Expiry,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Acquired {
    #[serde(flatten)]
    pub lease: Checked,
    /// The lease that this one took over from.
    pub reclaimed: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Renewed {
    pub lease: String,
    pub phone: String,
    #[serde(flatten)]
    pub expires: Expiry,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Released {
    /// The lease that ended.
    pub released: String,
    pub phone: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OnHold {
    pub phone: String,
    pub model: Option<String>,
    pub note: Option<String>,
    pub since: Time,
    /// Whose lease this ended.
    pub ended: Option<Holder>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Unheld {
    pub phone: String,
    /// Whether it was on hold.
    pub removed: bool,
}

/// A device that adb lists, but that did not say which phone it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Unidentified {
    pub serial: String,
    pub reason: String,
}

/// One name that adb has for a device other than a local emulator.
pub(crate) struct Transport {
    serial: String,
    /// The connection's number and what is at its end.
    device: Answer<(u64, Device)>,
}

enum Device {
    Phone {
        phone: String,
        model: Option<String>,
        boot_id: Option<String>,
    },
    /// Added with `adb connect`.
    Emulator,
}

/// What a serial of adb's means, other than that of a local emulator.
pub(crate) enum Named {
    Nothing,
    /// The hardware serial.
    Phone(String),
    /// A phone without a usable hardware serial, which nobody can lease.
    Unleasable,
    /// Added with `adb connect`.
    Emulator,
}

/// What a phone's record says to someone who wants a lease.
enum Offer {
    Free { reclaimed: Option<String> },
    Later(Refusal),
}

// Finding a phone, without the lock

impl Engine<'_> {
    pub(crate) fn transports(&self) -> Result<Vec<Transport>> {
        self.transports_that(|_| true)
    }

    /// Asks only the devices with such a serial.
    fn transports_that(&self, is_wanted: impl Fn(&str) -> bool) -> Result<Vec<Transport>> {
        self.world.prepare(self.cancel)?;
        let mut devices = self.world.devices().map_err(Error::CannotTell)?;
        devices.retain(|it| emulator_port(&it.serial).is_none() && is_wanted(&it.serial));
        let ready = devices.iter().filter(|device| device.state == "device");
        let ready: Vec<String> = ready.map(|device| device.serial.clone()).collect();
        let mut answers = self.world.shell_each(&ready, PROBE).into_iter();
        let mut read = |state: String| {
            if state != "device" {
                return Err(state);
            }
            let output = answers.next().ok_or("it was not asked")??;
            let device = Device::read(&String::from_utf8_lossy(&output.stdout));
            Ok((output.transport, device))
        };
        Ok(devices
            .into_iter()
            .map(|device| Transport {
                device: read(device.state),
                serial: device.serial,
            })
            .collect())
    }

    /// The connected phone that a caller names, by hardware serial or as adb does.
    fn find_phone(&self, name: &str) -> Result<Connected> {
        let not_a_phone = || {
            Refusal::new(
                Code::UnsupportedDevice,
                format!("{name} is an emulator. Lease its AVD instead."),
            )
            .with("serial", name)
        };
        if emulator_port(name).is_some() {
            return Err(not_a_phone().into());
        }
        let transports = self.transports()?;
        let mut matches: Vec<&str> = Vec::new();
        for transport in &transports {
            match &transport.device {
                Ok((_, Device::Emulator)) if transport.serial == name => {
                    return Err(not_a_phone().into());
                }
                Ok((_, Device::Phone { phone, .. }))
                    if (transport.serial == name || phone == name)
                        && !matches.contains(&phone.as_str()) =>
                {
                    matches.push(phone);
                }
                _ => {}
            }
        }
        if matches.len() > 1 {
            return Err(Refusal::new(
                Code::PhoneUnidentified,
                format!("{name} names more than one phone."),
            )
            .with("phones", matches)
            .into());
        }
        Ok(connected(
            &transports,
            matches.first().unwrap_or(&name),
            Some(name),
        )?)
    }
}

impl Device {
    /// Reads what [`PROBE`] prints. A phone may define the emulator's properties as 0.
    fn read(output: &str) -> Self {
        let mut lines = output.split('\n').map(str::trim);
        let mut next = || lines.next().unwrap_or_default();
        let (phone, model, kernel, boot, boot_id) = (next(), next(), next(), next(), next());
        if kernel == "1" || boot == "1" {
            return Self::Emulator;
        }
        let known = |text: &str| (!text.is_empty()).then(|| text.to_owned());
        Self::Phone {
            phone: phone.into(),
            model: known(model),
            boot_id: known(boot_id),
        }
    }
}

pub(crate) fn cannot_identify(serial: &str, what: &str) -> Refusal {
    Refusal::new(Code::PhoneUnidentified, format!("{serial} {what}")).with("serial", serial)
}

fn unidentified(transports: &[Transport]) -> Vec<Unidentified> {
    let silent = transports.iter().filter_map(|transport| {
        Some(Unidentified {
            serial: transport.serial.clone(),
            reason: transport.device.as_ref().err()?.clone(),
        })
    });
    silent.collect()
}

/// The phone with this hardware serial. Of its names, `preferred` is used if it can be.
fn connected(
    transports: &[Transport],
    phone: &str,
    preferred: Option<&str>,
) -> std::result::Result<Connected, Refusal> {
    let mut names = Vec::new();
    let mut boots = Vec::new();
    let mut model = None;
    for transport in transports {
        if let Ok((
            _,
            Device::Phone {
                phone: this,
                model: its_model,
                boot_id,
            },
        )) = &transport.device
            && this == phone
        {
            names.push(transport.serial.clone());
            boots.push(boot_id);
            model = model.or_else(|| its_model.clone());
        }
    }
    names.sort();
    let Some(first) = names.first() else {
        return Err(Refusal::new(
            Code::PhoneNotConnected,
            format!("No connected phone answers as {phone}."),
        )
        .with("phone", phone)
        .with("unreadable", json!(unidentified(transports))));
    };
    if !is_phone_serial(phone) {
        return Err(Refusal::new(
            Code::PhoneUnidentified,
            format!("The phone on {first} has no usable hardware serial."),
        )
        .with("transports", names));
    }
    // Some devices share a serial from the factory. One phone has one boot ID.
    if boots.len() > 1 && (boots[0].is_none() || boots.iter().any(|boot| *boot != boots[0])) {
        return Err(Refusal::new(
            Code::PhoneUnidentified,
            format!(
                "{} have the same hardware serial, but may not be one phone.",
                names.join(" and ")
            ),
        )
        .with("phone", phone)
        .with("transports", names));
    }
    let serial = [preferred, Some(phone)]
        .into_iter()
        .flatten()
        .find(|name| names.iter().any(|it| it == name))
        .unwrap_or(first)
        .to_owned();
    Ok(Connected {
        phone: phone.into(),
        model,
        serial,
        transports: names,
    })
}

/// Every phone on record or connected, and what could not be identified.
pub(crate) fn status(
    engine: &Engine,
    transports: &[Transport],
) -> Result<(Vec<PhoneStatus>, Vec<Unidentified>)> {
    let records = engine.store.read_phones()?;
    let mut unidentified = unidentified(transports);
    let mut phones: BTreeSet<&str> = BTreeSet::new();
    phones.extend(records.valid.iter().map(|it| it.record.phone.as_str()));
    phones.extend(records.corrupt.iter().map(|it| it.name.as_str()));
    phones.extend(transports.iter().filter_map(|it| match &it.device {
        Ok((_, Device::Phone { phone, .. })) => Some(phone.as_str()),
        _ => None,
    }));
    let mut rows = Vec::new();
    for phone in phones {
        let stored = records.valid.iter().find(|it| it.record.phone == phone);
        let corrupt = records.corrupt.iter().find(|it| it.name == phone);
        let found = connected(transports, phone, None);
        if let Err(refusal) = &found
            && refusal.code == Code::PhoneUnidentified
        {
            let names = refusal.details["transports"].as_array().into_iter();
            unidentified.extend(names.flatten().map(|name| Unidentified {
                serial: name.as_str().unwrap_or_default().into(),
                reason: refusal.message.clone(),
            }));
            if stored.is_none() && corrupt.is_none() {
                continue;
            }
        }
        let found = found.ok();
        let record = stored.map(|stored| &stored.record);
        let holder = record.and_then(|record| engine.phone_holder(record));
        let hold = record.and_then(hold_of);
        let state = match &holder {
            _ if corrupt.is_some() => State::Corrupt,
            _ if hold.is_some() => State::Hold,
            Some(holder) if holder.stale_reason.is_some() => State::Stale,
            Some(_) => State::Leased,
            None => State::Free,
        };
        let model = found.as_ref().and_then(|found| found.model.clone());
        rows.push(PhoneStatus {
            phone: phone.into(),
            model: model.or_else(|| record?.model.clone()),
            serial: found.as_ref().map(|found| found.serial.clone()),
            transports: found.map(|found| found.transports).unwrap_or_default(),
            state,
            holder,
            hold,
            record_file: stored
                .map(|stored| stored.file.clone())
                .or_else(|| Some(corrupt?.file.clone())),
        });
    }
    Ok((rows, unidentified))
}

pub(crate) fn hold_of(record: &PhoneRecord) -> Option<Hold> {
    match &record.kind {
        PhoneKind::Hold {
            note,
            created_at,
            ended_lease,
        } => Some(Hold {
            note: note.clone(),
            since: *created_at,
            ended_lease: ended_lease.clone(),
        }),
        PhoneKind::Lease { .. } => None,
    }
}

/// The phone's record. Refuses a corrupt one.
pub(crate) fn record_of(
    records: Records<PhoneRecord>,
    phone: &str,
) -> std::result::Result<Option<Stored<PhoneRecord>>, Refusal> {
    if let Some(corrupt) = records.corrupt.iter().find(|it| it.name == phone) {
        return Err(Refusal::new(
            Code::LeaseCorruptRecord,
            format!("This phone's record is corrupt: {}", corrupt.reason),
        )
        .with("phone", phone)
        .with("file", corrupt.file.to_string_lossy()));
    }
    let mut valid = records.valid.into_iter();
    Ok(valid.find(|stored| stored.record.phone == phone))
}

// Records, with the lock

impl Engine<'_> {
    fn lock(&self) -> Result<Section<'_>> {
        self.store.lock(LOCK_WAIT, self.cancel)
    }

    fn phone_record(&self, _: &Section, phone: &str) -> Result<Option<Stored<PhoneRecord>>> {
        Ok(record_of(self.store.read_phones()?, phone)?)
    }

    /// The phone that this lease is on, or was until a hold ended it. It only tells phone
    /// leases from others: whoever acts on the lease reads the record again, with the lock.
    pub fn phone_of(&self, lease: &str) -> Result<Option<String>> {
        let records = self.store.read_phones()?.valid.into_iter();
        let mut phones = records.map(|stored| stored.record).filter(|record| {
            let id = match &record.kind {
                PhoneKind::Lease { id, .. } => Some(id),
                PhoneKind::Hold { ended_lease, .. } => ended_lease.as_ref(),
            };
            id.is_some_and(|id| id == lease)
        });
        Ok(phones.next().map(|record| record.phone))
    }

    /// Refuses if a hold ended the lease.
    pub(crate) fn phone_lease(
        &self,
        _: &Section,
        lease: &str,
    ) -> Result<(Stored<PhoneRecord>, Time)> {
        for stored in self.store.read_phones()?.valid {
            match &stored.record.kind {
                PhoneKind::Lease { id, expires_at, .. } if id == lease => {
                    let until = *expires_at;
                    return Ok((stored, until));
                }
                PhoneKind::Hold { ended_lease, .. } if ended_lease.as_deref() == Some(lease) => {
                    return Err(on_hold(&stored.record).into());
                }
                _ => {}
            }
        }
        Err(
            Refusal::new(Code::LeaseNotFound, format!("There is no lease {lease}."))
                .with("lease", lease)
                .into(),
        )
    }

    fn phone_lease_in_force(&self, lock: &Section, lease: &str) -> Result<(String, Expiry)> {
        let (stored, until) = self.phone_lease(lock, lease)?;
        let now = self.world.now();
        if until <= now {
            return Err(Refusal::new(
                Code::LeaseExpired,
                format!("Lease {lease} has expired. Renew it."),
            )
            .with("lease", lease)
            .with("phone", stored.record.phone)
            .into());
        }
        Ok((stored.record.phone, Expiry::new(until, now)))
    }

    /// Who leases the phone. `None` if it is on hold.
    pub(crate) fn phone_holder(&self, record: &PhoneRecord) -> Option<Holder> {
        let PhoneKind::Lease {
            id,
            owner,
            purpose,
            expires_at,
            ..
        } = &record.kind
        else {
            return None;
        };
        Some(Holder {
            lease: id.clone(),
            owner: owner.clone(),
            purpose: purpose.clone(),
            expires: Expiry::new(*expires_at, self.world.now()),
            stale_reason: why_ended(self.world, owner, *expires_at),
        })
    }

    fn offer(&self, lock: &Section, phone: &str, reclaim: bool) -> Result<Offer> {
        let Some(stored) = self.phone_record(lock, phone)? else {
            return Ok(Offer::Free { reclaimed: None });
        };
        let Some(holder) = self.phone_holder(&stored.record) else {
            return Err(on_hold(&stored.record).into());
        };
        let what = match holder.stale_reason {
            Some(_) if reclaim => {
                return Ok(Offer::Free {
                    reclaimed: Some(holder.lease),
                });
            }
            Some(why) => format!("has a lease that is no longer in force ({why})."),
            None => format!("is leased for {}.", holder.purpose),
        };
        Ok(Offer::Later(
            Refusal::new(Code::LeaseHeld, format!("{phone} {what}"))
                .with("phone", phone)
                .with("holder", json!(holder))
                .with("retryable", true),
        ))
    }
}

fn on_hold(record: &PhoneRecord) -> Refusal {
    let phone = &record.phone;
    let refusal = Refusal::new(
        Code::PhoneOnHold,
        format!("{phone} is on hold. Only its owner may end that."),
    )
    .with("phone", phone.clone());
    match &record.kind {
        PhoneKind::Hold {
            note,
            created_at,
            ended_lease,
        } => refusal
            .with("note", note.clone())
            .with("since", created_at.to_string())
            .with("endedLease", ended_lease.clone()),
        PhoneKind::Lease { .. } => refusal,
    }
}

// Operations

impl Engine<'_> {
    pub fn acquire_phone(&self, request: &Request) -> Result<Acquired> {
        let end = self.world.elapsed().saturating_add(request.wait);
        let phone = self.find_phone(&request.phone)?.phone;
        loop {
            let refusal = match self.try_to_acquire_phone(&phone, request)? {
                Ok(acquired) => return Ok(acquired),
                Err(refusal) => refusal,
            };
            let left = end.saturating_sub(self.world.elapsed());
            if left.is_zero() {
                return Err(refusal.into());
            }
            self.pause(left.min(RETRY))?;
        }
    }

    /// The inner error is one that waiting can help against.
    fn try_to_acquire_phone(
        &self,
        phone: &str,
        request: &Request,
    ) -> Result<std::result::Result<Acquired, Refusal>> {
        // Whoever has the phone may be testing on it, so until it is free, only its record
        // is looked at.
        {
            let lock = self.lock()?;
            self.refuse_if_paused()?;
            if let Offer::Later(refusal) = self.offer(&lock, phone, request.reclaim)? {
                return Ok(Err(refusal));
            }
        }
        let found = match connected(&self.transports()?, phone, Some(&request.phone)) {
            Err(refusal) if refusal.code == Code::PhoneNotConnected => return Ok(Err(refusal)),
            found => found?,
        };
        let lock = self.lock()?;
        self.refuse_if_paused()?;
        let reclaimed = match self.offer(&lock, phone, request.reclaim)? {
            Offer::Free { reclaimed } => reclaimed,
            Offer::Later(refusal) => return Ok(Err(refusal)),
        };
        let lease = self.world.random_hex().map_err(Error::CannotTell)?;
        let now = self.world.now();
        let mut owner = request.owner.clone();
        owner.host.get_or_insert_with(|| self.world.host_name());
        let expires_at = now.after(request.time);
        let written = lock.write_phone(&PhoneRecord {
            phone: phone.into(),
            model: found.model.clone(),
            kind: PhoneKind::Lease {
                id: lease.clone(),
                owner,
                purpose: request.purpose.clone(),
                acquired_at: now,
                expires_at,
            },
        });
        written.map_err(|error| match error {
            // Refused before anything was written.
            Error::Refused(_) => error,
            // It may be on record all the same.
            _ => Refusal::from(name_lease(error, &lease, None))
                .with("phone", phone)
                .into(),
        })?;
        Ok(Ok(Acquired {
            lease: Checked {
                lease,
                phone: found,
                expires: Expiry::new(expires_at, now),
            },
            reclaimed,
        }))
    }

    /// The lease's phone, which has to be the one that the caller names, if any.
    fn leased_phone(
        &self,
        transports: &[Transport],
        lease: &str,
        phone: &str,
        serial: Option<&str>,
    ) -> Result<Connected> {
        let found = connected(transports, phone, serial)?;
        if serial.is_some_and(|serial| found.serial != serial) {
            return Err(Refusal::new(
                Code::LeaseWrongDevice,
                format!("Lease {lease} is for {phone}."),
            )
            .with("lease", lease)
            .with("phone", phone)
            .with("transports", found.transports)
            .into());
        }
        Ok(found)
    }

    /// Makes sure that the caller still holds the lease, and that its phone answers. A
    /// phone that restarted is still the same phone.
    pub fn check_phone(&self, lease: &str, serial: Option<&str>) -> Result<Checked> {
        let (phone, _) = self.phone_lease_in_force(&self.lock()?, lease)?;
        let found = self.leased_phone(&self.transports()?, lease, &phone, serial)?;
        // Reading the phone took time, and the lease may have ended meanwhile.
        let (_, expires) = self.phone_lease_in_force(&self.lock()?, lease)?;
        Ok(Checked {
            lease: lease.into(),
            phone: found,
            expires,
        })
    }

    /// Other phones are asked only if this one cannot be told otherwise: one that hangs
    /// should not hold up everyone's commands.
    pub(crate) fn permit_phone(&self, lease: &str, device: Option<&str>) -> Result<Permit> {
        let (phone, _) = self.phone_lease_in_force(&self.lock()?, lease)?;
        // Over USB, adb knows a phone by its hardware serial.
        let usual = device.unwrap_or(&phone);
        let mut transports = self.transports_that(|serial| serial == usual)?;
        if connected(&transports, &phone, device).is_err() {
            transports = self.transports()?;
        }
        let found = self.leased_phone(&transports, lease, &phone, device)?;
        let mut answered = transports
            .iter()
            .filter(|it| it.serial == found.serial)
            .filter_map(|it| Some(it.device.as_ref().ok()?.0));
        let transport = answered.next();
        // Reading the phone took time, and the lease may have ended meanwhile.
        self.phone_lease_in_force(&self.lock()?, lease)?;
        Ok(Permit {
            serial: found.serial,
            transport: transport.expect("the phone answered on it"),
            is_phone: true,
        })
    }

    /// Refuses if the phone is leased or on hold. A lease that is no longer in force counts,
    /// because its holder may still renew it.
    pub(crate) fn refuse_if_phone_is_taken(&self, serial: &str) -> Result<()> {
        match self.named(serial)? {
            Named::Nothing => Err(cannot_identify(serial, "is not connected.").into()),
            Named::Unleasable => Ok(()),
            Named::Emulator => self.refuse_unless_no_avd_is_leased(serial),
            Named::Phone(phone) => match self.offer(&self.lock()?, &phone, false)? {
                Offer::Free { .. } => Ok(()),
                Offer::Later(refusal) => Err(refusal.into()),
            },
        }
    }

    /// Asks only the device that adb calls `serial` what it is. Fails if it does not say.
    pub(crate) fn named(&self, serial: &str) -> Result<Named> {
        let transports = self.transports_that(|it| it == serial)?;
        let unknown = |reason: &str| {
            cannot_identify(serial, &format!("did not say which phone it is: {reason}"))
        };
        Ok(match transports.into_iter().next().map(|it| it.device) {
            None => Named::Nothing,
            Some(Err(reason)) => return Err(unknown(&reason).into()),
            Some(Ok((_, Device::Emulator))) => Named::Emulator,
            Some(Ok((_, Device::Phone { phone, .. }))) if is_phone_serial(&phone) => {
                Named::Phone(phone)
            }
            Some(Ok((
                _,
                Device::Phone {
                    phone,
                    model: None,
                    boot_id: None,
                },
            ))) if phone.is_empty() => return Err(unknown("it said nothing").into()),
            Some(Ok(_)) => Named::Unleasable,
        })
    }

    /// For an emulator that was added by its address. Which AVD it runs is known only for
    /// the name that adb gives it itself.
    pub(crate) fn refuse_unless_no_avd_is_leased(&self, serial: &str) -> Result<()> {
        if self.settled(|| self.store.read())?.is_empty() {
            return Ok(());
        }
        let what = "is an emulator that was added by its address, so it may be a leased one.";
        Err(cannot_identify(serial, what).into())
    }

    /// Also brings back an expired lease that nobody has taken over. Needs no adb.
    pub fn renew_phone(&self, lease: &str, time: Duration) -> Result<Renewed> {
        let lock = self.lock()?;
        let (stored, _) = self.phone_lease(&lock, lease)?;
        let now = self.world.now();
        let until = now.after(time);
        let mut record = stored.record;
        if let PhoneKind::Lease { expires_at, .. } = &mut record.kind {
            *expires_at = until;
        }
        lock.write_phone(&record)?;
        Ok(Renewed {
            lease: lease.into(),
            phone: record.phone,
            expires: Expiry::new(until, now),
        })
    }

    /// Ends the lease. Needs no adb.
    pub fn release_phone(&self, lease: &str) -> Result<Released> {
        let lock = self.lock()?;
        let (stored, _) = self.phone_lease(&lock, lease)?;
        lock.remove(&stored)?;
        Ok(Released {
            released: lease.into(),
            phone: stored.record.phone,
        })
    }

    /// The hardware serial and model of a phone on record by this name, or else connected.
    fn recorded_or_connected(&self, name: &str) -> Result<(String, Option<String>)> {
        let stored = self.phone_record(&self.lock()?, name)?;
        if let Some(stored) = stored {
            return Ok((stored.record.phone, stored.record.model));
        }
        let found = self.find_phone(name)?;
        Ok((found.phone, found.model))
    }

    /// For the phone's owner: ends its lease at once, and keeps others off until `unhold`.
    pub fn hold_phone(&self, name: &str, note: Option<&str>) -> Result<OnHold> {
        let (phone, model) = self.recorded_or_connected(name)?;
        let lock = self.lock()?;
        let current = self.phone_record(&lock, &phone)?;
        let current = current.map(|stored| stored.record);
        let ended = current.as_ref().and_then(|it| self.phone_holder(it));
        let ended_lease = ended.as_ref().map(|holder| holder.lease.clone());
        let mut held = PhoneRecord {
            phone,
            model,
            kind: PhoneKind::Hold {
                note: None,
                created_at: self.world.now(),
                ended_lease,
            },
        };
        // Holding it again only changes the note.
        if let Some(record) = current
            && matches!(record.kind, PhoneKind::Hold { .. })
        {
            held.kind = record.kind;
            held.model = held.model.or(record.model);
        }
        if let (PhoneKind::Hold { note: old, .. }, Some(note)) = (&mut held.kind, note) {
            *old = Some(note.into());
        }
        lock.write_phone(&held)?;
        let PhoneKind::Hold {
            note, created_at, ..
        } = held.kind
        else {
            unreachable!("it was made a hold above");
        };
        Ok(OnHold {
            phone: held.phone,
            model: held.model,
            note,
            since: created_at,
            ended,
        })
    }

    /// Ends a hold. A lease is left alone.
    pub fn unhold_phone(&self, name: &str) -> Result<Unheld> {
        let (phone, _) = self.recorded_or_connected(name)?;
        let lock = self.lock()?;
        let held = self
            .phone_record(&lock, &phone)?
            .filter(|stored| matches!(stored.record.kind, PhoneKind::Hold { .. }));
        if let Some(held) = &held {
            lock.remove(held)?;
        }
        Ok(Unheld {
            phone,
            removed: held.is_some(),
        })
    }
}
