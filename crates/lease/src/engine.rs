//! The lease operations.
//!
//! Each runs in one lock section, and each may run while leases are paused for
//! maintenance, so that holders can finish.

use std::time::Duration;

use adbuddy_core::process::Cancel;

use crate::Result;
use crate::error::{Code, Refusal};
use crate::fleet::{DeviceState, Fleet, GONE_WAIT, Gone, Held, MARKER, Stopping, Waivers};
use crate::records::{Kind, LeaseState, Record, Session, name_key};
use crate::store::Store;
use crate::time::Time;
use crate::view::CannotTell;
use crate::world::World;

pub struct Engine<'a> {
    pub world: &'a dyn World,
    pub store: Store,
    /// Ends waits. What has begun is still left in order and on record.
    pub cancel: Option<&'a Cancel>,
}

/// A lease that was just found to be good.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checked {
    pub lease: String,
    pub avd: String,
    pub serial: String,
    pub boot_id: String,
    pub expires: Expiry,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Renewed {
    pub lease: String,
    pub avd: String,
    pub expires: Expiry,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Expiry {
    pub at: Time,
    pub in_seconds: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Released {
    pub lease: String,
    pub avd: String,
    /// Whether this release stopped the emulator.
    pub stopped: bool,
}

impl Engine<'_> {
    pub(crate) fn is_canceled(&self) -> bool {
        self.cancel.is_some_and(Cancel::is_requested)
    }

    /// Makes sure that the caller still holds the lease and that its emulator is the one
    /// the lease was given for, in the same Android boot.
    pub fn check(&self, lease: &str, serial: Option<&str>, avds: &[&str]) -> Result<Checked> {
        let fleet = Fleet::open(self)?;
        let (held, terms) = fleet.lease(lease)?;
        fleet.check_conflict(&held.path)?;
        check_endpoint(&fleet, &held)?;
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
        if !fleet.view.lists(&held.path, &place.serial).map_err(own)? {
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
        let process = fleet.view.emulator_process(place, &names).map_err(own)?;
        if process.identity != session.process {
            return Err(wrong(format!("Another emulator runs as {} now.", place.serial)).into());
        }
        // It is this lease's emulator. If Android does not answer, it hangs, and only the
        // holder can do something about that.
        let marker = self
            .world
            .shell(&place.serial, &format!("cat {MARKER} 2>/dev/null"))
            .map_err(|message| {
                own(CannotTell::Guest {
                    serial: place.serial.clone(),
                    message: format!("Cannot read the lease marker: {message}"),
                })
            })?;
        if String::from_utf8_lossy(&marker.stdout).trim() != lease {
            return Err(Refusal::new(
                Code::LeaseMarkerMismatch,
                format!("{} is marked for another lease.", place.serial),
            )
            .with("lease", lease)
            .into());
        }
        // Read after the marker, so that a restart in between shows.
        let boot_id = fleet.view.guest_boot(&place.serial).map_err(own)?;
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
        let expires = expiry(&fleet, terms.expires_at);
        if terms.expires_at <= fleet.now() {
            return Err(Refusal::new(
                Code::LeaseExpired,
                format!("Lease {lease} has expired. Renew it."),
            )
            .with("lease", lease)
            .with("serial", place.serial.clone())
            .into());
        }
        Ok(Checked {
            lease: lease.into(),
            avd: held.avd.clone(),
            serial: place.serial.clone(),
            boot_id,
            expires,
        })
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
            expires: expiry(&fleet, until),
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
            lease: lease.into(),
            avd: held.avd.clone(),
            stopped,
        };
        let (still_there, stopped) = (released(false), released(true));

        if held.is_stopping() {
            let ended = held.mark_stopping()?.finish(GONE_WAIT)?;
            return remove_stopped(ended).map(|()| stopped);
        }
        let (held, state) = held.classify()?;
        let state = match state {
            Ok(state) => state,
            // It is the lease's own emulator that hangs, so it can still be stopped.
            Err(CannotTell::Guest { .. }) if stop => {
                let ended = held.mark_stopping()?.finish(GONE_WAIT)?;
                return remove_stopped(ended).map(|()| stopped);
            }
            Err(cannot) => return Err(cannot.refusal().with("lease", lease).into()),
        };
        match state {
            DeviceState::Ours(_) if !stop => {
                held.clear_marker()
                    .map_err(|cannot| cannot.refusal().with("lease", lease))?;
                held.into_idle()?;
                Ok(still_there)
            }
            DeviceState::Ours(serving) | DeviceState::OwnRegistered(serving) => {
                remove_stopped(held.stop(serving, GONE_WAIT)?).map(|()| stopped)
            }
            DeviceState::OwnUnregistered => {
                Err(not_gone(&*held.mark_failed("launch never registered")?).into())
            }
            DeviceState::Foreign(not_ours) => {
                held.disown(not_ours)?;
                Ok(still_there)
            }
            DeviceState::Absent => match held.wait_until_gone(GONE_WAIT, Waivers::default()) {
                Some(gone) => {
                    held.remove_gone(gone)?;
                    Ok(still_there)
                }
                None => Err(not_gone(&*held.mark_failed("not confirmed gone")?).into()),
            },
        }
    }
}

fn remove_stopped((stopping, gone): (Stopping<'_>, Option<Gone>)) -> Result<()> {
    match gone {
        Some(gone) => stopping.remove_gone(gone),
        None => Err(not_gone(&stopping).into()),
    }
}

fn not_gone(record: &Record) -> Refusal {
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
fn check_endpoint(fleet: &Fleet, held: &Held) -> Result<()> {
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

fn expiry(fleet: &Fleet, at: Time) -> Expiry {
    Expiry {
        at,
        in_seconds: at.seconds_since(fleet.now()),
    }
}
