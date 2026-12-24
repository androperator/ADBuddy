//! The `record` command.

use adbuddy_core::Result;
use adbuddy_core::recording::{self, Options, Recording};
use serde_json::{Value, json};

use crate::args::RecordArgs;
use crate::{reply, scrcpy};

pub fn run(args: &RecordArgs) -> Result<Value> {
    let droidsim = "DroidSim windows cannot be recorded.";
    let prepared = scrcpy::prepare(&args.sdk, args.device.as_deref(), droidsim)?;
    let (adb, device) = (&prepared.adb, &prepared.device);
    let longest_side = match args.scale {
        100 => None,
        percent => {
            let session = prepared.session();
            Some(recording::longest_side(adb, device, percent, session)?)
        }
    };
    // A plain recording changes nothing on the device.
    if args.show_taps || args.lease.lease.is_some() {
        prepared.allow_change(&args.lease)?;
    }

    let options = Options {
        megabits: args.bit_rate,
        longest_side,
        show_taps: args.show_taps,
        time_limit: args.time_limit,
    };
    let shown = prepared.device_data();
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
        (&prepared.scrcpy, adb, device),
        &options,
        &args.folder,
        prepared.session(),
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
