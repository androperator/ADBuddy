//! Runs `adbuddy emulator`: beside leases where there are any, and without them elsewhere.

use std::time::{Duration, Instant};

use adbuddy_core::adb::{Adb, Session};
use adbuddy_core::emulator::{self, Mode, Start, Which};
use adbuddy_core::host::Host;
use adbuddy_core::{Code, Error, Result, sdk};
use serde_json::{Value, json};

use crate::args::{Emulator, StartArgs, StartMode, StopArgs};
use crate::{cancel_on_signal, choice, lease};

const BOOT_LIMIT: Duration = Duration::from_secs(180);
const STOP_LIMIT: Duration = Duration::from_secs(60);

pub fn run(command: &Emulator) -> Result<Value> {
    if let Emulator::Start(args) = command {
        check(args)?;
    }
    #[cfg(target_os = "macos")]
    if lease::is_supported() {
        return beside_leases(command);
    }
    without_leases(command)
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
    }
}
