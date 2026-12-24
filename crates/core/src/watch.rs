//! Follows the list of connected devices.
//!
//! One `adb track-devices` reports every change, so nothing runs while nothing changes.

use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::adb::{self, Adb, Session};
use crate::devices::{self, Device, IDENTITY_LIMIT, Kind};
use crate::process::{Cancel, Next, Running};
use crate::{Code, Error};

/// adb sends the first list at once, unless it has to start its server.
const FIRST_LIST: Duration = Duration::from_secs(10);
/// How long to wait before asking a server again that went away.
const RETRY: Duration = Duration::from_secs(1);
/// How long to wait before asking an emulator again that did not answer. It doubles.
const FIRST_ASK_AGAIN: Duration = Duration::from_secs(2);
const LAST_ASK_AGAIN: Duration = Duration::from_secs(30);
/// Output closes when adb exits, which is noticed at once. This is only for something else
/// that keeps it open.
const EXIT_CHECK: Duration = Duration::from_secs(5);
/// How long adb has to exit once it closed its output, so that it can say why.
const EXIT_LIMIT: Duration = Duration::from_secs(1);

#[derive(Debug)]
pub enum Update<'a> {
    /// All devices, whatever changed.
    Devices(&'a [Device]),
    /// There is no list for now. It is being tried again.
    Unavailable(&'a Error),
}

/// Reports the devices, and then every change, until it is canceled or `tell` fails.
///
/// What equals the last report is not repeated.
pub fn watch<E>(
    adb: &Adb,
    cancel: &Cancel,
    mut tell: impl FnMut(Update) -> Result<(), E>,
) -> Result<(), E> {
    let mut told = Told::Nothing;
    loop {
        let error = match follow(adb, cancel, &mut told, &mut tell)? {
            Some(error) => error,
            None => return Ok(()),
        };
        // An answer to the cancel is not a failure of adb.
        if cancel.is_requested() {
            return Ok(());
        }
        let is_news = !matches!(&told, Told::Unavailable(last) if *last == error);
        if is_news {
            tell(Update::Unavailable(&error))?;
            told = Told::Unavailable(error);
        }
        if cancel.wait(RETRY) {
            return Ok(());
        }
    }
}

enum Told {
    Nothing,
    Devices(Vec<Device>),
    Unavailable(Error),
}

/// Follows one connection to the server. Returns why it ended, or `None` once canceled.
fn follow<E>(
    adb: &Adb,
    cancel: &Cancel,
    told: &mut Told,
    tell: &mut impl FnMut(Update) -> Result<(), E>,
) -> Result<Option<Error>, E> {
    let broken = |message: String| {
        Some(Error::new(Code::AdbFailed, message).with("adb", adb.path.to_string_lossy()))
    };
    if cancel.is_requested() {
        return Ok(None);
    }
    let mut command = Command::new(&adb.path);
    command
        .args(["track-devices", "-l"])
        .env_remove("ANDROID_SERIAL");
    let mut running = match Running::start(&mut command, Stdio::null()) {
        Ok(running) => running,
        Err(error) => return Ok(broken(format!("Could not run adb: {error}"))),
    };
    let first_list = Instant::now() + FIRST_LIST;
    let mut received = Vec::new();
    let mut devices: Option<Vec<Device>> = None;
    // The numbers of connections start again with each server, so this does too.
    let mut identities = Identities::default();
    let mut exit_limit = None;
    loop {
        let deadline = exit_limit.or(match &devices {
            None => Some(first_list),
            Some(_) => identities.ask_again_at(),
        });
        match running.next(deadline, cancel, EXIT_CHECK) {
            Ok(Next::Output(bytes)) => received.extend(bytes),
            Ok(Next::Canceled) => return Ok(None),
            Ok(Next::OutputClosed) => {
                exit_limit = Some(Instant::now() + EXIT_LIMIT);
                continue;
            }
            Ok(Next::TimedOut) if exit_limit.is_some() => {
                return Ok(broken("adb closed its output but did not exit.".into()));
            }
            Ok(Next::TimedOut) if devices.is_none() => {
                return Ok(broken("adb sent no list of devices in time.".into()));
            }
            Ok(Next::TimedOut) => {}
            Ok(Next::Ended) => {
                let ending = running.finish();
                return Ok(Some(adb::failure_with(ending, &running.stderr)));
            }
            Err(error) => return Ok(broken(format!("Could not read from adb: {error}"))),
        }
        // Only the newest list still matters.
        loop {
            match take_list(&mut received) {
                Ok(Some(list)) => {
                    devices = Some(devices::parse_lines(list.lines()));
                    // What adb said before, such as that it started its server, will not be
                    // why it ends.
                    running.stderr.clear();
                }
                Ok(None) => break,
                Err(()) => return Ok(broken("adb did not return a list of devices.".into())),
            }
        }
        let Some(devices) = &mut devices else {
            continue;
        };
        identities.fill_in(devices, adb, cancel);
        if cancel.is_requested() {
            return Ok(None);
        }
        if !matches!(told, Told::Devices(last) if last == devices) {
            tell(Update::Devices(devices))?;
            *told = Told::Devices(devices.clone());
        }
    }
}

/// Removes the first list, if all of it has arrived: its length as four hex digits, then
/// the lines that `adb devices -l` prints.
fn take_list(received: &mut Vec<u8>) -> Result<Option<String>, ()> {
    const HEADER: usize = 4;
    let Some(header) = received.get(..HEADER) else {
        return Ok(None);
    };
    if !header.iter().all(u8::is_ascii_hexdigit) {
        return Err(());
    }
    let length = std::str::from_utf8(header).map_err(drop)?;
    let end = HEADER + usize::from_str_radix(length, 16).map_err(drop)?;
    if received.len() < end {
        return Ok(None);
    }
    let list = String::from_utf8_lossy(&received[HEADER..end]).into_owned();
    received.drain(..end);
    Ok(Some(list))
}

/// What the emulators said that they run. One connection never runs anything else.
#[derive(Default)]
struct Identities(HashMap<String, Asked>);

struct Asked {
    /// As it was after the answer.
    device: Device,
    /// `None` if it has answered.
    again: Option<(Instant, Duration)>,
}

impl Asked {
    fn is_due(&self, device: &Device) -> bool {
        // One that just came online can answer now.
        self.again
            .is_some_and(|(at, _)| at <= Instant::now() || self.device.state != device.state)
    }
}

impl Identities {
    fn ask_again_at(&self) -> Option<Instant> {
        self.0.values().filter_map(|it| Some(it.again?.0)).min()
    }

    fn fill_in(&mut self, devices: &mut [Device], adb: &Adb, cancel: &Cancel) {
        // An adb without connection numbers leaves only the serial.
        let key = |it: &Device| it.transport_id.clone().unwrap_or_else(|| it.serial.clone());
        self.0.retain(|id, asked| {
            let mut same = devices.iter().filter(|it| key(it) == *id);
            same.any(|it| it.serial == asked.device.serial && it.kind == asked.device.kind)
        });
        let known = &self.0;
        let due = devices.iter_mut().filter(|it| {
            it.kind != Kind::Physical && known.get(&key(it)).is_none_or(|asked| asked.is_due(it))
        });
        let mut due: Vec<_> = due.collect();
        let session = Session {
            deadline: Instant::now() + IDENTITY_LIMIT,
            cancel,
        };
        devices::identify_all(due.iter_mut().map(|it| &mut **it), adb, session);
        for device in due {
            let id = key(device);
            let again = device.identity_error.is_some().then(|| {
                let last = self.0.get(&id).and_then(|asked| asked.again);
                let wait = last.map_or(FIRST_ASK_AGAIN, |(_, wait)| (wait * 2).min(LAST_ASK_AGAIN));
                (Instant::now() + wait, wait)
            });
            let device = device.clone();
            self.0.insert(id, Asked { device, again });
        }
        for device in devices {
            if let Some(Asked { device: asked, .. }) = self.0.get(&key(device)) {
                device.name.clone_from(&asked.name);
                device.avd.clone_from(&asked.avd);
                device.droidsim.clone_from(&asked.droidsim);
                device.identity_error.clone_from(&asked.identity_error);
            }
        }
    }
}
