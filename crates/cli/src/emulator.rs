//! Runs `adbuddy emulator`: beside leases where there are any, and without them elsewhere.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::{Duration, Instant};

use adbuddy_core::adb::{Adb, Choice, Session};
use adbuddy_core::avd_files::NewAvd;
use adbuddy_core::catalog::{self, Tools};
use adbuddy_core::emulator::{self, Mode, Start, Which};
use adbuddy_core::host::Host;
use adbuddy_core::{Code, Error, Result, sdk};
use serde_json::{Value, json};

use crate::args::{CreateArgs, Emulator, StartArgs, StartMode, StopArgs, ToolOptions};
use crate::{cancel_on_signal, choice, lease};

const BOOT_LIMIT: Duration = Duration::from_secs(180);
const STOP_LIMIT: Duration = Duration::from_secs(60);
/// For making or deleting an AVD.
const CHANGE_LIMIT: Duration = Duration::from_secs(180);
const LIST_LIMIT: Duration = Duration::from_secs(120);
/// Images are more than a gigabyte.
const INSTALL_LIMIT: Duration = Duration::from_secs(30 * 60);

pub fn run(command: &Emulator) -> Result<Value> {
    match command {
        Emulator::Start(args) => check(args)?,
        Emulator::Images { installed, tools } => {
            return with_tools(tools, LIST_LIMIT, |tools, session| {
                let images = catalog::images(tools, *installed, session)?;
                Ok(json!({ "images": images }))
            });
        }
        Emulator::InstallImage {
            image,
            accept_licenses,
            tools,
        } => {
            return with_tools(tools, INSTALL_LIMIT, |tools, session| {
                let installed = catalog::install(tools, image, *accept_licenses, session)?;
                Ok(json!(installed))
            });
        }
        Emulator::Profiles { tools } => {
            return with_tools(tools, LIST_LIMIT, |tools, session| {
                Ok(json!({ "profiles": catalog::profiles(tools, session)? }))
            });
        }
        Emulator::Stop(_) | Emulator::Create(_) | Emulator::Delete { .. } => {}
    }
    #[cfg(target_os = "macos")]
    if lease::is_supported() {
        return beside_leases(command).map_err(explain);
    }
    without_leases(command).map_err(explain)
}

/// Adds what the emulator itself said, if it ended early.
fn explain(error: Error) -> Error {
    let log = error.details.get("log").and_then(Value::as_str);
    let has_exited = error.details.get("exited") == Some(&json!(true));
    let Some(log) = log.filter(|_| has_exited && error.code == Code::EmulatorStartFailed) else {
        return error;
    };
    let Ok(text) = end_of(Path::new(log)) else {
        return error;
    };
    // It says the first once Android is up, and the second when its window is closed.
    let was_up = ["Boot completed", "to shutdown gracefully"]
        .iter()
        .any(|words| text.contains(words));
    let skipped = text.chars().count().saturating_sub(4_000);
    let output: String = text.chars().skip(skipped).collect();
    error
        .with("wasUp", was_up)
        .with("emulatorOutput", output.trim())
}

fn end_of(log: &Path) -> io::Result<String> {
    let mut file = File::open(log)?;
    let length = file.metadata()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(16 * 1024)))?;
    let mut text = Vec::new();
    file.take(16 * 1024).read_to_end(&mut text)?;
    Ok(String::from_utf8_lossy(&text).into_owned())
}

fn with_tools(
    options: &ToolOptions,
    limit: Duration,
    work: impl FnOnce(&Tools, Session) -> Result<Value>,
) -> Result<Value> {
    let choice = Choice {
        sdk: options.sdk.clone(),
        ..Choice::default()
    };
    let session = Session {
        deadline: Instant::now() + options.timeout.unwrap_or(limit),
        cancel: cancel_on_signal()?,
    };
    let tools = Tools::locate(&choice, &Host::from_process());
    work(&tools, session)
}

fn new_avd(args: &CreateArgs) -> NewAvd {
    NewAvd {
        name: args.name.clone(),
        image: args.image.clone(),
        profile: args.profile.clone(),
        gigabytes: args.storage,
    }
}

/// What the arguments cannot say about each other by themselves.
fn check(args: &StartArgs) -> Result<()> {
    let is_fresh = matches!(args.mode, Some(StartMode::Cold | StartMode::Wipe));
    if args.reuse && is_fresh {
        let message = "--reuse takes the emulator as it is, so it only goes with --mode quick.";
        return Err(Error::new(Code::Usage, message));
    }
    Ok(())
}

fn mode(args: &StartArgs) -> Mode {
    match args.mode {
        None | Some(StartMode::Cold) => Mode::Cold,
        Some(StartMode::Quick) => Mode::Quick,
        Some(StartMode::Wipe) => Mode::Wipe,
    }
}

fn which(args: &StopArgs) -> Which {
    match (&args.name, &args.device) {
        (Some(name), _) => Which::Avd(name.clone()),
        (None, serial) => Which::Serial(serial.clone().unwrap_or_default()),
    }
}

#[cfg(target_os = "macos")]
fn beside_leases(command: &Emulator) -> Result<Value> {
    let options = match command {
        Emulator::Start(args) => &args.sdk,
        Emulator::Stop(args) => &args.sdk,
        Emulator::Create(args) => &args.sdk,
        Emulator::Delete { sdk, .. } => sdk,
        _ => unreachable!("the others need no leases"),
    };
    lease::with_engine(options, |engine| {
        Ok(match command {
            Emulator::Start(args) => {
                json!(engine.start_emulator(&adbuddy_lease::ordinary::Request {
                    avd: args.name.clone(),
                    mode: mode(args),
                    headless: args.headless,
                    reuse: args.reuse,
                    lease: args.lease.clone(),
                    developer_options: args.developer_options,
                    boot_limit: args.boot_timeout.unwrap_or(BOOT_LIMIT),
                })?)
            }
            Emulator::Stop(args) => json!(engine.stop_emulator(&which(args))?),
            Emulator::Create(args) => {
                let tools = Tools::locate(&choice(options), &Host::from_process());
                let session = Session {
                    deadline: Instant::now() + CHANGE_LIMIT,
                    cancel: cancel_on_signal()?,
                };
                let name = engine.create_avd(&args.name, args.replace, |home, name| {
                    let new = NewAvd {
                        name: name.into(),
                        ..new_avd(args)
                    };
                    adbuddy_core::avd_files::build(&tools, home, &new, session)
                })?;
                json!(emulator::created(&engine.world.avd_home(), &name)?)
            }
            Emulator::Delete { name, .. } => json!(engine.delete_avd(name)?),
            _ => unreachable!("the others need no leases"),
        })
    })
}

fn without_leases(command: &Emulator) -> Result<Value> {
    let host = Host::from_process();
    let cancel = cancel_on_signal()?;
    let session = |limit: Duration| Session {
        deadline: Instant::now() + limit,
        cancel,
    };
    match command {
        Emulator::Start(args) => {
            if args.lease.is_some() {
                return Err(lease::unsupported());
            }
            let choice = choice(&args.sdk);
            let adb = Adb::locate(&choice, &host)?;
            let request = Start {
                avd: args.name.clone(),
                mode: mode(args),
                headless: args.headless,
                reuse: args.reuse,
                developer_options: args.developer_options,
            };
            let session = session(args.boot_timeout.unwrap_or(BOOT_LIMIT));
            let program = || sdk::emulator(&choice, &host);
            emulator::start(&adb, program, &host, &request, session).map(|running| json!(running))
        }
        Emulator::Stop(args) => {
            let adb = Adb::locate(&choice(&args.sdk), &host)?;
            let stopped = emulator::stop(&adb, &host, &which(args), session(STOP_LIMIT))?;
            Ok(json!(stopped))
        }
        Emulator::Create(args) => {
            let choice = choice(&args.sdk);
            let tools = Tools::locate(&choice, &host);
            let adb = || Adb::locate(&choice, &host);
            let (new, session) = (new_avd(args), session(CHANGE_LIMIT));
            let avd = emulator::create(adb, &host, &tools, &new, args.replace, session)?;
            Ok(json!(avd))
        }
        Emulator::Delete { name, sdk } => {
            let adb = Adb::locate(&choice(sdk), &host)?;
            let deleted = emulator::delete(&adb, &host, name, session(CHANGE_LIMIT))?;
            Ok(json!(deleted))
        }
        _ => unreachable!("the others are done"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_the_emulator_said() {
        let folder = tempfile::tempdir().unwrap();
        let log = folder.path().join("log");
        let ended = |code, exited: bool| {
            let error = Error::new(code, "It ended.").with("exited", exited);
            explain(error.with("log", log.to_string_lossy()))
        };
        let early = || ended(Code::EmulatorStartFailed, true).details;
        assert!(!early().contains_key("wasUp"), "there is no log");

        std::fs::write(&log, "\nERROR | no such option\n").unwrap();
        assert_eq!(early()["wasUp"], false);
        assert_eq!(early()["emulatorOutput"], "ERROR | no such option");
        for (code, exited) in [
            (Code::EmulatorStartFailed, false),
            (Code::EmulatorBootTimeout, true),
        ] {
            assert!(!ended(code, exited).details.contains_key("wasUp"));
        }

        // As emulator 36 says it.
        for words in [
            "INFO         | Boot completed in 19411 ms",
            "WARNING      | Wait for emulator to shutdown gracefully",
        ] {
            std::fs::write(&log, words).unwrap();
            assert_eq!(early()["wasUp"], true, "{words}");
        }

        // Only the end counts, wherever it is cut.
        let mut text = b"Boot completed \xff".to_vec();
        text.extend("\u{e9}".repeat(20_000).bytes());
        std::fs::write(&log, text).unwrap();
        assert_eq!(early()["wasUp"], false);
        let output = early()["emulatorOutput"].as_str().unwrap().chars().count();
        assert_eq!(output, 4_000);
    }
}
