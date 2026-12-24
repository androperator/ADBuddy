//! The `mirror` command.

use std::time::{Duration, Instant};

use adbuddy_core::adb::{Adb, Session};
use adbuddy_core::devices::{self, Kind};
use adbuddy_core::host::Host;
use adbuddy_core::mirror::{Ended, Scrcpy};
use adbuddy_core::{Code, Error, Result, screenshot};
use serde_json::{Value, json};

use crate::args::MirrorArgs;
use crate::{cancel_on_signal, choice, input, lease, reply};

/// For finding the device. Asking for its lease has a time limit of its own.
const PREPARING: Duration = Duration::from_secs(15);

pub fn run(args: &MirrorArgs) -> Result<Value> {
    let host = Host::from_process();
    let scrcpy = Scrcpy::locate(&host)?;
    let adb = Adb::locate(&choice(&args.sdk), &host)?;
    let cancel = cancel_on_signal()?;
    if input::can_close() {
        input::cancel_when_closed(cancel, || {});
    }
    let session = Session {
        deadline: Instant::now() + PREPARING,
        cancel,
    };

    let inherited = host
        .var("ANDROID_SERIAL")
        .map(|serial| serial.to_string_lossy().trim().to_owned());
    let serial = args.device.as_deref().or(inherited.as_deref());
    let mut device = screenshot::find_device(&adb, serial, session)?;
    if device.kind == Kind::DroidSim {
        return Err(Error::new(
            Code::UnsupportedDevice,
            "DroidSim has a window of its own already.",
        )
        .with("serial", device.serial));
    }
    devices::identify_one(&mut device, &adb, session)?;
    if !args.view_only {
        lease::allow_change(&args.lease, &device.serial, &adb, &host, cancel)?;
    }

    let ended = scrcpy.mirror(&adb, &device, args.view_only, cancel, |pid| {
        let device = json!({ "serial": device.serial, "kind": device.kind });
        reply::tell("started", json!({ "device": device, "pid": pid })).is_ok()
    })?;
    Ok(json!({
        "ended": match ended {
            Ended::Closed => "closed",
            Ended::Requested => "requested",
        },
    }))
}
