//! The `mirror` command.

use adbuddy_core::Result;
use adbuddy_core::mirror::Ended;
use serde_json::{Value, json};

use crate::args::MirrorArgs;
use crate::{reply, scrcpy};

pub fn run(args: &MirrorArgs) -> Result<Value> {
    let droidsim = "DroidSim has a window of its own already.";
    let prepared = scrcpy::prepare(&args.sdk, args.device.as_deref(), droidsim)?;
    if !args.view_only {
        prepared.allow_change(&args.lease)?;
    }

    let shown = prepared.device_data();
    let ended = prepared.scrcpy.mirror(
        &prepared.adb,
        &prepared.device,
        args.view_only,
        prepared.cancel,
        |pid| reply::tell("started", json!({ "device": shown, "pid": pid })).is_ok(),
    )?;
    Ok(json!({
        "ended": match ended {
            Ended::Closed => "closed",
            Ended::Requested => "requested",
        },
    }))
}
