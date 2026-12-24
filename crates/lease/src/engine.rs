//! The lease operations.
//!
//! Each runs in one lock section, and each may run while leases are paused for
//! maintenance, so that holders can finish.

use std::time::Duration;

use adbuddy_core::process::Cancel;
use serde::Serialize;

use crate::error::Refusal;
use crate::fleet::{DeviceState, Fleet, GONE_WAIT, Gone, Held, NotOurs, Waivers};
use crate::records::{Kind, LeaseState, Owner, Place, Record, Session, name_key};
use crate::store::{LOCK_WAIT, Store};
use crate::time::Time;
use crate::view::{CannotTell, Seen};
use crate::world::World;
use crate::{Code, Error, Result};

pub struct Engine<'a> {
    pub world: &'a dyn World,
    pub store: Store,
    /// Ends waits. What has begun is still left in order and on record.
    pub cancel: Option<&'a Cancel>,
}

/// A lease that was just found to be good.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Checked {
    /// The connection that confirmed it, for `adb -t`.
    #[serde(skip)]
    pub transport: u64,
    pub lease: String,
    pub avd: String,
    pub serial: String,
    pub boot_id: String,
    #[serde(flatten)]
    pub expires: Expiry,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Renewed {
    pub lease: String,
    pub avd: String,
    #[serde(flatten)]
    pub expires: Expiry,
}

/// The device that a lease allows a command on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Permit {
    pub serial: String,
    /// Its connection, for `adb -t`. If the device goes and another gets its serial, adb
    /// refuses the number.
    pub transport: u64,
    pub is_phone: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Expiry {
    #[serde(rename = "expiresAt")]
    pub at: Time,
    #[serde(rename = "expiresInSeconds")]
    pub in_seconds: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Released {
    /// The lease that ended.
    pub released: String,
    pub avd: String,
    /// Whether this release stopped the emulator.
    pub stopped: bool,
}

impl Engine<'_> {
    pub(crate) fn is_canceled(&self) -> bool {
        self.cancel.is_some_and(Cancel::is_requested)
    }

    pub(crate) fn refuse_if_canceled(&self) -> Result<()> {
        if self.is_canceled() {
            return Err(Error::Canceled);
        }
        Ok(())
    }

    /// Pauses new leases, so that people can finish, or lets them begin again.
    pub fn set_maintenance(&self, on: bool) -> Result<()> {
        self.store.lock(LOCK_WAIT, self.cancel)?.set_maintenance(on)
    }

    pub(crate) fn refuse_if_paused(&self) -> Result<()> {
        if self.store.maintenance()? {
            return Err(
                Refusal::new(Code::LeaseMaintenance, "Leases are paused for maintenance.").into(),
            );
        }
        Ok(())
    }

    /// Makes sure that the caller still holds the lease and that its emulator is the one
    /// the lease was given for, in the same Android boot.
    pub fn check(&self, lease: &str, serial: Option<&str>, avds: &[&str]) -> Result<Checked> {
        self.check_in(&Fleet::open(self)?, lease, serial, avds)
    }

    /// As [`Engine::check`], for something that is then done in the same section.
    pub(crate) fn check_in(
        &self,
        fleet: &Fleet,
        lease: &str,
        serial: Option<&str>,
        avds: &[&str],
    ) -> Result<Checked> {
        let (held, terms) = fleet.lease(lease)?;
        fleet.check_conflict(&held.path)?;
        check_endpoint(fleet, &held)?;
        let (Kind::Lease { place, .. }, Some(session)) = (&held.kind, ready_session(&held)) else {
            let (_, state) = held.labels();
            return Err(
                Refusal::new(Code::LeaseNotReady, format!("Lease {lease} is {state}."))
                    .with("lease", lease)
                    .with("state", state)
                    .into(),
            );
        };
        let wrong =
            |message: String| Refusal::new(Code::LeaseWrongDevice, message).with("lease", lease);
        let mut names = fleet.view.aliases(&held.path);
        names.insert(name_key(&held.avd));
        if !avds.is_empty() && !avds.iter().any(|avd| names.contains(&name_key(avd))) {
            let error = wrong(format!("Lease {lease} is for {}.", held.avd));
            return Err(error.with("avd", held.avd.clone()).into());
        }
        if serial.is_some_and(|serial| serial != place.serial) {
            let error = wrong(format!("Lease {lease} is for {}.", place.serial));
            return Err(error.with("serial", place.serial.clone()).into());
        }

        let own = |cannot: CannotTell| cannot.refusal().with("lease", lease);
        if !fleet
            .view
            .lists_this(&held.path, &place.serial)
            .map_err(own)?
        {
            if fleet.view.matches(session.process) {
                return Err(Refusal::new(
                    Code::AdbQueryFailed,
                    format!(
                        "{} still runs, but adb does not list {} right now. Try again.",
                        held.avd, place.serial
                    ),
                )
                .with("lease", lease)
                .with("serial", place.serial.clone())
                .into());
            }
            return Err(wrong(format!("{} does not run {}.", place.serial, held.avd)).into());
        }
        let is_served = fleet.view.is_served_by(session.process, place, &names);
        if !is_served.map_err(own)? {
            return Err(wrong(format!("Another emulator runs as {} now.", place.serial)).into());
        }
        // It is this lease's emulator. If Android does not answer, it hangs, and only the
        // holder can do something about that.
        let (mark, boot_id, transport) = fleet.view.mark_and_boot(&place.serial).map_err(own)?;
        if mark != lease {
            return Err(Refusal::new(
                Code::LeaseMarkerMismatch,
                format!("{} is marked for another lease.", place.serial),
            )
            .with("lease", lease)
            .into());
        }
        let boot_id = boot_id.map_err(own)?;
        if session.boot_id.as_ref() != Some(&boot_id) {
            return Err(Refusal::new(
                Code::LeaseRebooted,
                format!("{} has restarted since lease {lease} got it.", place.serial),
            )
            .with("lease", lease)
            .with("avd", held.avd.clone())
            .into());
        }
        // Last, because the reads above take time.
        let expires = Expiry::new(terms.expires_at, fleet.now());
        if terms.expires_at <= fleet.now() {
            return Err(expired(lease, place).into());
        }
        Ok(Checked {
            transport,
            lease: lease.into(),
            avd: held.avd.clone(),
            serial: place.serial.clone(),
            boot_id,
            expires,
        })
    }

    /// As [`Engine::check`] or [`Engine::check_phone`], for one command on the device, which
    /// should then use only this connection. `device` is a serial that adb lists.
    pub fn permit(&self, lease: &str, device: Option<&str>) -> Result<Permit> {
        if self.phone_of(lease)?.is_some() {
            return self.permit_phone(lease, device);
        }
        let checked = self.check(lease, device, &[])?;
        Ok(Permit {
            serial: checked.serial,
            transport: checked.transport,
            is_phone: false,
        })
    }

    /// Whether a lease in force has to wait for its device, which may be restarting. Never keeps
    /// others from their leases, however long the device takes. If anything else is wrong,
    /// [`Engine::permit`] tells what.
    ///
    /// `asked` remembers between calls which devices were asked in vain.
    pub fn is_away(
        &self,
        lease: &str,
        device: Option<&str>,
        asked: &mut Vec<String>,
    ) -> Result<bool> {
        if self.phone_of(lease)?.is_some() {
            return self.phone_is_away(lease, device, asked);
        }
        let records = {
            let _lock = self.store.lock(LOCK_WAIT, self.cancel)?;
            self.store.read()?
        };
        let held = records.valid.iter().find(|it| it.record.id == lease);
        let Some(Kind::Lease { place, terms, .. }) = held.map(|it| &it.record.kind) else {
            return Ok(false);
        };
        if terms.expires_at <= self.world.now() {
            return Err(expired(lease, place).into());
        }
        if device.is_some_and(|device| device != place.serial) {
            return Ok(false);
        }
        Ok(!self.connected_serials()?.contains(&place.serial))
    }

    /// Every device that adb can use now.
    pub(crate) fn connected_serials(&self) -> Result<Vec<String>> {
        let devices = self.world.devices().map_err(Error::CannotTell)?;
        let ready = devices.into_iter().filter(|it| it.state == "device");
        Ok(ready.map(|it| it.serial).collect())
    }

    /// Also brings back an expired lease that nobody has taken over.
    pub fn renew(&self, lease: &str, time: Duration) -> Result<Renewed> {
        // A holder whose adb is broken should not lose the lease over that.
        let fleet = Fleet::open_without_adb(self)?;
        let (held, _) = fleet.lease(lease)?;
        let until = fleet.now().after(time);
        let held = held.renew(until)?;
        Ok(Renewed {
            lease: lease.into(),
            avd: held.avd.clone(),
            expires: Expiry::new(until, fleet.now()),
        })
    }

    /// Ends a lease. The emulator is left running for the next holder, unless `stop` is
    /// set or it was never confirmed to be this lease's.
    pub fn release(&self, lease: &str, stop: bool) -> Result<Released> {
        let fleet = Fleet::open(self)?;
        let (held, _) = fleet.lease(lease)?;
        check_endpoint(&fleet, &held)?;
        let path = held.path.clone();
        fleet.reconcile(&path)?;
        fleet.check_conflict(&path)?;
        let (held, _) = fleet.lease(lease)?;
        let released = |stopped: bool| Released {
            released: lease.into(),
            avd: held.avd.clone(),
            stopped,
        };
        let (still_there, stopped) = (released(false), released(true));

        let (held, state) = held.classify()?;
        if !stop && !held.is_stopping() {
            match &state {
                Ok(DeviceState::Ours(_)) => {
                    self.refuse_if_canceled()?;
                    held.clear_marker()
                        .map_err(|cannot| cannot.refusal().with("lease", lease))?;
                    held.into_idle()?;
                    return Ok(still_there);
                }
                Ok(_) => {}
                Err(cannot) => return Err(cannot.clone().refusal().with("lease", lease).into()),
            }
        }
        match end_emulator(held, state)? {
            Ended::Stopped(held, gone) => held.remove_gone(gone).map(|()| stopped),
            Ended::WasGone(held, gone) => held.remove_gone(gone).map(|()| still_there),
            Ended::NotOurs(held, not_ours) => held.disown(not_ours).map(|()| still_there),
        }
    }
}

/// What became of a lease's emulator that had to go.
pub(crate) enum Ended<'s> {
    Stopped(Held<'s>, Gone),
    WasGone(Held<'s>, Gone),
    /// Something else runs the AVD, and was left alone.
    NotOurs(Held<'s>, NotOurs),
}

/// Makes sure that a lease's emulator is gone, and stops it if need be. Unless that is
/// certain, it fails and the lease stays.
pub(crate) fn end_emulator<'s>(held: Held<'s>, state: Seen<DeviceState>) -> Result<Ended<'s>> {
    let (stopping, gone) = match state {
        _ if held.is_stopping() => held.mark_stopping()?.finish(GONE_WAIT)?,
        Ok(DeviceState::Ours(serving) | DeviceState::OwnRegistered(serving)) => {
            held.stop(serving, GONE_WAIT)?
        }
        // It is the lease's own emulator that hangs, so it can still be stopped.
        Err(CannotTell::Guest { .. }) => held.mark_stopping()?.finish(GONE_WAIT)?,
        Err(cannot) => return Err(cannot.refusal().with("lease", held.id.clone()).into()),
        Ok(DeviceState::OwnUnregistered) => {
            return Err(not_gone(&*held.mark_failed("launch never registered")?).into());
        }
        Ok(DeviceState::Foreign(not_ours)) => return Ok(Ended::NotOurs(held, not_ours)),
        Ok(DeviceState::Absent) => {
            return match held.wait_until_gone(GONE_WAIT, Waivers::default()) {
                Some(gone) => Ok(Ended::WasGone(held, gone)),
                None => Err(not_gone(&*held.mark_failed("not confirmed gone")?).into()),
            };
        }
    };
    match gone {
        Some(gone) => Ok(Ended::Stopped(stopping.over(&gone), gone)),
        None => Err(not_gone(&stopping).into()),
    }
}

pub(crate) fn not_gone(record: &Record) -> Refusal {
    Refusal::new(
        Code::LeaseNotGone,
        format!(
            "The emulator for {} may still be running, so the lease is kept.",
            record.avd
        ),
    )
    .with("lease", record.id.clone())
    .with("avd", record.avd.clone())
    .with("recover", true)
}

/// What another adb server lists says nothing about this record's emulator.
pub(crate) fn check_endpoint(fleet: &Fleet, held: &Held) -> Result<()> {
    let current = fleet.engine.world.endpoint();
    if held.endpoint == current {
        return Ok(());
    }
    Err(Refusal::new(
        Code::LeaseEndpointMismatch,
        format!(
            "This lease uses the adb server {}, not {current}.",
            held.endpoint
        ),
    )
    .with("recorded", held.endpoint.clone())
    .with("current", current)
    .into())
}

fn ready_session(record: &Record) -> Option<&Session> {
    match &record.kind {
        Kind::Lease {
            state: LeaseState::Ready { session },
            ..
        } => Some(session),
        _ => None,
    }
}

pub(crate) fn expired(lease: &str, place: &Place) -> Refusal {
    Refusal::new(
        Code::LeaseExpired,
        format!("Lease {lease} has expired. Renew it."),
    )
    .with("lease", lease)
    .with("serial", place.serial.clone())
}

impl Expiry {
    pub(crate) fn new(at: Time, now: Time) -> Self {
        Self {
            at,
            in_seconds: at.seconds_since(now),
        }
    }
}

/// Why a lease with these terms is no longer in force, or `None` while it is.
pub(crate) fn why_ended(world: &dyn World, owner: &Owner, until: Time) -> Option<&'static str> {
    if until <= world.now() {
        return Some("expired");
    }
    let deleted = owner.host.as_deref() == Some(&world.host_name())
        && owner
            .worktree
            .as_deref()
            .is_some_and(|path| !path.is_empty() && world.is_missing(path));
    deleted.then_some("owner worktree deleted")
}

/// Who has a device, for others who ask. In an error it is not named `lease`: that is
/// always the caller's own, which it may act on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Holder {
    pub lease: String,
    pub owner: Owner,
    pub purpose: String,
    #[serde(flatten)]
    pub expires: Expiry,
    /// Why the lease is no longer in force. `None` while it is.
    pub stale_reason: Option<&'static str>,
}
