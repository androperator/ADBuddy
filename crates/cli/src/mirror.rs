//! The `mirror` command.

use adbuddy_core::Result;
use adbuddy_core::host::Host;
use adbuddy_core::mirror::{Ended, Scrcpy};
use serde_json::{Value, json};

use crate::args::MirrorArgs;
use crate::{reply, target};

pub fn name(ended: Ended) -> &'static str {
    match ended {
        Ended::Closed => "closed",
        Ended::Requested => "requested",
    }
}

pub fn run(args: &MirrorArgs) -> Result<Value> {
    let droidsim = "DroidSim has a window of its own already.";
    let scrcpy = Scrcpy::locate(&Host::from_process())?;
    let prepared = target::prepare(&args.sdk, args.device.as_deref(), droidsim)?;
    if !args.view_only {
        prepared.allow_change(&args.lease)?;
    }

    let shown = prepared.device_data();
    let ended = scrcpy.mirror(
        &prepared.adb,
        &prepared.device,
        args.view_only,
        prepared.cancel,
        |pid| reply::tell("started", json!({ "device": shown, "pid": pid })).is_ok(),
    )?;
    Ok(json!({
        "ended": name(ended),
    }))
}
