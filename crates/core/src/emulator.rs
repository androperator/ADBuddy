//! Starting and stopping emulators on computers without leases.
//!
//! Nothing keeps two of these from getting in each other's way. The lease crate does the
//! same with its lock, where there are leases.

use std::fs::File;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::adb::{Adb, Session};
use crate::avd_files::{self, Deleted, NewAvd};
use crate::avds::{self, Avd, AvdList};
use crate::catalog::Tools;
use crate::devices::{self, Device, Kind};
use crate::host::Host;
use crate::process::spawn_lock;
use crate::{Code, Error, Result};

const POLL: Duration = Duration::from_secs(1);
/// For one question while waiting. The next one may get an answer.
const QUESTION: Duration = Duration::from_secs(10);
/// For changing the settings, even if Android took almost all of the time to start.
const SETUP: Duration = Duration::from_secs(30);
const STOP_WAIT: Duration = Duration::from_secs(30);

/// Turns on Developer Options and USB debugging.
pub const DEVELOPER_OPTIONS: &str = "settings put global development_settings_enabled 1 && \
                                     settings put global adb_enabled 1";

/// How Android begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// As after a power cut, with the data kept.
    Cold,
    /// Where the emulator last stopped, if it saved that.
    Quick,
    /// As new.
    Wipe,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Cold => "cold",
            Self::Quick => "quick",
            Self::Wipe => "wipe",
        }
    }

    /// What the emulator is started with. Headless is without a window or sound.
    pub fn options(self, headless: bool) -> Vec<String> {
        let mut options = match self {
            Self::Cold => vec!["-no-snapshot-load"],
            Self::Quick => vec![],
            Self::Wipe => vec!["-wipe-data"],
        };
        // The crash reporter asks questions that nobody sees, and outlives the emulator.
        options.extend(["-no-boot-anim", "-crash-report-mode", "disabled"]);
        if headless {
            options.extend(["-no-window", "-no-audio"]);
        }
        options.into_iter().map(str::to_owned).collect()
    }
}

#[derive(Clone, Debug)]
pub struct Start {
    pub avd: String,
    pub mode: Mode,
    pub headless: bool,
    /// Be content with an emulator that runs already.
    pub reuse: bool,
    pub developer_options: bool,
}

/// An emulator with Android up.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Running {
    pub avd: String,
    pub serial: String,
    /// Whether it was this call that started it.
    pub started: bool,
    /// Where the emulator writes its output, if this call started it.
    pub log: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Which {
    Avd(String),
    Serial(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Stopped {
    pub avd: String,
    pub serial: String,
    pub stopped: bool,
}

/// Starts an AVD with the program at `emulator`, and returns once Android on it is up.
pub fn start(
    adb: &Adb,
    emulator: impl FnOnce() -> Result<PathBuf>,
    host: &Host,
    request: &Start,
    session: Session,
) -> Result<Running> {
    let list = avds::list(host)?;
    let avd = find(&list, &request.avd)?;
    if let Some(problem) = avd.problem {
        return Err(Error::new(
            Code::EmulatorNotFound,
            format!("The files of {} are not all there.", avd.name),
        )
        .with("avd", avd.name.clone())
        .with("problem", serde_json::to_value(problem).unwrap_or_default()));
    }
    let running = serial_of(&devices::list_identified(adb, session)?, avd);
    let mut wait = Wait {
        adb,
        avd,
        session,
        child: None,
        log: None,
    };
    let serial = match running {
        Some(serial) if !request.reuse => {
            return Err(Error::new(
                Code::EmulatorAlreadyRunning,
                format!("{} is running already.", avd.name),
            )
            .with("avd", avd.name.clone())
            .with("serial", serial));
        }
        Some(serial) => Some(serial),
        None => {
            let (child, log) = launch(&emulator()?, &list, avd, request)?;
            wait.child = Some(child);
            wait.log = Some(log);
            None
        }
    };
    let serial = wait.until_up(serial)?;

    let running = Running {
        avd: avd.name.clone(),
        serial,
        started: wait.child.is_some(),
        log: wait.log,
    };
    if request.developer_options {
        let args = ["-s", &running.serial, "shell", DEVELOPER_OPTIONS];
        let session = Session {
            deadline: Instant::now() + SETUP,
            ..session
        };
        adb.text(&args, session).map_err(|error| {
            let said = error.details.get("adbOutput").and_then(|it| it.as_str());
            let mut failed = setup_failed(&running, said.unwrap_or(&error.message));
            if error.code == Code::Canceled {
                failed.code = error.code;
            }
            failed
        })?;
    }
    Ok(running)
}

/// The emulator is up, but not as the caller asked.
pub fn setup_failed(running: &Running, problem: &str) -> Error {
    let error = Error::new(
        Code::EmulatorSetupFailed,
        format!(
            "{} runs, but Developer Options could not be turned on: {problem}",
            running.avd
        ),
    )
    .with("avd", running.avd.clone())
    .with("serial", running.serial.clone())
    .with("started", running.started);
    match &running.log {
        Some(log) => error.with("log", log.clone()),
        None => error,
    }
}

/// Stops an emulator that runs one of this computer's AVDs.
pub fn stop(adb: &Adb, host: &Host, which: &Which, session: Session) -> Result<Stopped> {
    let list = avds::list(host)?;
    let listed = devices::list_identified(adb, session)?;
    let not_running = |what: &str| {
        let message = format!("{what} is not a running emulator.");
        Error::new(Code::EmulatorNotRunning, message)
    };
    let (avd, serial) = match which {
        Which::Avd(name) => {
            let avd = find(&list, name)?;
            let serial = serial_of(&listed, avd).ok_or_else(|| {
                let unknown = listed.iter().find(|device| {
                    device.kind == Kind::Emulator && device.identity_error.is_some()
                });
                let error = unknown.map_or_else(
                    || not_running(&avd.name),
                    |device| {
                        let message = format!(
                            "Cannot tell whether {} runs: {} does not say which AVD it is.",
                            avd.name, device.serial
                        );
                        Error::new(Code::EmulatorNotRunning, message).with("retryable", true)
                    },
                );
                error.with("avd", avd.name.clone())
            })?;
            (avd, serial)
        }
        Which::Serial(serial) => {
            let device = listed.iter().find(|device| device.serial == *serial);
            let device = device
                .filter(|device| device.kind != Kind::Physical)
                .ok_or_else(|| not_running(serial).with("serial", serial.clone()))?;
            let avd = list.avds.iter().find(|avd| runs(device, avd));
            let avd = avd.ok_or_else(|| {
                let message = match &device.identity_error {
                    Some(problem) => format!("Cannot tell which AVD {serial} runs: {problem}"),
                    None => format!("{serial} does not run an AVD of this computer."),
                };
                Error::new(Code::EmulatorUnknownAvd, message).with("serial", serial.clone())
            })?;
            (avd, serial.clone())
        }
    };

    let failed = |message: String| {
        Error::new(Code::EmulatorStopFailed, message)
            .with("avd", avd.name.clone())
            .with("serial", serial.clone())
    };
    // The last moment at which nothing has happened yet.
    if session.cancel.is_requested() {
        return Err(Error::new(Code::Canceled, "Canceled."));
    }
    let given_up = || {
        let message = format!(
            "Canceled, but {} was told to stop. It may still be running.",
            avd.name
        );
        failed(message)
    };
    adb.text(&["-s", &serial, "emu", "kill"], session)
        .map_err(|error| match error.code {
            Code::Canceled => given_up(),
            _ => failed(format!("Could not stop {}: {}", avd.name, error.message)),
        })?;
    let end = session.deadline.min(Instant::now() + STOP_WAIT);
    loop {
        match devices::list(adb, session) {
            Ok(listed) if !listed.iter().any(|device| device.serial == serial) => break,
            Err(error) if error.code == Code::Canceled => return Err(given_up()),
            // Not knowing is no proof that it went.
            Ok(_) | Err(_) => {}
        }
        if Instant::now() >= end {
            let message = format!("{} was told to stop, but is still there.", avd.name);
            return Err(failed(message));
        }
        pause(session).map_err(|_| given_up())?;
    }
    Ok(Stopped {
        avd: avd.name.clone(),
        serial,
        stopped: true,
    })
}

/// Makes an AVD. Its files are only touched if no emulator uses them.
pub fn create(
    adb: impl FnOnce() -> Result<Adb>,
    host: &Host,
    tools: &Tools,
    new: &NewAvd,
    replace: bool,
    session: Session,
) -> Result<Avd> {
    let (home, _) = avds::home(host)?;
    let mut new = new.clone();
    let old = avds::spelled(&home, &new.name)?;
    let has_folder = |name: &str| {
        let folder = home.join(format!("{name}.avd"));
        folder.symlink_metadata().is_ok()
    };
    if !replace && (old.is_some() || has_folder(&new.name)) {
        return Err(already_exists(&new.name));
    }
    new.name = old.unwrap_or(new.name);
    let built = avd_files::build(tools, &home, &new, session)?;
    if replace {
        check_unused(&adb()?, &home, &new.name, session)?;
    } else if avds::spelled(&home, &new.name)?.is_some() || has_folder(&new.name) {
        return Err(already_exists(&new.name));
    }
    refuse_if_canceled(session)?;
    drop(avd_files::swap(&home, &new.name, Some(&built))?);
    created(&home, &new.name)
}

/// What was just made.
pub fn created(home: &Path, name: &str) -> Result<Avd> {
    let mut avds = avds::list_in(home)?.into_iter();
    let avd = avds.find(|avd| avd.name == name && avd.problem.is_none());
    avd.ok_or_else(|| {
        let message = format!("{name} was made, but cannot be read.");
        Error::new(Code::AndroidAvdCreateFailed, message)
            .with("avd", name)
            .with("made", true)
    })
}

pub fn already_exists(name: &str) -> Error {
    let message = format!("There is an AVD named {name}, or files of one.");
    Error::new(Code::AndroidAvdAlreadyExists, message).with("avd", name)
}

/// Deletes an AVD that no emulator runs, or what is left of one.
pub fn delete(adb: &Adb, host: &Host, name: &str, session: Session) -> Result<Deleted> {
    let (home, _) = avds::home(host)?;
    let avd = avds::spelled(&home, name)?.ok_or_else(|| {
        let message = format!("This computer has no AVD named {name}.");
        Error::new(Code::EmulatorNotFound, message)
            .with("avd", name)
            .with("avdHome", home.to_string_lossy())
    })?;
    check_unused(adb, &home, &avd, session)?;
    refuse_if_canceled(session)?;
    drop(avd_files::swap(&home, &avd, None)?);
    Ok(Deleted { avd, deleted: true })
}

/// For the last moment at which nothing has changed.
fn refuse_if_canceled(session: Session) -> Result<()> {
    if session.cancel.is_requested() {
        return Err(Error::new(Code::Canceled, "Canceled."));
    }
    Ok(())
}

fn check_unused(adb: &Adb, home: &Path, name: &str, session: Session) -> Result<()> {
    let avds = avds::list_in(home)?;
    let path = avds
        .iter()
        .find(|avd| avd.name == name)
        .map(|avd| &avd.path);
    // An emulator can run from here although the `.ini` file that led here is gone.
    let usual = home.join(format!("{name}.avd")).canonicalize().ok();
    let usual = usual.filter(|folder| avds.iter().all(|avd| avd.path != *folder));
    for device in devices::list_identified(adb, session)? {
        if device.kind != Kind::Emulator {
            continue;
        }
        let Some(running) = &device.avd else {
            // It could be this one.
            let problem = device.identity_error.unwrap_or_default();
            let message = format!("Cannot tell which AVD {} runs: {problem}", device.serial);
            return Err(Error::new(Code::EmulatorUnknownAvd, message)
                .with("avd", name)
                .with("retryable", true)
                .with("serial", device.serial));
        };
        let serves = Some(&running.path);
        if serves == path || serves == usual.as_ref() || running.name == name {
            let message = format!("{name} is running.");
            return Err(Error::new(Code::EmulatorAlreadyRunning, message)
                .with("avd", name)
                .with("serial", device.serial));
        }
    }
    Ok(())
}

fn find<'a>(list: &'a AvdList, name: &str) -> Result<&'a Avd> {
    let exact = list.avds.iter().find(|avd| avd.name == name);
    exact.ok_or_else(|| {
        Error::new(
            Code::EmulatorNotFound,
            format!("This computer has no AVD named {name}."),
        )
        .with("avd", name)
        .with("avdHome", list.avd_home.path.to_string_lossy())
    })
}

fn runs(device: &Device, avd: &Avd) -> bool {
    let running = device.avd.as_ref();
    running.is_some_and(|running| running.path == avd.path)
}

fn serial_of(listed: &[Device], avd: &Avd) -> Option<String> {
    let device = listed.iter().find(|device| runs(device, avd));
    device.map(|device| device.serial.clone())
}

fn pause(session: Session) -> Result<()> {
    let end = Instant::now() + POLL;
    while Instant::now() < end {
        if session.cancel.is_requested() {
            return Err(Error::new(Code::Canceled, "Canceled."));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// Starts the emulator so that it outlives this process and its terminal.
fn launch(emulator: &Path, list: &AvdList, avd: &Avd, request: &Start) -> Result<(Child, String)> {
    let (log, output) = create_log()
        .map_err(|error| start_failed(avd, format!("Could not create its log: {error}")))?;
    let run = |output: File| -> io::Result<Child> {
        let mut command = Command::new(emulator);
        command
            .args(["-avd", &avd.name])
            .args(request.mode.options(request.headless))
            // It has to find the same AVD as this did.
            .env("ANDROID_AVD_HOME", &list.avd_home.path)
            .stdin(Stdio::null())
            .stdout(output.try_clone()?)
            .stderr(output);
        // SAFETY: both calls may be made between fork and exec, and take no pointers.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 {
                    return Err(io::Error::last_os_error());
                }
                for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGCHLD] {
                    libc::signal(signal, libc::SIG_DFL);
                }
                Ok(())
            });
        }
        let _starting = spawn_lock();
        command.spawn()
    };
    let child = run(output).map_err(|error| {
        let _ = std::fs::remove_file(&log);
        let message = format!("Could not run {}: {error}", emulator.display());
        start_failed(avd, message)
    })?;
    Ok((child, log.to_string_lossy().into_owned()))
}

/// A new file that only this account can read.
fn create_log() -> io::Result<(PathBuf, File)> {
    use std::os::unix::fs::OpenOptionsExt;
    let folder = std::env::temp_dir();
    for number in 0.. {
        let name = format!("adbuddy-emulator-{}-{number}.log", std::process::id());
        let path = folder.join(name);
        let mut options = File::options();
        match options
            .append(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            file => return file.map(|file| (path, file)),
        }
    }
    unreachable!("there are more numbers than files")
}

fn start_failed(avd: &Avd, message: String) -> Error {
    Error::new(Code::EmulatorStartFailed, message).with("avd", avd.name.clone())
}

struct Wait<'a> {
    adb: &'a Adb,
    avd: &'a Avd,
    session: Session<'a>,
    /// The emulator, if this started it.
    child: Option<Child>,
    log: Option<String>,
}

impl Wait<'_> {
    /// Returns the serial once Android is up.
    fn until_up(&mut self, mut serial: Option<String>) -> Result<String> {
        loop {
            // Looked at first, so that what adb lists afterwards cannot be a leftover of it.
            let status = match &mut self.child {
                Some(child) => child.try_wait().ok().flatten(),
                None => None,
            };
            if let Some(status) = status {
                let name = &self.avd.name;
                let message = format!("The emulator for {name} ended with {status}.");
                let error = start_failed(self.avd, message).with("exited", true);
                return Err(self.about(error, serial));
            }
            if serial.is_none() {
                let listed = devices::list_identified(self.adb, self.question());
                serial = listed.ok().and_then(|listed| serial_of(&listed, self.avd));
            }
            if let Some(serial) = &serial {
                let args = ["-s", serial, "shell", "getprop sys.boot_completed"];
                let reply = self.adb.text(&args, self.question());
                if reply.is_ok_and(|reply| reply.trim() == "1") {
                    return Ok(serial.clone());
                }
            }
            if self.session.cancel.is_requested() {
                if self.child.is_none() {
                    return Err(Error::new(Code::Canceled, "Canceled."));
                }
                let message = format!(
                    "Canceled, but the emulator for {} is still starting.",
                    self.avd.name
                );
                return Err(self.about(Error::new(Code::Canceled, message), serial));
            }
            if Instant::now() >= self.session.deadline {
                let message = format!("Android on {} was not up in time.", self.avd.name);
                return Err(self.about(Error::new(Code::EmulatorBootTimeout, message), serial));
            }
            // A request to cancel is dealt with above, where there is more to say.
            let _ = pause(self.session);
        }
    }

    fn question(&self) -> Session<'_> {
        Session {
            deadline: self.session.deadline.min(Instant::now() + QUESTION),
            cancel: self.session.cancel,
        }
    }

    /// The caller has an emulator to deal with.
    fn about(&self, mut error: Error, serial: Option<String>) -> Error {
        error = error.with("avd", self.avd.name.clone());
        if let Some(serial) = serial {
            error = error.with("serial", serial);
        }
        match &self.log {
            Some(log) => error.with("log", log.clone()),
            None => error,
        }
    }
}
