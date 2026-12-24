//! Getting a lease: choosing an AVD, and taking over its emulator or starting one.

use std::collections::HashSet;
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};

use crate::avds::{Avd, Form};
use crate::boot::{Boot, Purpose, Ready, Start};
use crate::engine::{Engine, Expiry, Holder, check_endpoint};
use crate::error::Refusal;
use crate::fleet::{DeviceState, Fleet, GONE_WAIT, Gone, Held, Waivers};
use crate::records::{Kind, Launch, LeaseState, Owner, Place, Record, Session, Terms, name_key};
use crate::view::{CannotTell, emulator_port};
use crate::{Code, Error, Result};

pub(crate) const RETRY: Duration = Duration::from_secs(10);

#[derive(Clone, Debug)]
pub struct Request {
    pub wanted: Wanted,
    /// The console port the emulator must have. `None` takes any.
    pub port: Option<u16>,
    pub purpose: String,
    /// Without a host, it is this Mac.
    pub owner: Owner,
    pub time: Duration,
    /// How long to wait for an AVD that is in use.
    pub wait: Duration,
    pub start: Start,
}

#[derive(Clone, Debug)]
pub enum Wanted {
    Avd {
        name: String,
        /// Take over an emulator that runs without a lease.
        take_running: bool,
        /// Take over from a lease that is no longer in force.
        reclaim: bool,
    },
    /// Any free AVD like this. Watches, TVs and cars only if `form` asks for them.
    Any {
        api: Option<u32>,
        form: Option<Form>,
        play_store: Option<bool>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Acquired {
    #[serde(flatten)]
    pub ready: Ready,
    /// Whether the emulator was running already.
    pub adopted: bool,
    /// The lease that this one took over from.
    pub reclaimed: Option<String>,
}

/// How a lease on an AVD can begin.
enum Offer<'s> {
    /// Its emulator was left running by an earlier lease.
    Idle(Held<'s>),
    Running {
        serial: String,
        replaced: Option<Held<'s>>,
    },
    Boot(Option<(Held<'s>, Gone)>),
}

#[allow(
    clippy::large_enum_variant,
    reason = "there is one at a time, and only for a moment"
)]
enum Answer<'s> {
    Yes(Offer<'s>),
    /// It is in use, so asking again may help.
    Later(Refusal),
    No(Refusal),
}

/// What a lock section came to.
enum Outcome {
    Acquired(Acquired),
    Started(Boot, Option<String>),
    Later(Refusal),
}

impl Engine<'_> {
    /// Reserves an emulator for the caller, and returns once Android on it is up.
    pub fn acquire(&self, request: &Request) -> Result<Acquired> {
        let options = request.start.emulator_options()?;
        let end = self.world.elapsed().saturating_add(request.wait);
        loop {
            match self.try_to_acquire(request, &options)? {
                Outcome::Acquired(acquired) => return Ok(acquired),
                Outcome::Started(boot, reclaimed) => {
                    return Ok(Acquired {
                        ready: self.finish_boot(&boot, request.start.boot_limit)?,
                        adopted: false,
                        reclaimed,
                    });
                }
                Outcome::Later(refusal) => {
                    let left = end.saturating_sub(self.world.elapsed());
                    if left.is_zero() {
                        return Err(refusal.with("retryable", true).into());
                    }
                    self.pause(left.min(RETRY))?;
                }
            }
        }
    }

    fn try_to_acquire(&self, request: &Request, options: &[String]) -> Result<Outcome> {
        let fleet = Fleet::open_unless_paused(self)?;
        let mut folders = HashSet::new();
        let candidates: Vec<Avd> = fleet
            .view
            .avds()
            .iter()
            .filter(|avd| request.wanted.includes(avd))
            .filter(|avd| folders.insert(&avd.path))
            .cloned()
            .collect();
        if candidates.is_empty() {
            return Err(Refusal::new(Code::LeaseNoMatchingAvd, "This Mac has no such AVD.").into());
        }

        // Then no AVD is known to be free.
        fleet.view.check_fleet()?;
        let mut boot = None;
        let mut in_use = None;
        let mut excluded = Vec::new();
        for avd in &candidates {
            let answer = match ask(&fleet, avd, request) {
                // One AVD in trouble leaves the others to choose from.
                Err(Error::Refused(refusal)) => Answer::No(refusal),
                answer => answer?,
            };
            match answer {
                // This is quickest, so it goes before any boot.
                Answer::Yes(Offer::Idle(held)) => {
                    return take_over_idle(&fleet, avd, request, held);
                }
                Answer::Yes(Offer::Running { serial, replaced }) => {
                    return take_over_running(&fleet, avd, request, &serial, replaced);
                }
                Answer::Yes(Offer::Boot(replaced)) => {
                    boot.get_or_insert((avd, replaced));
                }
                Answer::Later(refusal) => {
                    in_use.get_or_insert(refusal);
                }
                Answer::No(refusal) if matches!(request.wanted, Wanted::Avd { .. }) => {
                    return Err(refusal.into());
                }
                Answer::No(refusal) => {
                    excluded.push(json!({ "avd": avd.name, "code": refusal.code }));
                }
            }
        }
        if let Some((avd, replaced)) = boot {
            return self.start_boot(&fleet, avd, request, options, replaced);
        }
        let none = |message: &str| {
            Refusal::new(Code::LeaseNoneAvailable, message)
                .with("excluded", Value::from(excluded.clone()))
        };
        match in_use {
            Some(refusal) if matches!(request.wanted, Wanted::Avd { .. }) => {
                Ok(Outcome::Later(refusal))
            }
            Some(_) => Ok(Outcome::Later(none("Every matching AVD is in use."))),
            None => Err(none("No matching AVD can be used.").into()),
        }
    }

    fn start_boot(
        &self,
        fleet: &Fleet,
        avd: &Avd,
        request: &Request,
        options: &[String],
        replaced: Option<(Held, Gone)>,
    ) -> Result<Outcome> {
        let own = replaced.as_ref().map(|(held, _)| held.id.as_str());
        let Some(port) = fleet.find_port(request.port, own)? else {
            return Err(port_busy(request.port).with("retryable", true).into());
        };
        let launch = self.plan_launch(fleet, &avd.name, "lease", options)?;
        // Nothing of it is left, so it need not wait for the new record.
        let reclaimed = replaced
            .map(|(held, gone)| {
                let lease = leased_id(&held);
                held.remove_gone(gone).map(|()| lease)
            })
            .transpose()?
            .flatten();
        let state = LeaseState::Booting { expected: None };
        let record = new_lease(
            fleet,
            avd,
            request,
            fleet.random_hex()?,
            Place::on(port),
            Some(launch),
            state,
        );
        let held = fleet.file(record, None)?;
        Ok(Outcome::Started(
            Boot::begin(held, Purpose::NewLease)?,
            reclaimed,
        ))
    }
}

impl Wanted {
    fn includes(&self, avd: &Avd) -> bool {
        match self {
            Self::Avd { name, .. } => name_key(&avd.name) == name_key(name),
            Self::Any {
                api,
                form,
                play_store,
            } => {
                let is_form = match form {
                    Some(form) => avd.form == *form,
                    None => !matches!(avd.form, Form::Wear | Form::Tv | Form::Auto),
                };
                is_form
                    && (api.is_none() || avd.api == *api)
                    && play_store.is_none_or(|wanted| avd.play_store == wanted)
            }
        }
    }
}

/// Whether a lease on this AVD can begin now, and how.
fn ask<'s>(fleet: &'s Fleet<'s>, avd: &Avd, request: &Request) -> Result<Answer<'s>> {
    let (by_name, take_running, reclaim) = match request.wanted {
        Wanted::Avd {
            take_running,
            reclaim,
            ..
        } => (true, take_running, reclaim),
        Wanted::Any { .. } => (false, false, false),
    };
    let has_port = |serial: &str| {
        request
            .port
            .is_none_or(|port| emulator_port(serial) == Some(port))
    };
    let refuse = |code: Code, what: &str| {
        Refusal::new(code, format!("{} {what}", avd.name)).with("avd", avd.name.clone())
    };
    let not_gone = || {
        let what = "may still have an emulator from an earlier lease.";
        refuse(Code::LeaseNotGone, what).with("recover", true)
    };

    fleet.reconcile(&avd.path)?;
    fleet.check_conflict(&avd.path)?;
    let mut replaced = fleet.held_of(&avd.path).pop();
    if let Some(held) = replaced.take() {
        let may_reclaim = reclaim && fleet.stale_reason(&held).is_some();
        if !may_reclaim && let Some(refusal) = in_use(fleet, &avd.name, &held) {
            return Ok(Answer::Later(refusal));
        }
        let held = match &held.kind {
            Kind::Ordinary { .. } | Kind::Sdk { .. } => unreachable!("neither can be reclaimed"),
            Kind::Idle { place, .. } => {
                check_endpoint(fleet, &held)?;
                if has_port(&place.serial) && held.is_in_session()? {
                    return Ok(Answer::Yes(Offer::Idle(held)));
                }
                held
            }
            Kind::Lease { .. } => {
                check_endpoint(fleet, &held)?;
                if held.is_stopping() {
                    let (stopping, gone) = held.mark_stopping()?.finish(GONE_WAIT)?;
                    return Ok(match gone {
                        Some(gone) => Answer::Yes(Offer::Boot(Some((stopping.over(&gone), gone)))),
                        None => Answer::No(not_gone()),
                    });
                }
                // Another emulator may run the AVD while this lease's launch goes on.
                let (held, state) = held.classify()?;
                match state {
                    Ok(DeviceState::OwnUnregistered) => return Ok(Answer::No(not_gone())),
                    Err(cannot @ CannotTell::Guest { .. }) => {
                        return Ok(Answer::No(
                            cannot
                                .refusal()
                                .with("avd", avd.name.clone())
                                .with("recover", true),
                        ));
                    }
                    Err(cannot) => return Err(cannot.into()),
                    Ok(_) => {}
                }
                held
            }
        };
        replaced = Some(held);
    }

    if fleet.is_running(&avd.path)? {
        let Some(serial) = fleet.view.serials_of(&avd.path)?.into_iter().next() else {
            let code = match replaced.as_ref().and_then(leased_id) {
                Some(_) => Code::LeaseHeld,
                None => Code::LeaseRunningUnleased,
            };
            return Ok(Answer::Later(refuse(code, "is starting or stopping.")));
        };
        let mut refusal = refuse(Code::LeaseRunningUnleased, "runs without a lease.");
        if replaced.as_ref().and_then(leased_id).is_some() {
            refusal = refusal.with("reclaiming", true);
        }
        return Ok(if !by_name {
            Answer::Later(refusal)
        } else if !take_running {
            Answer::No(refusal.with("serial", serial))
        } else if !has_port(&serial) {
            let what = format!("runs as {serial}, not on the port asked for.");
            Answer::No(refuse(Code::LeasePortBusy, &what).with("serial", serial))
        } else {
            Answer::Yes(Offer::Running { serial, replaced })
        });
    }
    Ok(match replaced {
        None => Answer::Yes(Offer::Boot(None)),
        Some(held) => match held.wait_until_gone(GONE_WAIT, Waivers::default()) {
            Some(gone) => Answer::Yes(Offer::Boot(Some((held, gone)))),
            None => Answer::No(not_gone()),
        },
    })
}

/// Why nobody else may have an AVD with this record. `None` if it is there for anyone.
pub(crate) fn in_use(fleet: &Fleet, avd: &str, held: &Held) -> Option<Refusal> {
    let refuse =
        |code: Code, what: &str| Refusal::new(code, format!("{avd} {what}")).with("avd", avd);
    match &held.kind {
        Kind::Idle { .. } => None,
        Kind::Ordinary { .. } | Kind::Sdk { .. } => Some(refuse(
            Code::LeaseReserved,
            "is being started, stopped or changed.",
        )),
        Kind::Lease { terms, .. } => {
            let stale = fleet.stale_reason(held);
            let what = match stale {
                None => format!("is leased for {}.", terms.purpose),
                Some(why) => format!("has a lease that is no longer in force ({why})."),
            };
            let holder = Holder {
                lease: held.id.clone(),
                owner: terms.owner.clone(),
                purpose: terms.purpose.clone(),
                expires: Expiry::new(terms.expires_at, fleet.now()),
                stale_reason: stale,
            };
            Some(refuse(Code::LeaseHeld, &what).with("holder", json!(holder)))
        }
    }
}

fn take_over_idle(fleet: &Fleet, avd: &Avd, request: &Request, held: Held) -> Result<Outcome> {
    let (Some(place), Some(expected)) = (held.place().cloned(), held.session().cloned()) else {
        unreachable!("an idle record has both");
    };
    let lease = fleet.random_hex()?;
    // Until it is certain, the emulator stays idle, for the next one who asks.
    let session = fleet.confirm(&held.path, &place, &lease)?;
    if session != expected {
        return Err(Refusal::new(
            Code::LeaseBootUnconfirmed,
            format!("{} restarted just now. Try again.", place.serial),
        )
        .with("serial", place.serial)
        .with("retryable", true)
        .into());
    }
    file_ready(fleet, avd, request, lease, place, session, Some(held))
}

fn take_over_running(
    fleet: &Fleet,
    avd: &Avd,
    request: &Request,
    serial: &str,
    replaced: Option<Held>,
) -> Result<Outcome> {
    let Some(port) = emulator_port(serial) else {
        unreachable!("only emulators are listed");
    };
    let place = Place::on(port);
    let lease = fleet.random_hex()?;
    let session = fleet.confirm(&avd.path, &place, &lease)?;
    file_ready(fleet, avd, request, lease, place, session, replaced)
}

fn file_ready(
    fleet: &Fleet,
    avd: &Avd,
    request: &Request,
    lease: String,
    place: Place,
    session: Session,
    replaced: Option<Held>,
) -> Result<Outcome> {
    // Marking it took time. The mark alone means nothing.
    fleet.engine.refuse_if_canceled()?;
    let reclaimed = replaced.as_ref().and_then(leased_id);
    let state = LeaseState::Ready { session };
    let mut record = new_lease(fleet, avd, request, lease, place, None, state);
    if let Kind::Lease { terms, .. } = &mut record.kind {
        terms.replaces = replaced.as_ref().map(|held| held.id.clone());
    }
    let held = fleet.file(record, replaced)?;
    Ok(Outcome::Acquired(Acquired {
        ready: Ready::of(fleet, &held)?,
        adopted: true,
        reclaimed,
    }))
}

fn new_lease(
    fleet: &Fleet,
    avd: &Avd,
    request: &Request,
    id: String,
    place: Place,
    launch: Option<Launch>,
    state: LeaseState,
) -> Record {
    let now = fleet.now();
    let world = fleet.engine.world;
    let mut owner = request.owner.clone();
    owner.host.get_or_insert_with(|| world.host_name());
    Record {
        id,
        avd: avd.name.clone(),
        path: avd.path.clone(),
        endpoint: world.endpoint(),
        note: None,
        created_at: now,
        updated_at: now,
        kind: Kind::Lease {
            place,
            terms: Terms {
                owner,
                purpose: request.purpose.clone(),
                acquired_at: now,
                expires_at: now.after(request.time),
                pinned: request.port.is_some(),
                replaces: None,
            },
            launch,
            state,
        },
    }
}

fn leased_id(held: &Held) -> Option<String> {
    matches!(held.kind, Kind::Lease { .. }).then(|| held.id.clone())
}

pub(crate) fn port_busy(port: Option<u16>) -> Refusal {
    match port {
        Some(port) => Refusal::new(
            Code::LeasePortBusy,
            format!("Port {port} is in use, or is not one for emulators."),
        )
        .with("port", port),
        None => Refusal::new(
            Code::LeasePortBusy,
            "Every port that emulators can have is in use.",
        ),
    }
}
