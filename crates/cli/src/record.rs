//! The `record` command.

use adbuddy_core::Result;
use adbuddy_core::host::Host;
use adbuddy_core::media::Helper;
use adbuddy_core::mirror::Scrcpy;
use adbuddy_core::recording::{self, Clip, Framing, Options, Recording};
use serde_json::{Value, json};

use crate::args::RecordArgs;
use crate::{cancel_on_signal, reply, screenshot, target};

pub fn run(args: &RecordArgs) -> Result<Value> {
    let helper = args
        .frame
        .then(|| Helper::locate(&Host::from_process()))
        .transpose()?;
    let droidsim = "DroidSim windows cannot be recorded.";
    let scrcpy = Scrcpy::locate(&Host::from_process())?;
    let prepared = target::prepare(&args.sdk, args.device.as_deref(), droidsim)?;
    let (adb, device) = (&prepared.adb, &prepared.device);
    let longest_side = match args.scale {
        100 => None,
        percent => {
            let session = prepared.session();
            Some(recording::longest_side(adb, device, percent, session)?)
        }
    };
    let label = args
        .label
        .then(|| screenshot::label(adb, device, prepared.session()))
        .transpose()?;
    let framing = helper.map(|helper| Framing {
        helper,
        frame: screenshot::frame_for(device, adb),
        label,
    });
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
        mut warnings,
    } = recording::record(
        (&scrcpy, adb, device),
        &options,
        &args.folder,
        prepared.session(),
        ready,
    )?;
    // The request that ended the recording is not one to leave out the frames.
    // Without a new one, there are no frames, but there is an answer.
    let cancel = cancel_on_signal().unwrap_or(prepared.cancel);
    let saved: Vec<_> = clips.iter().map(|clip| clip.to_string_lossy()).collect();
    let _ = reply::tell(
        "stopped",
        json!({ "ended": ended, "clips": saved, "warnings": warnings }),
    );
    let clips = match framing {
        Some(framing) => recording::add_frames(clips, &framing, cancel, &mut warnings),
        None => clips.into_iter().map(Clip::from).collect(),
    };
    Ok(json!({ "device": shown, "ended": ended, "clips": clips, "warnings": warnings }))
}
