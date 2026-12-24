//! Stands in for `adb`, and lets a command through only for a device that the caller leased.
//!
//! It writes nothing and catches no signals, so it can be killed at any moment.

mod verbs;

use std::ffi::OsString;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

use adbuddy_core::adb::{Adb, Choice, Session};
use adbuddy_core::host::Host;
use adbuddy_core::process::{Cancel, Stopped};
use adbuddy_core::{Code, Error, wire};
use adbuddy_lease::engine::{Engine, Permit};
use adbuddy_lease::host::{Lookup, Process, listeners, look_up};
use adbuddy_lease::world::World;
use adbuddy_lease::{Mac, endpoint};
use serde_json::{Value, json};
use verbs::{Call, Rule};

use crate::{hints, lease, signals};

/// Set to the guard's own process ID, which the program it becomes keeps.
const GUARD_PID: &str = "ADBUDDY_GUARD_PID";
/// The second is what the older tool calls it.
const LEASE: [&str; 2] = ["ADBUDDY_LEASE", "EMULATOR_LEASE"];
const ANSWER: Duration = Duration::from_secs(10);

/// Whether this was started under the name `adb`.
pub fn is_called() -> bool {
    let name = std::env::args_os().next();
    name.is_some_and(|name| Path::new(&name).file_name().is_some_and(|it| it == "adb"))
}

struct Refused {
    message: String,
    hint: Option<String>,
}

impl Refused {
    fn new(message: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            hint: Some(hint.into()),
        }
    }
}

impl<E: Into<Error>> From<E> for Refused {
    fn from(error: E) -> Self {
        let error = error.into();
        let code = json!(error.code);
        Self {
            message: format!("{} ({})", error.message, code.as_str().unwrap_or_default()),
            hint: hints::for_error(&error),
        }
    }
}

/// Becomes the real `adb`, or says on stderr why not.
pub fn run() -> ExitCode {
    signals::notice_finished_children();
    let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
    match guard(&Host::from_process(), &arguments) {
        Ok(done) => done,
        Err(refused) => {
            eprintln!("adb: refused by adbuddy: {}", refused.message);
            if let Some(hint) = refused.hint {
                eprintln!("hint: {hint}");
            }
            ExitCode::FAILURE
        }
    }
}

fn guard(host: &Host, arguments: &[OsString]) -> Result<ExitCode, Refused> {
    let call = verbs::parse(arguments).map_err(|why| Refused::new(why.message(), why.hint()))?;
    if !lease::is_supported() {
        return Err(lease::unsupported().into());
    }
    let own_pid = std::process::id().to_string();
    if host.vars.get(GUARD_PID).is_some_and(|pid| *pid == *own_pid) {
        return Err(Refused::new(
            "The adb that it found leads back to adbuddy.",
            "Set ADB_PATH to the adb in an Android SDK's platform-tools folder.",
        ));
    }
    let adb = Adb::locate(&Choice::default(), host)?;
    if call.rule == Rule::Local {
        return Err(become_adb(&adb, &[], &call));
    }
    let port = endpoint::resolve(host).map_err(Error::from)?;
    // Whatever else the environment says, this is the server that was checked.
    let port_option = ["-P".to_owned(), port.to_string()];
    if call.rule == Rule::Server {
        check_version(&adb, port, server(port)?.as_ref())?;
        return Err(become_adb(&adb, &port_option, &call));
    }

    let lease = named_lease(host)?;
    let store = lease::store(host)?;
    let world = Mac::new(Ok(adb.clone()), Err(no_emulator()), host).map_err(Error::from)?;
    let engine = Engine {
        world: &world,
        store,
        cancel: None,
    };
    let device = call.device.as_ref().or_else(|| host.var("ANDROID_SERIAL"));
    let device = device.map(|device| device.to_string_lossy());
    loop {
        world.prepare(None).map_err(Error::from)?;
        let before = known_server(port)?;
        check_version(&adb, port, Some(&before))?;
        let permit = match engine.permit(&lease, device.as_deref()) {
            Ok(permit) => permit,
            // This is what the caller waits for. It ends with the lease at the latest.
            Err(error) if call.rule == Rule::Wait && error.code() == Code::PhoneNotConnected => {
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
            Err(error) => return Err(Error::from(error).into()),
        };
        // A new server gives out the same numbers again.
        if known_server(port)?.identity != before.identity {
            return Err(Refused::new(
                "The adb server was restarted meanwhile.",
                "Nothing was done. Run the command again.",
            ));
        }
        if call.rule == Rule::Wait {
            return Ok(ExitCode::SUCCESS);
        }
        check_kind(call.rule, &permit)?;
        let [option, port] = port_option;
        let target = [option, port, "-t".into(), permit.transport.to_string()];
        return Err(become_adb(&adb, &target, &call));
    }
}

fn no_emulator() -> Error {
    Error::new(Code::AndroidSdkToolMissing, "The guard starts no emulator.")
}

fn check_kind(rule: Rule, permit: &Permit) -> Result<(), Refused> {
    if rule == Rule::PhoneOnly && !permit.is_phone {
        return Err(Refused::new(
            "A restart from within ends an emulator's lease.",
            "Run `adbuddy lease restart --lease ID` instead.",
        ));
    }
    Ok(())
}

fn named_lease(host: &Host) -> Result<String, Refused> {
    let [ours, older] = LEASE.map(|name| host.var(name).map(|it| it.to_string_lossy()));
    if let (Some(ours), Some(older)) = (&ours, &older)
        && ours != older
    {
        return Err(Refused::new(
            "ADBUDDY_LEASE and EMULATOR_LEASE name different leases.",
            "Set only ADBUDDY_LEASE.",
        ));
    }
    let lease = ours.or(older).ok_or_else(|| {
        Refused::new(
            "This needs a device that you have leased, and no lease is named.",
            "Run `adbuddy lease acquire --purpose P`, then set ADBUDDY_LEASE to its lease ID for \
             each adb command.",
        )
    })?;
    Ok(lease.into_owned())
}

/// The process that serves `port`, if this account can see one.
fn server(port: u16) -> Result<Option<Process>, Refused> {
    let give_up = Instant::now() + Duration::from_secs(2);
    loop {
        match listeners(port).map_err(Error::from)?.as_slice() {
            [] => return Ok(None),
            [pid] => {
                return Ok(match look_up(*pid) {
                    Lookup::Running(process) => Some(process),
                    Lookup::Gone | Lookup::Hidden => None,
                });
            }
            // While a program starts another, both have its sockets for a moment.
            _ if Instant::now() < give_up => std::thread::sleep(Duration::from_millis(10)),
            _ => return Err(unknown_server(port)),
        }
    }
}

fn known_server(port: u16) -> Result<Process, Refused> {
    server(port)?.ok_or_else(|| unknown_server(port))
}

fn unknown_server(port: u16) -> Refused {
    Refused::new(
        format!("Cannot tell which adb server answers on port {port}."),
        "Run the command again. If it happens again, tell the user: the server may run as another \
         user, or have been started with `adb -a`.",
    )
}

/// `adb` ends a server of another version and starts its own, which would interrupt
/// everyone's devices.
fn check_version(adb: &Adb, port: u16, server: Option<&Process>) -> Result<(), Refused> {
    if server.is_some_and(|server| is_running(&adb.path, server)) {
        return Ok(());
    }
    let running = match wire::server_version(port, Instant::now() + ANSWER, None) {
        Ok(version) => version,
        // None runs, so there is nothing to end.
        Err(Stopped::Failed(_)) if server.is_none() => return Ok(()),
        Err(_) => return Err(unknown_server(port)),
    };
    let cancel = Cancel::new().map_err(|error| Error::new(Code::AdbFailed, error.to_string()))?;
    let session = Session {
        deadline: Instant::now() + ANSWER,
        cancel: &cancel,
    };
    let text = adb.text(&["version"], session)?;
    let own = text
        .lines()
        .find_map(|line| line.strip_prefix("Android Debug Bridge version "))
        .and_then(|version| version.trim().rsplit('.').next()?.parse::<u32>().ok());
    if own == Some(running) {
        return Ok(());
    }
    let own = own.map_or("an unknown version".into(), |own| format!("version {own}"));
    Err(Refused::new(
        format!(
            "{} has {own} and the running adb server version {running}. It would restart the \
             server, which interrupts everyone's devices.",
            adb.path.display()
        ),
        "Set ADB_PATH to the adb that started the server, or ask the user.",
    ))
}

/// Whether the server runs this very program, as it is now.
fn is_running(adb: &Path, server: &Process) -> bool {
    let Some(path) = server
        .path
        .as_ref()
        .and_then(|path| path.canonicalize().ok())
    else {
        return false;
    };
    let started = i64::try_from(server.identity.start_sec).unwrap_or(0);
    // Unpacking keeps an old modification time, but not this one.
    adb.canonicalize().is_ok_and(|adb| adb == path)
        && path.metadata().is_ok_and(|file| file.ctime() < started)
}

/// Returns only if that failed.
fn become_adb(adb: &Adb, target: &[String], call: &Call) -> Refused {
    let error = Command::new(&adb.path)
        .args(target)
        .args(&call.command)
        // The device is named already.
        .env_remove("ANDROID_SERIAL")
        .env(GUARD_PID, std::process::id().to_string())
        .exec();
    Error::new(Code::AdbFailed, format!("Could not run adb: {error}"))
        .with("adb", adb.path.to_string_lossy())
        .into()
}

/// Makes the folder to put first on the PATH, beside the program.
pub fn path() -> adbuddy_core::Result<Value> {
    if !lease::is_supported() {
        return Err(lease::unsupported());
    }
    let host = Host::from_process();
    let folder = folder(&host)?;
    let link = folder.join("adb");
    let failed = |message: String| {
        Error::new(Code::OutputFailed, message).with("path", folder.to_string_lossy())
    };
    let made = std::fs::create_dir_all(&folder).and_then(|()| {
        if host.is_own_program(&link) {
            return Ok(());
        }
        let program = own_program(&host).unwrap_or_default();
        let name = Path::new(program.file_name().unwrap_or_default());
        std::os::unix::fs::symlink(Path::new("..").join(name), &link)
    });
    // Another run may have been faster.
    if !host.is_own_program(&link) {
        return Err(failed(match made {
            Err(error) => format!("Could not make {}: {error}", link.display()),
            Ok(()) => format!("{} does not lead to adbuddy.", link.display()),
        }));
    }
    Ok(json!({ "folder": folder.to_string_lossy() }))
}

/// What `adb` means in the shell that runs this.
pub fn status() -> adbuddy_core::Result<Value> {
    if !lease::is_supported() {
        return Err(lease::unsupported());
    }
    let host = Host::from_process();
    let search = host.var("PATH").map(std::env::split_paths);
    let first = search
        .into_iter()
        .flatten()
        .map(|folder| folder.join("adb"))
        .find(|path| adbuddy_core::adb::is_program(path));
    let is_active = first.as_ref().is_some_and(|path| host.is_own_program(path));
    let folder = folder(&host)?;
    Ok(json!({
        "active": is_active,
        "adb": first.map(|path| path.to_string_lossy().into_owned()),
        "folder": folder.join("adb").exists().then(|| folder.to_string_lossy().into_owned()),
        "real": Adb::locate(&Choice::default(), &host).ok(),
    }))
}

fn own_program(host: &Host) -> Option<PathBuf> {
    host.own_program.as_ref()?.canonicalize().ok()
}

fn folder(host: &Host) -> adbuddy_core::Result<PathBuf> {
    let program = own_program(host);
    let folder = program.as_deref().and_then(Path::parent);
    folder
        .map(|folder| folder.join("guard"))
        .ok_or_else(|| Error::new(Code::OutputFailed, "Could not find adbuddy's own folder."))
}
