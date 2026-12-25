//! Goes on with new entries, and after a lost connection where it stopped.

use std::time::{Duration, Instant};

use super::queue::Queue;
use super::{About, Entry, Filter, Known, Mark, Range, Step, Stream};
use crate::adb::{Adb, Session};
use crate::devices::{self, Device, Kind};
use crate::process::Cancel;
use crate::{Code, Error, Result};

const ASKING: Duration = Duration::from_secs(15);
const READING: Duration = Duration::from_secs(60);
/// How often to look whether the device is there again.
const LOOK: Duration = Duration::from_secs(1);
/// How long to wait before each new try with a device that is there.
const WAITS: [u64; 5] = [0, 1, 2, 4, 8];
/// A connection that lasted this long was a good one.
const GOOD: Duration = Duration::from_secs(10);
/// How often an emulator may fail to say what it runs.
const UNCLEAR: usize = 5;
/// How long the last known entry may take to come, once others do. Then it is gone.
const SEARCH: Duration = Duration::from_secs(3);
/// For the whole log, which can be large.
const LONG_SEARCH: Duration = Duration::from_secs(10);
const HELD_LIMIT: usize = 8 * 1024 * 1024;

pub struct Follow {
    pub filter: Filter,
    /// What to begin with.
    pub range: Range,
    pub time: Option<Duration>,
}

/// Why entries are missing between those before and after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gap {
    /// So many were dropped because nobody took them.
    SlowReader(usize),
    /// The last known entry has gone from the device's log.
    NotInLog,
    Restarted,
    /// As `NotInLog`, and the device's clock went back.
    ClockChanged,
}

#[derive(Debug)]
pub enum Update {
    /// Whether the app is installed is `None` if nobody asked for one.
    Connected {
        is_installed: Option<bool>,
    },
    Entries(Vec<Entry>),
    Gap(Gap),
    /// It is being tried again.
    Disconnected(Error),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    TimeLimit,
    Requested,
}

/// Tells of the past and then of new entries, until the time is over, `cancel` is requested or
/// `tell` fails.
///
/// Reading has a thread of its own, so that a slow `tell` never holds up the device. Once that
/// ends, for whatever reason, `cancel` is requested, so `tell` can wait until then.
pub fn follow<E>(
    adb: &Adb,
    device: &Device,
    what: &Follow,
    cancel: &Cancel,
    mut tell: impl FnMut(Update) -> std::result::Result<(), E>,
) -> std::result::Result<Result<Ended>, E> {
    /// Ends the telling even if the reading ends in a panic.
    struct Closing<'a>(&'a Queue, &'a Cancel);
    impl Drop for Closing<'_> {
        fn drop(&mut self) {
            self.0.close();
            self.1.request();
        }
    }
    let queue = Queue::default();
    std::thread::scope(|scope| {
        let reading = scope.spawn(|| {
            let _closing = Closing(&queue, cancel);
            let mut reader = Reader {
                adb,
                what,
                cancel,
                queue: &queue,
                device: device.clone(),
                end: None,
                has_connected: false,
                last: None,
                skipping: None,
                clock: None,
                is_shared: false,
            };
            reader.run()
        });
        while let Some(update) = queue.next() {
            if let Err(error) = tell(update) {
                cancel.request();
                return Err(error);
            }
        }
        Ok(reading
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
    })
}

struct Reader<'a> {
    adb: &'a Adb,
    what: &'a Follow,
    cancel: &'a Cancel,
    queue: &'a Queue,
    /// With its present connection.
    device: Device,
    end: Option<Instant>,
    /// From then on, being canceled is a success.
    has_connected: bool,
    /// The last entry that was read, whether it matched or not.
    last: Option<Mark>,
    /// Up to this time, nothing is new until something later has come.
    skipping: Option<i64>,
    /// What the device's clock said, and when.
    clock: Option<(u32, Instant)>,
    /// Another phone had the same serial at some time, so it does not tell which one this is.
    is_shared: bool,
}

/// One connection.
struct Connection {
    about: About,
    known: Known,
}

enum Found {
    Same(About),
    Other,
    Unclear,
}

enum Stop {
    Over(Ended),
    Lost(Error),
}

impl<'a> Reader<'a> {
    fn run(&mut self) -> Result<Ended> {
        let mut connection = match self.first() {
            Ok(connection) => connection,
            Err(error) => {
                let ended = self.over().filter(|_| self.has_connected);
                return ended.ok_or(error);
            }
        };
        let mut went_back = false;
        let mut tries = 0;
        loop {
            let began = Instant::now();
            let error = match self.stream(&mut connection, went_back) {
                Stop::Over(ended) => return Ok(ended),
                Stop::Lost(error) => error,
            };
            self.queue.tell(Update::Disconnected(error));
            if began.elapsed() >= GOOD {
                tries = 0;
            }
            let boot = connection.about.boot.take();
            let serial = connection.about.serial.take();
            connection = match self.reconnect(serial.as_deref(), &mut tries)? {
                Ok(connection) => connection,
                Err(ended) => return Ok(ended),
            };
            // What the device no longer says, it said before.
            connection.about.serial = connection.about.serial.or(serial);
            let is_restarted =
                matches!((&boot, &connection.about.boot), (Some(a), Some(b)) if a != b);
            connection.about.boot = connection.about.boot.or(boot);
            self.connected(&connection);
            if is_restarted {
                self.queue.tell(Update::Gap(Gap::Restarted));
                self.last = None;
            }
            went_back = self.went_back(&connection.about);
        }
    }

    /// Asks the device what it is, and reads the past.
    fn first(&mut self) -> Result<Connection> {
        let filter = &self.what.filter;
        let session = self.session(ASKING);
        self.find(session);
        let about = super::about(self.adb, &self.device, session)?;
        self.clock = about.clock.map(|it| (it, about.answered));
        super::refuse_old(&about, &self.device, filter)?;
        let known = super::known(self.adb, &self.device, &about, filter, session)?;
        let mut connection = Connection { about, known };
        // All after this entry is new, which holds from `connected` on.
        self.last = super::newest(self.adb, &self.device, self.session(READING))?;
        self.connected(&connection);
        let past = match self.last {
            Some(_) if self.what.range.lines > 0 => super::read_past(
                self.adb,
                &self.device,
                filter,
                &self.what.range,
                connection.about.clock,
                self.last,
                &mut connection.known,
                self.session(READING),
            )?,
            _ => super::Past::default(),
        };
        self.queue.add(past.entries);
        self.end = self.what.time.map(|time| Instant::now() + time);
        Ok(connection)
    }

    fn connected(&mut self, connection: &Connection) {
        let package = self.what.filter.package.as_deref();
        let is_installed = package.and_then(|it| Some(connection.known.apps.as_ref()?.has(it)));
        self.queue.tell(Update::Connected { is_installed });
        self.has_connected = true;
    }

    fn session(&self, limit: Duration) -> Session<'a> {
        let deadline = Instant::now() + limit;
        Session {
            deadline: self.end.map_or(deadline, |end| end.min(deadline)),
            cancel: self.cancel,
        }
    }

    fn over(&self) -> Option<Ended> {
        if self.cancel.is_requested() {
            Some(Ended::Requested)
        } else if self.end.is_some_and(|end| Instant::now() >= end) {
            Some(Ended::TimeLimit)
        } else {
            None
        }
    }

    /// Whether the device's clock was set back since it was last asked.
    fn went_back(&mut self, about: &About) -> bool {
        let before = self.clock;
        self.clock = about.clock.map(|it| (it, about.answered));
        let (Some(clock), Some((before, then))) = (about.clock, before) else {
            return false;
        };
        // While this computer sleeps, its time stands still, so the device can only seem ahead.
        // The device read its clock before it answered.
        let passed = about.asked.saturating_duration_since(then).as_secs();
        let now = u64::from(clock) + u64::from(super::OUT_OF_ORDER);
        let is_before_last = self.last.is_some_and(|it| now < u64::from(it.seconds));
        now < u64::from(before) + passed || is_before_last
    }

    /// `went_back` says that the device's clock did.
    fn stream(&mut self, connection: &mut Connection, went_back: bool) -> Stop {
        self.skipping = None;
        let (from, missing) = match self.last {
            None => (String::new(), Gap::NotInLog),
            // Asked by time, Android would leave out what is new.
            Some(_) if went_back => (String::new(), Gap::ClockChanged),
            Some(last) => (super::from(last.seconds), Gap::NotInLog),
        };
        let mut stream = match Stream::start(self.adb, &self.device, &from) {
            Ok(stream) => stream,
            Err(error) => return Stop::Lost(error),
        };
        let mut search = self.last.map(|last| Search {
            last,
            limit: if from.is_empty() { LONG_SEARCH } else { SEARCH },
            until: None,
            held: Vec::new(),
            size: 0,
        });
        loop {
            let until = search.as_ref().and_then(|it| it.until);
            let deadline = self.end.into_iter().chain(until).min();
            match stream.next(deadline, self.cancel) {
                Step::Entries(entries) => match &mut search {
                    None => self.pass(connection, entries),
                    Some(searching) => {
                        if let Some(new) = searching.look(entries) {
                            search = None;
                            self.pass(connection, new);
                        }
                    }
                },
                Step::Canceled | Step::TimedOut => {}
                // What is held back will come again.
                Step::Ended(error) => {
                    let error = error.unwrap_or_else(|| super::broken_off(&self.device.serial));
                    return Stop::Lost(error);
                }
            }
            let ended = self.over();
            if let Some(gone) =
                search.take_if(|it| it.until.is_some() && ended.is_some() || it.is_over())
            {
                self.queue.tell(Update::Gap(missing));
                let about = &connection.about;
                let waited = u32::try_from(about.asked.elapsed().as_secs()).unwrap_or(0);
                let clock = about.clock;
                if missing == Gap::NotInLog {
                    self.skipping = self.last.map(|it| it.micros());
                }
                let new = gone.remaining(missing, clock.map(|it| it.saturating_add(waited)));
                self.pass(connection, new);
            }
            if let Some(ended) = ended {
                return Stop::Over(ended);
            }
        }
    }

    /// Hands over what matches.
    fn pass(&mut self, connection: &mut Connection, mut entries: Vec<Entry>) {
        if let Some(old) = self.skipping {
            let new = entries.iter().position(|it| it.micros > old);
            entries.drain(..new.unwrap_or(entries.len()));
            self.skipping = new.is_none().then_some(old);
        }
        self.last = entries.last().map(|it| it.mark).or(self.last);
        let session = self.session(ASKING);
        connection
            .known
            .learn(&entries, self.adb, &self.device, session);
        let filter = &self.what.filter;
        let apps = connection.known.apps.as_ref();
        let matching = entries
            .into_iter()
            .filter_map(|mut entry| filter.takes(&mut entry, apps).then_some(entry));
        self.queue.add(matching);
    }

    /// Waits for the same device. The outer error is final.
    fn reconnect(
        &mut self,
        serial: Option<&str>,
        tries: &mut usize,
    ) -> Result<std::result::Result<Connection, Ended>> {
        let mut unclear = 0;
        loop {
            let wait = Duration::from_secs(WAITS[(*tries).min(WAITS.len() - 1)]);
            if let Some(ended) = self.pause(wait) {
                return Ok(Err(ended));
            }
            let mut device = loop {
                let session = self.session(ASKING);
                if let Some(device) = self.find(session) {
                    break device;
                }
                if let Some(ended) = self.pause(LOOK) {
                    return Ok(Err(ended));
                }
            };
            *tries += 1;
            // It may not be able to answer yet, so what fails is tried again.
            let about = match self.compare(&mut device, serial) {
                Ok(Found::Same(about)) => about,
                Ok(Found::Unclear) if unclear < UNCLEAR => {
                    unclear += 1;
                    continue;
                }
                Ok(Found::Other | Found::Unclear) => {
                    let message = format!("{} is another device now.", device.serial);
                    let error = Error::new(Code::DeviceReplaced, message);
                    return Err(error.with("serial", device.serial));
                }
                Err(_) => continue,
            };
            let session = self.session(ASKING);
            let filter = &self.what.filter;
            if let Ok(known) = super::known(self.adb, &device, &about, filter, session) {
                self.device = device;
                return Ok(Ok(Connection { about, known }));
            }
        }
    }

    /// The device that has the serial now, if it is ready.
    fn find(&mut self, session: Session) -> Option<Device> {
        let mut listed = devices::list(self.adb, session).unwrap_or_default();
        listed.retain(|it| it.serial == self.device.serial);
        self.is_shared |= listed.len() > 1;
        listed.retain(Device::is_ready);
        let id = &self.device.transport_id;
        let same = listed.iter().position(|it| it.transport_id == *id);
        (!listed.is_empty()).then(|| listed.swap_remove(same.unwrap_or(0)))
    }

    /// Returns how it ended if it did meanwhile.
    fn pause(&self, time: Duration) -> Option<Ended> {
        let end = self
            .end
            .map(|end| end.saturating_duration_since(Instant::now()));
        self.cancel.wait(end.map_or(time, |end| end.min(time)));
        self.over()
    }

    /// Whether this is the device from before, whatever connection it has.
    fn compare(&self, device: &mut Device, serial: Option<&str>) -> Result<Found> {
        let session = self.session(ASKING);
        devices::identify_one(device, self.adb, session)?;
        if device.kind != self.device.kind {
            return Ok(Found::Other);
        }
        let about = super::about(self.adb, device, session)?;
        let has_same_connection =
            device.transport_id.is_some() && device.transport_id == self.device.transport_id;
        let is_same = match device.kind {
            Kind::Physical if self.is_shared => None,
            Kind::Physical => serial.and_then(|before| Some(before == about.serial.as_deref()?)),
            _ => match (&self.device.avd, &device.avd) {
                (Some(before), Some(now)) => Some(before.path == now.path),
                (Some(_), None) => return Ok(Found::Unclear),
                (None, _) => None,
            },
        };
        Ok(if is_same.unwrap_or(has_same_connection) {
            Found::Same(about)
        } else {
            Found::Other
        })
    }
}

/// Holds back what comes, until the last known entry does.
struct Search {
    last: Mark,
    limit: Duration,
    until: Option<Instant>,
    held: Vec<Entry>,
    size: usize,
}

impl Search {
    /// Returns what is new, once it has been found.
    fn look(&mut self, mut entries: Vec<Entry>) -> Option<Vec<Entry>> {
        self.until.get_or_insert(Instant::now() + self.limit);
        if let Some(at) = entries.iter().rposition(|it| it.mark == self.last) {
            return Some(entries.split_off(at + 1));
        }
        self.size += entries.iter().map(Entry::size).sum::<usize>();
        self.held.extend(entries);
        // If it is not found, there is a gap before these anyway.
        let mut dropped = 0;
        while self.size > HELD_LIMIT {
            self.size -= self.held[dropped].size();
            dropped += 1;
        }
        self.held.drain(..dropped);
        None
    }

    /// What can be new if it was not found. Android removes old entries from each part of the log
    /// by itself, so others from before may still be there.
    fn remaining(mut self, missing: Gap, clock: Option<u32>) -> Vec<Entry> {
        if let (Gap::ClockChanged, Some(clock)) = (missing, clock) {
            // The old ones come first, and some are later than it is now.
            let now = i64::from(clock.saturating_add(super::OUT_OF_ORDER)) * 1_000_000;
            let old = self.held.iter().rposition(|it| it.micros > now);
            self.held.drain(..old.map_or(0, |at| at + 1));
        }
        self.held
    }

    fn is_over(&self) -> bool {
        self.until.is_some_and(|until| Instant::now() >= until)
    }
}
