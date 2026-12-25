//! Lease records and their strict validation.
//!
//! Other tools read and write these files too, so the fields cannot change while any
//! version 0.4 of `@androperator/emulator` is in use. A record that is not exactly right
//! is corrupt: it blocks its device rather than being guessed at.

use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::time::Time;

type Object = Map<String, Value>;
/// Why a record is corrupt.
type Checked<T> = std::result::Result<T, String>;

/// The largest whole number every reader of these files can represent.
const MAX_INTEGER: u64 = (1 << 53) - 1;

/// A process that cannot be confused with a later one that is given the same ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Identity {
    pub pid: u64,
    pub start_sec: u64,
    pub start_usec: u64,
}

/// One boot of a device: the guest's boot ID and the emulator process serving it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    /// `None` only on a stopping reservation, when the guest could not be read.
    pub boot_id: Option<String>,
    pub process: Identity,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Owner {
    pub label: Option<String>,
    pub worktree: Option<String>,
    pub host: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Written before anything starts.
    Intent,
    /// The process exists, waiting for permission to become the emulator.
    Identified,
    Granted,
    ExecFailed,
    /// It was let go and did not report a failure.
    PossiblyLaunched,
}

impl Phase {
    const ALL: [(Phase, &str); 5] = [
        (Phase::Intent, "intent"),
        (Phase::Identified, "identified"),
        (Phase::Granted, "granted"),
        (Phase::ExecFailed, "exec-failed"),
        (Phase::PossiblyLaunched, "possibly-launched"),
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LaunchProcess {
    pub identity: Identity,
    pub pgid: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binary {
    pub path: String,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    /// Names this launch. Starting the same lease again gets a new one.
    pub id: String,
    pub mode: String,
    /// `None` exactly when `phase` is `Intent`.
    pub process: Option<LaunchProcess>,
    pub host_boot: String,
    pub launcher: Binary,
    pub qemu: Binary,
    pub options: Vec<String>,
    pub log: String,
    pub phase: Phase,
    /// Whether the emulator was ever seen registered with adb as this launch.
    pub registered: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub serial: String,
    pub port: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Terms {
    pub owner: Owner,
    pub purpose: String,
    pub acquired_at: Time,
    pub expires_at: Time,
    pub pinned: bool,
    /// The record this one replaced, if that was filed under another name.
    pub replaces: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LeaseState {
    /// `expected` is the session an idle emulator must still be in to be handed over.
    Booting {
        expected: Option<Session>,
    },
    Ready {
        session: Session,
    },
    Stopping {
        session: Option<Session>,
        since: Time,
    },
    Failed {
        session: Option<Session>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OrdinaryState {
    Booting {
        launch: Launch,
        deadline: Time,
    },
    Stopping {
        session: Option<Session>,
        launch: Option<(Launch, Time)>,
        since: Time,
    },
    Failed {
        launch: Launch,
        deadline: Time,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SdkOperation {
    Create,
    Replace,
    Delete,
}

impl SdkOperation {
    const ALL: [(SdkOperation, &str); 3] = [
        (SdkOperation::Create, "create"),
        (SdkOperation::Replace, "replace"),
        (SdkOperation::Delete, "delete"),
    ];
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Lease {
        place: Place,
        terms: Terms,
        launch: Option<Launch>,
        state: LeaseState,
    },
    /// A released emulator left running for the next holder.
    Idle {
        place: Place,
        session: Session,
        released_by: String,
    },
    /// A start or stop without a lease, reserving the AVD while it runs.
    Ordinary {
        place: Place,
        replaces: Option<String>,
        state: OrdinaryState,
    },
    /// An SDK command that is changing the AVD's files.
    Sdk {
        operation: SdkOperation,
        name: String,
        helper: Identity,
        child: Option<Identity>,
        pgid: u64,
        host_boot: String,
    },
}

/// What one AVD is being used for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub id: String,
    /// The name it is filed under. Several names can mean one AVD folder.
    pub avd: String,
    /// The AVD's folder, with symbolic links resolved.
    pub path: String,
    pub endpoint: String,
    pub note: Option<String>,
    pub created_at: Time,
    pub updated_at: Time,
    pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhoneKind {
    Lease {
        id: String,
        owner: Owner,
        purpose: String,
        acquired_at: Time,
        expires_at: Time,
    },
    /// The phone's owner keeps every lease off it.
    Hold {
        note: Option<String>,
        created_at: Time,
        /// The lease this hold ended, so that its holder learns why it is gone.
        ended_lease: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhoneRecord {
    /// The hardware serial, which also names the file.
    pub phone: String,
    pub model: Option<String>,
    pub kind: PhoneKind,
}

impl Place {
    pub(crate) fn on(port: u16) -> Self {
        Self {
            serial: format!("emulator-{port}"),
            port: port.into(),
        }
    }
}

impl Record {
    pub(crate) fn place(&self) -> Option<&Place> {
        match &self.kind {
            Kind::Lease { place, .. } | Kind::Idle { place, .. } | Kind::Ordinary { place, .. } => {
                Some(place)
            }
            Kind::Sdk { .. } => None,
        }
    }

    pub(crate) fn is_on(&self, serial: &str) -> bool {
        self.place().is_some_and(|place| place.serial == serial)
    }

    pub(crate) fn session(&self) -> Option<&Session> {
        match &self.kind {
            Kind::Lease { state, .. } => match state {
                LeaseState::Booting { .. } => None,
                LeaseState::Ready { session } => Some(session),
                LeaseState::Stopping { session, .. } | LeaseState::Failed { session } => {
                    session.as_ref()
                }
            },
            Kind::Idle { session, .. } => Some(session),
            Kind::Ordinary {
                state: OrdinaryState::Stopping { session, .. },
                ..
            } => session.as_ref(),
            Kind::Ordinary { .. } | Kind::Sdk { .. } => None,
        }
    }

    pub(crate) fn launch(&self) -> Option<&Launch> {
        match &self.kind {
            Kind::Lease { launch, .. } => launch.as_ref(),
            Kind::Ordinary { state, .. } => match state {
                OrdinaryState::Booting { launch, .. } | OrdinaryState::Failed { launch, .. } => {
                    Some(launch)
                }
                OrdinaryState::Stopping { launch, .. } => launch.as_ref().map(|(launch, _)| launch),
            },
            Kind::Idle { .. } | Kind::Sdk { .. } => None,
        }
    }

    pub(crate) fn launch_mut(&mut self) -> Option<&mut Launch> {
        match &mut self.kind {
            Kind::Lease { launch, .. } => launch.as_mut(),
            Kind::Ordinary { state, .. } => match state {
                OrdinaryState::Booting { launch, .. } | OrdinaryState::Failed { launch, .. } => {
                    Some(launch)
                }
                OrdinaryState::Stopping { launch, .. } => launch.as_mut().map(|(launch, _)| launch),
            },
            Kind::Idle { .. } | Kind::Sdk { .. } => None,
        }
    }

    /// The ID of the record that this one was written to replace.
    pub(crate) fn replaces(&self) -> Option<&str> {
        match &self.kind {
            Kind::Lease { terms, .. } => terms.replaces.as_deref(),
            Kind::Ordinary { replaces, .. } => replaces.as_deref(),
            Kind::Idle { .. } | Kind::Sdk { .. } => None,
        }
    }

    /// A lease whose emulator nobody has confirmed, given up or stopped yet.
    pub(crate) fn is_booting(&self) -> bool {
        matches!(
            self.kind,
            Kind::Lease {
                state: LeaseState::Booting { .. },
                ..
            }
        )
    }

    pub(crate) fn is_stopping(&self) -> bool {
        matches!(
            self.kind,
            Kind::Lease {
                state: LeaseState::Stopping { .. },
                ..
            } | Kind::Ordinary {
                state: OrdinaryState::Stopping { .. },
                ..
            }
        )
    }

    /// The names of its kind and state, as the file has them.
    pub(crate) fn labels(&self) -> (&'static str, &'static str) {
        match &self.kind {
            Kind::Lease { state, .. } => (
                "lease",
                match state {
                    LeaseState::Booting { .. } => "booting",
                    LeaseState::Ready { .. } => "ready",
                    LeaseState::Stopping { .. } => "stopping",
                    LeaseState::Failed { .. } => "failed",
                },
            ),
            Kind::Idle { .. } => ("idle", "idle"),
            Kind::Ordinary { state, .. } => (
                "ordinary",
                match state {
                    OrdinaryState::Booting { .. } => "booting",
                    OrdinaryState::Stopping { .. } => "stopping",
                    OrdinaryState::Failed { .. } => "failed",
                },
            ),
            Kind::Sdk { .. } => ("sdk", "writing"),
        }
    }
}

/// APFS ignores letter case, and the emulator finds `Pixel.ini` for `-avd pixel`, so names
/// that differ only in case are one name.
pub fn name_key(name: &str) -> String {
    name.to_lowercase()
}

pub fn is_avd_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

pub fn is_phone_serial(serial: &str) -> bool {
    is_avd_name(serial) && serial.len() <= 64
}

fn is_hex(text: &str, length: usize) -> bool {
    text.len() == length && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Reads an object's fields, then refuses any that were not asked for.
struct Fields<'a> {
    what: &'a str,
    object: &'a Object,
    read: Vec<&'static str>,
}

impl<'a> Fields<'a> {
    fn of(value: &'a Value, what: &'a str) -> Checked<Self> {
        match value {
            Value::Object(object) => Ok(Self {
                what,
                object,
                read: Vec::new(),
            }),
            _ => Err(format!("{what} must be an object")),
        }
    }

    fn get(&mut self, name: &'static str) -> Checked<&'a Value> {
        self.read.push(name);
        self.object
            .get(name)
            .ok_or_else(|| format!("{} is missing {name}", self.what))
    }

    fn finish(self) -> Checked<()> {
        match self
            .object
            .keys()
            .find(|key| !self.read.contains(&key.as_str()))
        {
            Some(extra) => Err(format!("{} has an unknown field, {extra}", self.what)),
            None => Ok(()),
        }
    }

    fn text(&mut self, name: &'static str) -> Checked<String> {
        match self.get(name)? {
            Value::String(text) if !text.is_empty() => Ok(text.clone()),
            _ => Err(format!("{}.{name} must be nonempty text", self.what)),
        }
    }

    fn integer(&mut self, name: &'static str, min: u64) -> Checked<u64> {
        self.get(name)?
            .as_u64()
            .filter(|value| (min..=MAX_INTEGER).contains(value))
            .ok_or_else(|| format!("{}.{name} must be a whole number from {min}", self.what))
    }

    fn time(&mut self, name: &'static str) -> Checked<Time> {
        let text = self.text(name)?;
        Time::parse(&text).ok_or_else(|| format!("{}.{name} is not a UTC time", self.what))
    }

    fn flag(&mut self, name: &'static str) -> Checked<bool> {
        self.get(name)?
            .as_bool()
            .ok_or_else(|| format!("{}.{name} must be true or false", self.what))
    }

    fn hex(&mut self, name: &'static str, length: usize) -> Checked<String> {
        let text = self.text(name)?;
        if is_hex(&text, length) {
            Ok(text)
        } else {
            Err(format!("{}.{name} must be {length} hex digits", self.what))
        }
    }

    fn one_of<T: Copy>(&mut self, name: &'static str, all: &[(T, &str)]) -> Checked<T> {
        let text = self.text(name)?;
        all.iter()
            .find(|(_, word)| *word == text)
            .map(|(value, _)| *value)
            .ok_or_else(|| format!("{}.{name} is not valid", self.what))
    }

    /// `null`, or what `read` makes of the field.
    fn optional<T>(
        &mut self,
        name: &'static str,
        read: impl FnOnce(&mut Self) -> Checked<T>,
    ) -> Checked<Option<T>> {
        if self.get(name)?.is_null() {
            return Ok(None);
        }
        read(self).map(Some)
    }

    fn null(&mut self, name: &'static str) -> Checked<()> {
        if self.get(name)?.is_null() {
            Ok(())
        } else {
            Err(format!("{}.{name} must be null here", self.what))
        }
    }

    fn identity(&mut self, name: &'static str) -> Checked<Identity> {
        let mut fields = Fields::of(self.get(name)?, name)?;
        let identity = fields.identity_fields()?;
        fields.finish()?;
        Ok(identity)
    }

    fn identity_fields(&mut self) -> Checked<Identity> {
        let identity = Identity {
            pid: self.integer("pid", 1)?,
            start_sec: self.integer("startSec", 0)?,
            start_usec: self.integer("startUsec", 0)?,
        };
        if identity.start_usec >= 1_000_000 {
            return Err(format!("{}.startUsec must be below 1000000", self.what));
        }
        Ok(identity)
    }

    /// `unread_boot` allows a session whose boot ID could not be read.
    fn session(&mut self, name: &'static str, unread_boot: bool) -> Checked<Session> {
        let mut fields = Fields::of(self.get(name)?, name)?;
        let session = Session {
            boot_id: if unread_boot {
                fields.optional("bootId", |fields| fields.text("bootId"))?
            } else {
                Some(fields.text("bootId")?)
            },
            process: fields.identity("process")?,
        };
        fields.finish()?;
        Ok(session)
    }

    fn owner(&mut self) -> Checked<Owner> {
        let mut fields = Fields::of(self.get("owner")?, "owner")?;
        let owner = Owner {
            label: fields.optional("label", |fields| fields.text("label"))?,
            worktree: fields.optional("worktree", |fields| fields.text("worktree"))?,
            host: fields.optional("host", |fields| fields.text("host"))?,
        };
        fields.finish()?;
        Ok(owner)
    }

    fn binary(&mut self, name: &'static str) -> Checked<Binary> {
        let mut fields = Fields::of(self.get(name)?, name)?;
        let binary = Binary {
            path: fields.text("path")?,
            sha256: fields.hex("sha256", 64)?,
        };
        fields.finish()?;
        Ok(binary)
    }

    fn launch(&mut self) -> Checked<Launch> {
        let mut fields = Fields::of(self.get("launch")?, "launch")?;
        let phase = fields.one_of("phase", &Phase::ALL)?;
        let process = if phase == Phase::Intent {
            for name in ["pid", "startSec", "startUsec", "pgid"] {
                fields.null(name)?;
            }
            None
        } else {
            Some(LaunchProcess {
                identity: fields.identity_fields()?,
                pgid: fields.integer("pgid", 1)?,
            })
        };
        let options = match fields.get("options")? {
            Value::Array(options) => options
                .iter()
                .map(|option| option.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>(),
            _ => None,
        };
        let launch = Launch {
            id: fields.hex("id", 8)?,
            mode: fields.text("mode")?,
            process,
            host_boot: fields.text("hostBoot")?,
            launcher: fields.binary("launcher")?,
            qemu: fields.binary("qemu")?,
            options: options.ok_or("launch.options must be a list of text")?,
            log: fields.text("log")?,
            phase,
            registered: fields.flag("registered")?,
        };
        if launch.registered && launch.process.is_none() {
            return Err("launch.registered needs a launch that started".into());
        }
        fields.finish()?;
        Ok(launch)
    }

    fn place(&mut self) -> Checked<Place> {
        let place = Place {
            serial: self.text("serial")?,
            port: self.integer("port", 1)?,
        };
        let number = place.serial.strip_prefix("emulator-").unwrap_or("");
        if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
            return Err("record.serial must be emulator-<port>".into());
        }
        Ok(place)
    }

    fn lease_id(&mut self, name: &'static str) -> Checked<String> {
        self.hex(name, 8)
    }
}

/// Parses the text of a record file as an object of this schema.
fn parse_object(text: &[u8]) -> Checked<Value> {
    let value: Value =
        serde_json::from_slice(text).map_err(|error| format!("not valid JSON: {error}"))?;
    let schema = Fields::of(&value, "record")?.get("schema")?.as_u64();
    if schema != Some(2) {
        return Err("unknown schema".into());
    }
    Ok(value)
}

impl Record {
    /// Reads a record file. `name` is the file's name without `.json`.
    pub fn parse(text: &[u8], name: &str) -> Checked<Self> {
        let value = parse_object(text)?;
        let mut fields = Fields::of(&value, "record")?;
        fields.get("schema")?;
        let kind_name = fields.text("kind")?;
        let state = fields.text("state")?;
        let (prefix, kind) = match (kind_name.as_str(), state.as_str()) {
            ("lease", state) => ("", fields.lease(state)?),
            ("idle", "idle") => (
                "idle-",
                Kind::Idle {
                    place: fields.place()?,
                    session: fields.session("session", false)?,
                    released_by: fields.lease_id("releasedBy")?,
                },
            ),
            ("ordinary", state) => ("res-", fields.ordinary(state)?),
            ("sdk", "writing") => (
                "res-",
                Kind::Sdk {
                    operation: fields.one_of("operation", &SdkOperation::ALL)?,
                    name: fields.text("name")?,
                    helper: fields.identity("helper")?,
                    child: fields.optional("child", |fields| fields.identity("child"))?,
                    pgid: fields.integer("pgid", 1)?,
                    host_boot: fields.text("hostBoot")?,
                },
            ),
            _ => return Err(format!("invalid kind and state {kind_name}/{state}")),
        };
        let record = Self {
            id: fields.text("id")?,
            avd: fields.text("avd")?,
            path: fields.text("path")?,
            endpoint: fields.text("endpoint")?,
            note: fields.optional("note", |fields| fields.text("note"))?,
            created_at: fields.time("createdAt")?,
            updated_at: fields.time("updatedAt")?,
            kind,
        };
        fields.finish()?;
        if !record
            .id
            .strip_prefix(prefix)
            .is_some_and(|id| is_hex(id, 8))
        {
            return Err("record.id has the wrong form for its kind".into());
        }
        if name_key(&record.avd) != name_key(name) {
            return Err(format!("it names {} but is filed under {name}", record.avd));
        }
        if !record.path.starts_with('/') {
            return Err("record.path must be absolute".into());
        }
        Ok(record)
    }

    pub fn to_json(&self) -> Value {
        let mut out = json!({
            "schema": 2,
            "id": self.id,
            "avd": self.avd,
            "path": self.path,
            "endpoint": self.endpoint,
            "note": self.note,
            "createdAt": self.created_at.to_string(),
            "updatedAt": self.updated_at.to_string(),
        });
        let mut set = |name: &str, value: Value| out[name] = value;
        match &self.kind {
            Kind::Lease {
                place,
                terms,
                launch,
                state,
            } => {
                set("kind", "lease".into());
                set_place(&mut set, place);
                set("owner", json!(terms.owner));
                set("purpose", terms.purpose.clone().into());
                set("acquiredAt", terms.acquired_at.to_string().into());
                set("expiresAt", terms.expires_at.to_string().into());
                set("pinned", terms.pinned.into());
                set("replaces", terms.replaces.clone().into());
                set("launch", or_null(launch, launch_json));
                match state {
                    LeaseState::Booting { expected } => {
                        set("state", "booting".into());
                        set("session", Value::Null);
                        set("expected", or_null(expected, session_json));
                    }
                    LeaseState::Ready { session } => {
                        set("state", "ready".into());
                        set("session", session_json(session));
                    }
                    LeaseState::Stopping { session, since } => {
                        set("state", "stopping".into());
                        set("session", or_null(session, session_json));
                        set("stoppingSince", since.to_string().into());
                    }
                    LeaseState::Failed { session } => {
                        set("state", "failed".into());
                        set("session", or_null(session, session_json));
                    }
                }
            }
            Kind::Idle {
                place,
                session,
                released_by,
            } => {
                set("kind", "idle".into());
                set("state", "idle".into());
                set_place(&mut set, place);
                set("session", session_json(session));
                set("releasedBy", released_by.clone().into());
            }
            Kind::Ordinary {
                place,
                replaces,
                state,
            } => {
                set("kind", "ordinary".into());
                set_place(&mut set, place);
                set("replaces", replaces.clone().into());
                match state {
                    OrdinaryState::Booting { launch, deadline }
                    | OrdinaryState::Failed { launch, deadline } => {
                        let booting = matches!(state, OrdinaryState::Booting { .. });
                        set("state", if booting { "booting" } else { "failed" }.into());
                        set("session", Value::Null);
                        set("launch", launch_json(launch));
                        set("deadline", deadline.to_string().into());
                    }
                    OrdinaryState::Stopping {
                        session,
                        launch,
                        since,
                    } => {
                        set("state", "stopping".into());
                        set("session", or_null(session, session_json));
                        set("stoppingSince", since.to_string().into());
                        set("launch", or_null(launch, |(launch, _)| launch_json(launch)));
                        if let Some((_, deadline)) = launch {
                            set("deadline", deadline.to_string().into());
                        }
                    }
                }
            }
            Kind::Sdk {
                operation,
                name,
                helper,
                child,
                pgid,
                host_boot,
            } => {
                set("kind", "sdk".into());
                set("state", "writing".into());
                set("operation", word(&SdkOperation::ALL, *operation).into());
                set("name", name.clone().into());
                set("helper", identity_json(helper));
                set("child", or_null(child, identity_json));
                set("pgid", (*pgid).into());
                set("hostBoot", host_boot.clone().into());
            }
        }
        out
    }
}

impl Fields<'_> {
    fn lease(&mut self, state: &str) -> Checked<Kind> {
        let place = self.place()?;
        let terms = Terms {
            owner: self.owner()?,
            purpose: self.text("purpose")?,
            acquired_at: self.time("acquiredAt")?,
            expires_at: self.time("expiresAt")?,
            pinned: self.flag("pinned")?,
            replaces: self.optional("replaces", |fields| fields.text("replaces"))?,
        };
        let launch = self.optional("launch", Self::launch)?;
        let state = match state {
            "booting" => {
                self.null("session")?;
                LeaseState::Booting {
                    expected: self
                        .optional("expected", |fields| fields.session("expected", false))?,
                }
            }
            "ready" => LeaseState::Ready {
                session: self.session("session", false)?,
            },
            "stopping" => LeaseState::Stopping {
                session: self.optional("session", |fields| fields.session("session", false))?,
                since: self.time("stoppingSince")?,
            },
            "failed" => LeaseState::Failed {
                session: self.optional("session", |fields| fields.session("session", false))?,
            },
            _ => return Err(format!("invalid lease state {state}")),
        };
        Ok(Kind::Lease {
            place,
            terms,
            launch,
            state,
        })
    }

    fn ordinary(&mut self, state: &str) -> Checked<Kind> {
        let place = self.place()?;
        let replaces = self.optional("replaces", |fields| fields.text("replaces"))?;
        let state = match state {
            "booting" | "failed" => {
                self.null("session")?;
                let (launch, deadline) = (self.launch()?, self.time("deadline")?);
                if state == "booting" {
                    OrdinaryState::Booting { launch, deadline }
                } else {
                    OrdinaryState::Failed { launch, deadline }
                }
            }
            "stopping" => OrdinaryState::Stopping {
                session: self.optional("session", |fields| fields.session("session", true))?,
                // It has a deadline exactly when it has a launch.
                launch: self.optional("launch", |fields| {
                    Ok((fields.launch()?, fields.time("deadline")?))
                })?,
                since: self.time("stoppingSince")?,
            },
            _ => return Err(format!("invalid ordinary state {state}")),
        };
        Ok(Kind::Ordinary {
            place,
            replaces,
            state,
        })
    }
}

impl PhoneRecord {
    /// Reads a phone's record file. `name` is the file's name without `.json`.
    pub fn parse(text: &[u8], name: &str) -> Checked<Self> {
        let value = parse_object(text)?;
        let mut fields = Fields::of(&value, "record")?;
        fields.get("schema")?;
        let kind = match fields.text("kind")?.as_str() {
            "phone" => PhoneKind::Lease {
                id: fields.lease_id("id")?,
                owner: fields.owner()?,
                purpose: fields.text("purpose")?,
                acquired_at: fields.time("acquiredAt")?,
                expires_at: fields.time("expiresAt")?,
            },
            "hold" => PhoneKind::Hold {
                note: fields.optional("note", |fields| fields.text("note"))?,
                created_at: fields.time("createdAt")?,
                ended_lease: fields
                    .optional("endedLease", |fields| fields.lease_id("endedLease"))?,
            },
            other => return Err(format!("invalid kind {other}")),
        };
        let record = Self {
            phone: fields.text("phone")?,
            model: fields.optional("model", |fields| fields.text("model"))?,
            kind,
        };
        fields.finish()?;
        if !is_phone_serial(name) {
            return Err("invalid file name".into());
        }
        if record.phone != name {
            return Err(format!(
                "it names {} but is filed under {name}",
                record.phone
            ));
        }
        Ok(record)
    }

    pub fn to_json(&self) -> Value {
        match &self.kind {
            PhoneKind::Lease {
                id,
                owner,
                purpose,
                acquired_at,
                expires_at,
            } => json!({
                "schema": 2,
                "kind": "phone",
                "id": id,
                "phone": self.phone,
                "model": self.model,
                "owner": owner,
                "purpose": purpose,
                "acquiredAt": acquired_at.to_string(),
                "expiresAt": expires_at.to_string(),
            }),
            PhoneKind::Hold {
                note,
                created_at,
                ended_lease,
            } => json!({
                "schema": 2,
                "kind": "hold",
                "phone": self.phone,
                "model": self.model,
                "note": note,
                "createdAt": created_at.to_string(),
                "endedLease": ended_lease,
            }),
        }
    }
}

fn word<T: PartialEq>(all: &[(T, &'static str)], value: T) -> &'static str {
    let (_, word) = all
        .iter()
        .find(|(each, _)| *each == value)
        .expect("every value is listed");
    word
}

fn or_null<T>(value: &Option<T>, json: impl Fn(&T) -> Value) -> Value {
    value.as_ref().map_or(Value::Null, json)
}

fn set_place(set: &mut impl FnMut(&str, Value), place: &Place) {
    set("serial", place.serial.clone().into());
    set("port", place.port.into());
}

fn identity_json(identity: &Identity) -> Value {
    json!({
        "pid": identity.pid,
        "startSec": identity.start_sec,
        "startUsec": identity.start_usec,
    })
}

fn session_json(session: &Session) -> Value {
    json!({ "bootId": session.boot_id, "process": identity_json(&session.process) })
}

fn launch_json(launch: &Launch) -> Value {
    let process = launch.process.as_ref();
    json!({
        "id": launch.id,
        "mode": launch.mode,
        "pid": process.map(|process| process.identity.pid),
        "pgid": process.map(|process| process.pgid),
        "startSec": process.map(|process| process.identity.start_sec),
        "startUsec": process.map(|process| process.identity.start_usec),
        "hostBoot": launch.host_boot,
        "launcher": { "path": launch.launcher.path, "sha256": launch.launcher.sha256 },
        "qemu": { "path": launch.qemu.path, "sha256": launch.qemu.sha256 },
        "options": launch.options,
        "log": launch.log,
        "phase": word(&Phase::ALL, launch.phase),
        "registered": launch.registered,
    })
}
