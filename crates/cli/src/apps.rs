//! Runs `adbuddy install`, `adbuddy app` and `adbuddy open-link`.

use std::time::Duration;

use adbuddy_core::adb::Session;
use adbuddy_core::apps::{self, Step};
use adbuddy_core::install;
use adbuddy_core::{Error, Result};
use serde_json::{Value, json};

use crate::args::{App, ChangeOptions, InstallArgs, OpenLinkArgs, Which};
use crate::choice;
use crate::target::{self, Prepared};

const DROIDSIM: &str = "DroidSim cannot do this through adb. It shows one app, which it is given.";
const INSTALL: Duration = Duration::from_secs(10 * 60);
const LOOK: Duration = Duration::from_secs(15);
const CHANGE: Duration = Duration::from_secs(30);
const UNINSTALL: Duration = Duration::from_secs(60);

/// Closing its input does not end it: cut off halfway, nobody would know what was done.
fn prepare(options: &ChangeOptions) -> Result<Prepared> {
    target::find(&options.sdk, options.device.as_deref(), DROIDSIM)
}

pub fn install(args: &InstallArgs) -> Result<Value> {
    let file = install::check_file(&args.file)?;
    let to = prepare(&args.target)?;
    let session = to.session_of(args.timeout.unwrap_or(INSTALL));
    let target = args.open.then(|| {
        let choice = choice(&args.target.sdk);
        install::target(&file, &to.adb, &choice, &to.host, session)
    });
    to.allow_change(&args.target.lease)?;
    install::install(&to.adb, &to.device, &file, session)?;
    // From here on it is a success, even if somebody cancels.
    let open = target.map(|target| {
        let opened = target.and_then(|target| {
            install::open(&to.adb, &to.device, &target, to.session_of(CHANGE))?;
            Ok(target)
        });
        match opened {
            Ok(it) => json!({ "opened": true, "package": it.package, "activity": it.activity }),
            Err(error) => not_opened(&error),
        }
    });
    Ok(json!({ "device": to.device_data(), "file": file.to_string_lossy(), "open": open }))
}

fn not_opened(error: &Error) -> Value {
    let said = error.details.get("adbOutput");
    // Nobody knows if it was cut off.
    let (opened, start) = match error.details.get("outcome") {
        Some(_) => (None, "Installed."),
        None => (Some(false), "Installed, but not opened."),
    };
    let message = format!("{start} {}", error.message);
    json!({ "opened": opened, "code": error.code, "message": message, "adbOutput": said })
}

pub fn open_link(args: &OpenLinkArgs) -> Result<Value> {
    let to = prepare(&args.target)?;
    to.allow_change(&args.target.lease)?;
    let package = args.package.as_deref();
    let session = to.session_of(CHANGE);
    apps::open_link(&to.adb, &to.device, &args.link, package, session)?;
    Ok(json!({ "device": to.device_data(), "uri": args.link, "package": package }))
}

pub fn run(command: &App) -> Result<Value> {
    let (which, target, steps): (_, _, &[Step]) = match command {
        App::Current { device, adb } => {
            let to = target::find(&adb.sdk, device.as_deref(), DROIDSIM)?;
            let session = to.session_of(adb.timeout.unwrap_or(LOOK));
            let package = apps::foreground(&to.adb, &to.device, session)?;
            return Ok(answer(&to, &package));
        }
        App::Uninstall { package, target } => {
            let to = prepare(target)?;
            to.allow_change(&target.lease)?;
            let session = to.session_of(UNINSTALL);
            apps::perform(&to.adb, &to.device, package, &[Step::Uninstall], session)?;
            return Ok(answer(&to, package));
        }
        App::Start(it) => (&it.which, &it.target, &[Step::Start]),
        App::Stop(it) => (&it.which, &it.target, &[Step::Stop]),
        App::Restart(it) => (&it.which, &it.target, &[Step::Stop, Step::Start]),
        App::Clear { app, restart } => {
            let steps: &[Step] = match restart {
                true => &[Step::Clear, Step::Start],
                false => &[Step::Clear],
            };
            (&app.which, &app.target, steps)
        }
    };
    let to = prepare(target)?;
    to.allow_change(&target.lease)?;
    let session = to.session_of(CHANGE);
    let package = named(which, &to, session)?;
    apps::perform(&to.adb, &to.device, &package, steps, session)?;
    Ok(answer(&to, &package))
}

fn named(which: &Which, to: &Prepared, session: Session) -> Result<String> {
    match &which.package {
        Some(package) => Ok(package.clone()),
        None => apps::foreground(&to.adb, &to.device, session),
    }
}

fn answer(to: &Prepared, package: &str) -> Value {
    json!({ "device": to.device_data(), "package": package })
}
