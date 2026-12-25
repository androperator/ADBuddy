//! Runs `adbuddy droidsim`.

use std::time::{Duration, Instant};

use adbuddy_core::Result;
use adbuddy_core::adb::{Choice, Session};
use adbuddy_core::droidsim::{DroidSim, Ended};
use adbuddy_core::host::Host;
use adbuddy_core::install;
use serde_json::{Value, json};

use crate::args::DroidSimCommand;
use crate::{cancel_on_signal, input, reply};

const LIMIT: Duration = Duration::from_secs(15);
/// Until the window opens. That reads the APK too.
const OPENING: Duration = Duration::from_secs(60);

pub fn run(command: &DroidSimCommand) -> Result<Value> {
    let host = Host::from_process();
    match command {
        DroidSimCommand::Profiles => {
            let profiles = DroidSim::locate(&host)?.profiles(session(LIMIT)?)?;
            Ok(json!({ "profiles": profiles }))
        }
        DroidSimCommand::Open { file, profile, sdk } => {
            let file = install::check_file(file)?;
            let droidsim = DroidSim::locate(&host)?;
            let choice = Choice {
                sdk: sdk.clone(),
                ..Choice::default()
            };
            let session = session(OPENING)?;
            let cancel = session.cancel;
            if input::can_close() {
                input::cancel_when_closed(cancel, || {});
            }
            let (window, problem) = droidsim.open(&file, profile, &choice, &host, session)?;
            let instance = window.instance.clone();
            let data = json!({
                "instance": instance, "serial": window.serial, "profile": profile,
            });
            // Whether anybody reads this or not, the window stays.
            if reply::tell("started", data).is_err() {
                cancel.request();
            }
            let warn = |error: &_| {
                if reply::tell_error("warning", error).is_err() {
                    cancel.request();
                }
            };
            if let Some(problem) = problem {
                warn(&problem);
            }
            let ended = match droidsim.wait(window, cancel, warn)? {
                Ended::Closed => "closed",
                Ended::Detached => "detached",
            };
            Ok(json!({ "instance": instance, "ended": ended }))
        }
        DroidSimCommand::Stop { instance } => {
            let was_open = DroidSim::locate(&host)?.stop(instance, session(LIMIT)?)?;
            Ok(json!({ "instance": instance, "wasOpen": was_open }))
        }
    }
}

fn session(limit: Duration) -> Result<Session<'static>> {
    Ok(Session {
        deadline: Instant::now() + limit,
        cancel: cancel_on_signal()?,
    })
}
