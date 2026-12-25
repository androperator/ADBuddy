//! Reads a device's log, and follows it through lost connections.

mod apps;
mod entry;
mod follow;
mod queue;

use std::collections::VecDeque;
use std::process::Stdio;
use std::time::{Duration, Instant};

use apps::{Apps, Known};
pub use entry::{Entry, Level, Mark};
pub use follow::{Ended, Follow, Gap, Update, follow};

use crate::adb::{self, Adb, Session};
use crate::devices::Device;
use crate::process::{Cancel, Ending, Next, Output, Running};
use crate::{Code, Error, Result};
use entry::Parser;

/// The most that is kept of the past.
const PAST_LIMIT: usize = 32 * 1024 * 1024;
/// Entries are not quite in the order of their times.
const OUT_OF_ORDER: u32 = 2;
/// Output closes when adb exits, which is noticed at once.
const EXIT_CHECK: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Since {
    /// By the device's clock.
    Ago(Duration),
    /// Microseconds since 1970.
    Time(i64),
}

#[derive(Clone, Debug)]
pub struct Filter {
    pub package: Option<String>,
    pub level: Level,
}

/// Which entries of the past.
#[derive(Clone, Copy, Debug)]
pub struct Range {
    /// The newest, if there are more.
    pub lines: usize,
    pub since: Option<Since>,
}

#[derive(Debug, Default)]
pub struct Past {
    /// The oldest first.
    pub entries: VecDeque<Entry>,
    /// Whether there were more that match.
    pub has_older: bool,
}

/// What a device says about itself.
struct About {
    api: Option<u32>,
    /// Seconds since 1970.
    clock: Option<u32>,
    /// When this computer asked, and had the answer.
    asked: Instant,
    answered: Instant,
    /// Another one after each start of Android.
    boot: Option<String>,
    serial: Option<String>,
}

/// Reads the past, and ends.
pub fn past(
    adb: &Adb,
    device: &Device,
    filter: &Filter,
    range: &Range,
    session: Session,
) -> Result<Past> {
    let about = about(adb, device, session)?;
    refuse_old(&about, device, filter)?;
    let mut known = known(adb, device, &about, filter, session)?;
    if let (Some(package), Some(apps)) = (&filter.package, &known.apps)
        && !apps.has(package)
    {
        let message = format!("{package} is not installed on {}.", device.serial);
        let error = Error::new(Code::AppNotInstalled, message);
        return Err(error.with("package", package.as_str()));
    }
    let clock = about.clock;
    read_past(adb, device, filter, range, clock, None, &mut known, session)
}

fn about(adb: &Adb, device: &Device, session: Session) -> Result<About> {
    const ASK: &str = "echo api=$(getprop ro.build.version.sdk); echo clock=$(date +%s); \
                       echo boot=$(cat /proc/sys/kernel/random/boot_id 2>/dev/null); \
                       echo serial=$(getprop ro.serialno)";
    let asked = Instant::now();
    let said = adb.ask(device, ASK, session)?;
    let answered = Instant::now();
    let value = |name: &str| {
        let mut lines = said.lines().filter_map(|line| line.trim().split_once('='));
        let value = lines.find(|(it, _)| *it == name)?.1.trim();
        (!value.is_empty()).then(|| value.to_owned())
    };
    Ok(About {
        api: value("api").and_then(|it| it.parse().ok()),
        clock: value("clock").and_then(|it| it.parse().ok()),
        asked,
        answered,
        boot: value("boot"),
        serial: value("serial"),
    })
}

fn refuse_old(about: &About, device: &Device, filter: &Filter) -> Result<()> {
    let needed = match about.api {
        // It would mix its messages into the entries.
        Some(..24) => "Android 7",
        Some(24..26) if filter.package.is_some() => "Android 8 to find the entries of one app",
        _ => return Ok(()),
    };
    let message = format!("This needs {needed} or later.");
    Err(Error::new(Code::UnsupportedDevice, message).with("serial", device.serial.as_str()))
}

/// Without a filter by app, the names can be missing.
fn known(
    adb: &Adb,
    device: &Device,
    about: &About,
    filter: &Filter,
    session: Session,
) -> Result<Known> {
    if about.api.is_some_and(|api| api < 26) {
        return Ok(Known::never());
    }
    let apps = match Apps::list(adb, device, session) {
        Ok(None) if filter.package.is_some() => {
            let message = format!("{} did not list its apps.", device.serial);
            Err(Error::new(Code::AdbFailed, message))
        }
        Err(error) if filter.package.is_none() && error.code != Code::Canceled => Ok(None),
        listed => listed,
    };
    apps.map(Known::new)
}

/// Reads up to the entry `until`, if there is one.
#[allow(clippy::too_many_arguments)]
fn read_past(
    adb: &Adb,
    device: &Device,
    filter: &Filter,
    range: &Range,
    clock: Option<u32>,
    until: Option<Mark>,
    known: &mut Known,
    session: Session,
) -> Result<Past> {
    let since = match range.since {
        None => None,
        Some(Since::Time(micros)) => Some(micros),
        Some(Since::Ago(time)) => {
            let Some(clock) = clock else {
                let message = format!("{} did not say what time it is.", device.serial);
                return Err(Error::new(Code::AdbFailed, message));
            };
            Some((i64::from(clock) - time.as_secs().cast_signed()) * 1_000_000)
        }
    };
    let is_filtered = filter.package.is_some() || filter.level > Level::V;
    let which = match since {
        Some(micros) => {
            let seconds = u32::try_from(micros.div_euclid(1_000_000)).unwrap_or(0);
            format!("-d{}", from(seconds))
        }
        // Counted from the end, new entries would push out past ones.
        None if is_filtered || until.is_some() => "-d".into(),
        // One more tells whether there are any.
        None => format!("-t {}", range.lines + 1),
    };
    let mut past = Past::default();
    let mut size = 0;
    // Newer ones are not a part of the past.
    let mut is_past = true;
    read(adb, device, &which, session, |entries| {
        // Once is enough here: it is only a moment since the list was made. Apps that are gone
        // would cost a question each.
        if !known.has_asked() {
            known.learn(&entries, adb, device, session);
        }
        for mut entry in entries {
            if !is_past {
                return;
            }
            is_past = until != Some(entry.mark);
            if since.is_some_and(|since| entry.micros < since)
                || !filter.takes(&mut entry, known.apps.as_ref())
            {
                continue;
            }
            size += entry.size();
            past.entries.push_back(entry);
            while past.entries.len() > range.lines || size > PAST_LIMIT {
                let oldest = past.entries.pop_front();
                size -= oldest.map_or(0, |it| it.size());
                past.has_older = true;
            }
        }
    })?;
    if until.is_some() && is_past {
        // All of these are newer.
        return Ok(Past::default());
    }
    Ok(past)
}

/// The last entry of the log.
fn newest(adb: &Adb, device: &Device, session: Session) -> Result<Option<Mark>> {
    let mut newest = None;
    read(adb, device, "-t 1", session, |entries| {
        newest = entries.last().map(|it| it.mark);
    })?;
    Ok(newest)
}

/// Reads until logcat ends by itself.
fn read(
    adb: &Adb,
    device: &Device,
    which: &str,
    session: Session,
    mut each: impl FnMut(Vec<Entry>),
) -> Result<()> {
    let mut stream = Stream::start(adb, device, which)?;
    loop {
        let ending = match stream.next(Some(session.deadline), session.cancel) {
            Step::Entries(entries) => {
                each(entries);
                continue;
            }
            Step::Ended(None) => return Ok(()),
            Step::Ended(Some(error)) => return Err(error),
            Step::TimedOut => Ending::TimedOut,
            Step::Canceled => Ending::Canceled,
        };
        return Err(adb::failure(ending, Code::LogcatFailed));
    }
}

/// Asks for all entries from then on, and some before.
fn from(seconds: u32) -> String {
    match seconds.saturating_sub(OUT_OF_ORDER) {
        0 => String::new(),
        // Without a fraction, it would be a count.
        seconds => format!(" -T {seconds}.0"),
    }
}

impl Filter {
    /// Fills in the app too.
    fn takes(&self, entry: &mut Entry, apps: Option<&Apps>) -> bool {
        if entry.level < self.level {
            return false;
        }
        if let Some(package) = &self.package
            && !apps.is_some_and(|apps| apps.is_of(entry.uid, package))
        {
            return false;
        }
        entry.package = apps.and_then(|apps| apps.name(entry.uid));
        true
    }
}

/// One `logcat` on the device.
struct Stream {
    running: Running,
    parser: Parser,
    device: Device,
}

enum Step {
    Entries(Vec<Entry>),
    /// With an error, unless it came to its end by itself.
    Ended(Option<Error>),
    TimedOut,
    Canceled,
}

impl Stream {
    /// Nothing but fixed text and numbers may be in `which`.
    fn start(adb: &Adb, device: &Device, which: &str) -> Result<Self> {
        let [how, whom] = adb::target(device.transport_id.as_deref(), &device.serial);
        // Without a terminal, nothing in the data is changed, and messages come apart from it.
        let logcat = format!("exec logcat -B {which}");
        let mut command = adb.command(&[how, whom, "shell", "-T", logcat.trim_end()]);
        let running = Running::start(&mut command, Stdio::null())
            .map_err(|error| Error::new(Code::AdbFailed, format!("Could not run adb: {error}")))?;
        Ok(Self {
            running,
            parser: Parser::default(),
            device: device.clone(),
        })
    }

    fn next(&mut self, deadline: Option<Instant>, cancel: &Cancel) -> Step {
        loop {
            match self.running.next(deadline, cancel, EXIT_CHECK) {
                Ok(Next::Output(bytes)) => {
                    self.parser.add(&bytes);
                    let mut entries = Vec::new();
                    loop {
                        match self.parser.next() {
                            Ok(Some(entry)) => entries.push(entry),
                            Ok(None) => break,
                            // The next call says why.
                            Err(_) if !entries.is_empty() => return Step::Entries(entries),
                            Err(_) => return Step::Ended(Some(self.not_a_log())),
                        }
                    }
                    if !entries.is_empty() {
                        return Step::Entries(entries);
                    }
                }
                Ok(Next::OutputClosed) => {}
                Ok(Next::Ended) => return Step::Ended(self.why()),
                Ok(Next::TimedOut) => return Step::TimedOut,
                Ok(Next::Canceled) => return Step::Canceled,
                Err(error) => {
                    let message = format!("Could not read from adb: {error}");
                    return Step::Ended(Some(Error::new(Code::AdbFailed, message)));
                }
            }
        }
    }

    fn not_a_log(&self) -> Error {
        let serial = self.device.serial.as_str();
        let message = format!("{serial} sent something that is no log.");
        Error::new(Code::LogcatFailed, message).with("serial", serial)
    }

    fn why(&mut self) -> Option<Error> {
        let ending = self.running.finish();
        if ending == Ending::Exited(0) {
            return self.parser.has_rest().then(|| self.not_a_log());
        }
        let output = Output {
            ending,
            stdout: Vec::new(),
            stderr: std::mem::take(&mut self.running.stderr),
            stderr_bytes: 0,
        };
        if let Some(gone) = adb::gone(&output, &self.device) {
            return Some(gone);
        }
        let serial = self.device.serial.as_str();
        let said = String::from_utf8_lossy(&output.stderr);
        let said = said.trim();
        // This is all there is when adb loses the device.
        if ending == Ending::Exited(255) && said.is_empty() {
            return Some(broken_off(serial));
        }
        let error = adb::failure(ending, Code::LogcatFailed).with("serial", serial);
        Some(match said {
            "" => error,
            said => error.with("adbOutput", said),
        })
    }
}

fn broken_off(serial: &str) -> Error {
    let message = format!("The connection to {serial} broke off.");
    Error::new(Code::DeviceNotReady, message).with("serial", serial)
}
