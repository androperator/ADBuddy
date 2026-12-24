//! The `record` command.

use std::time::{Duration, Instant};

use adbuddy_core::adb::{Adb, Session};
use adbuddy_core::devices::{self, Kind};
use adbuddy_core::host::Host;
use adbuddy_core::mirror::Scrcpy;
use adbuddy_core::recording::{self, Options, Recording};
use adbuddy_core::{Code, Error, Result, screenshot};
use serde_json::{Value, json};

use crate::args::RecordArgs;
use crate::{cancel_on_signal, choice, input, lease, reply};

/// For finding the device. Asking for its lease has a time limit of its own.
const PREPARING: Duration = Duration::from_secs(15);

pub fn run(args: &RecordArgs) -> Result<Value> {
    let host = Host::from_process();
    let scrcpy = Scrcpy::locate(&host)?;
    let adb = Adb::locate(&choice(&args.sdk), &host)?;
    let cancel = cancel_on_signal()?;
    if input::can_close() {
        input::cancel_when_closed(cancel, || {});
    }
    let within = |time| Session {
        deadline: Instant::now() + time,
        cancel,
    };
    let preparing = within(PREPARING);

    let inherited = host
        .var("ANDROID_SERIAL")
        .map(|serial| serial.to_string_lossy().trim().to_owned());
    let serial = args.device.as_deref().or(inherited.as_deref());
    let mut device = screenshot::find_device(&adb, serial, preparing)?;
    if device.kind == Kind::DroidSim {
        return Err(Error::new(
            Code::UnsupportedDevice,
            "DroidSim windows cannot be recorded.",
        )
        .with("serial", device.serial));
    }
    devices::identify_one(&mut device, &adb, preparing)?;
    let longest_side = match args.scale {
        100 => None,
        percent => Some(recording::longest_side(&adb, &device, percent, preparing)?),
    };
    // A plain recording changes nothing on the device.
    if args.show_taps || args.lease.lease.is_some() {
        lease::allow_change(&args.lease, &device.serial, &adb, &host, cancel)?;
    }

    let options = Options {
        megabits: args.bit_rate,
        longest_side,
        show_taps: args.show_taps,
        time_limit: args.time_limit,
    };
    let shown = json!({ "serial": device.serial, "kind": device.kind });
    let ready = || {
        let data = json!({ "device": shown, "timeLimitSeconds": args.time_limit.as_secs() });
        // Even if nobody reads it, the recording is saved. The last line then fails too.
        let _ = reply::tell("ready", data);
    };
    let Recording {
        ended,
        clips,
        warnings,
    } = recording::record(
        (&scrcpy, &adb, &device),
        &options,
        &args.folder,
        within(PREPARING),
        ready,
    )?;
    let clips: Vec<_> = clips.iter().map(|clip| clip.to_string_lossy()).collect();
    let _ = reply::tell("stopped", json!({ "ended": ended, "clips": clips }));
    let clips: Vec<_> = clips
        .iter()
        .map(|clip| json!({ "output": clip, "original": null, "frame": null }))
        .collect();
    Ok(json!({ "device": shown, "ended": ended, "clips": clips, "warnings": warnings }))
}
