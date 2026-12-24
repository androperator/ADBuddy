//! Records a device's screen, with the scrcpy that comes with the Mac app.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant, SystemTime};

use serde::Serialize;

use crate::adb::{self, Adb, Session};
use crate::devices::Device;
use crate::mirror::{DISCONNECTED, Scrcpy};
use crate::process::{Cancel, Ending, Next, Running};
use crate::recording_files::Hidden;
use crate::{Code, Error, Result};

/// The longest recording.
pub const LONGEST: Duration = Duration::from_secs(180);

const EXIT_CHECK: Duration = Duration::from_millis(100);
/// Until the first picture.
const STARTING: Duration = Duration::from_secs(30);
/// The recorder ends at the time limit by itself. This is how much later we step in.
const OVERTIME: Duration = Duration::from_secs(15);
/// For completing the last clip.
const FINISHING: Duration = Duration::from_secs(10);
/// How long the device may take to turn Show taps off again.
const RESTORING: Duration = Duration::from_secs(3);

// What the recorder says. The first and the third are from our `segments.c`, the others
// from scrcpy's `scrcpy.c` and `recorder.c`.
const STARTED: &str = "ADBuddy recording started";
const LIMIT_REACHED: &str = "Time limit reached";
const NOT_NAMED: &str = "Could not name the clip";
const CLIP_FAILED: &str = "Recording failed to";

pub struct Options {
    pub megabits: u32,
    /// The longest side in pixels. As the device's own if there is none.
    pub longest_side: Option<u32>,
    pub show_taps: bool,
    pub time_limit: Duration,
}

pub struct Recording {
    pub ended: Ended,
    /// At least one.
    pub clips: Vec<PathBuf>,
    pub warnings: Vec<Warning>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Ended {
    Requested,
    TimeLimit,
    /// The device was unplugged, or the recorder failed.
    Interrupted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Warning {
    pub code: WarningCode,
    pub message: String,
    #[serde(serialize_with = "file_text")]
    pub file: Option<PathBuf>,
}

fn file_text<S: serde::Serializer>(
    file: &Option<PathBuf>,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    file.as_ref()
        .map(|file| file.to_string_lossy())
        .serialize(serializer)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum WarningCode {
    EndedEarly,
    ClipLost,
    ClipNotMoved,
    ShowTapsNotSet,
    ShowTapsNotRestored,
}

impl Warning {
    fn new(code: WarningCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            file: None,
        }
    }
}

/// The longest side of a recording that is `percent` of the device's own size.
pub fn longest_side(adb: &Adb, device: &Device, percent: u32, session: Session) -> Result<u32> {
    let target = adb::target(device.transport_id.as_deref(), &device.serial);
    let said = adb.text(&[&target[..], &["shell", "wm", "size"]].concat(), session)?;
    scaled_side(&said, percent).ok_or_else(|| {
        Error::new(
            Code::RecordingFailed,
            format!("{} did not say how big its screen is.", device.serial),
        )
    })
}

/// Encoders want even numbers.
fn scaled_side(said: &str, percent: u32) -> Option<u32> {
    let size = said
        .lines()
        .find_map(|line| line.trim().strip_prefix("Physical size:"))?;
    let (width, height) = size.trim().split_once('x')?;
    let side = width.parse::<u32>().ok()?.max(height.parse().ok()?);
    let scaled = (u64::from(side) * u64::from(percent) + 50) / 100;
    let scaled = u32::try_from(scaled).ok()?.max(2);
    Some(scaled + scaled % 2)
}

/// Records into `destination` until `cancel` is requested, the time limit, or a failure.
/// `ready` is called once the first picture is being saved. After that, whatever happens,
/// the finished clips are kept.
pub fn record(
    (scrcpy, adb, device): (&Scrcpy, &Adb, &Device),
    options: &Options,
    destination: &Path,
    session: Session,
    ready: impl FnOnce(),
) -> Result<Recording> {
    let taps = Taps { adb, device };
    // If they are shown already, they stay as they are.
    let sets_taps = options.show_taps && !taps.are_shown(session)?;
    let hidden = Hidden::new(destination)?;
    let time = SystemTime::now();

    let mut command = scrcpy.command(adb, device);
    command
        .env("ADBUDDY_RECORDING_SEGMENTS", "1")
        .args([
            "--no-window",
            "--no-audio",
            // The picture keeps its shape, and what is on it can still turn.
            "--capture-orientation=@0",
            "--video-codec=h264",
            "--record-format=mp4",
        ])
        .arg(format!("--video-bit-rate={}", options.megabits * 1_000_000))
        .arg(format!("--time-limit={}", options.time_limit.as_secs()));
    let mut record = std::ffi::OsString::from("--record=");
    record.push(hidden.base());
    command.arg(record);
    if let Some(side) = options.longest_side {
        command.arg(format!("--max-size={side}"));
    }
    if sets_taps {
        // Its program on the device turns them off again, even if this Mac is gone. scrcpy
        // refuses that together with `--no-control`, but without a window it sends nothing.
        command.args(["--show-touches", "--no-power-on", "--no-clipboard-autosync"]);
    } else {
        command.arg("--no-control");
    }

    let mut warnings = Vec::new();
    let running = Running::start(&mut command, Stdio::null()).map_err(|error| {
        Error::new(
            Code::RecordingFailed,
            format!("Could not start the recorder: {error}"),
        )
    })?;
    let captured = capture(running, options.time_limit, session.cancel, || {
        ready();
        let checking = Session {
            deadline: Instant::now() + RESTORING,
            cancel: session.cancel,
        };
        if sets_taps && matches!(taps.are_shown(checking), Ok(false)) {
            warnings.push(Warning::new(
                WarningCode::ShowTapsNotSet,
                "The device did not turn on Show taps, so the recording has none.",
            ));
        }
    });
    let left_on = sets_taps.then(|| taps.wait_until_hidden()).flatten();
    // Whether or not it recorded anything, this concerns the device.
    let fail = |error: Error| match &left_on {
        Some(problem) => error.with("showTaps", problem.message.clone()),
        None => error,
    };
    let captured = captured.map_err(fail)?;

    let said = String::from_utf8_lossy(&captured.stderr);
    let (clips, is_cut) = hidden.clips(said.contains(NOT_NAMED));
    if clips.is_empty() {
        return Err(fail(nothing_recorded(&captured, device, said.trim())));
    }
    if captured.ended == Ended::Interrupted {
        let why = if captured.ending == Ending::Exited(DISCONNECTED) {
            format!("{} was disconnected", device.serial)
        } else {
            match said.trim().lines().last() {
                Some(line) => format!("the recorder stopped ({line})"),
                None => "the recorder stopped".into(),
            }
        };
        warnings.push(Warning::new(
            WarningCode::EndedEarly,
            format!("The recording ended early: {why}."),
        ));
    }
    if is_cut || (said.contains(CLIP_FAILED) && !said.contains(NOT_NAMED)) {
        warnings.push(Warning::new(
            WarningCode::ClipLost,
            "The last part of the recording could not be saved.",
        ));
    }
    warnings.extend(left_on);
    let clips = hidden.publish(clips, &device.name, time, &mut warnings);
    Ok(Recording {
        ended: captured.ended,
        clips,
        warnings,
    })
}

struct Captured {
    ended: Ended,
    ending: Ending,
    stderr: Vec<u8>,
}

/// The one place that decides how a recording ended. On return, nothing of it runs.
fn capture(
    mut running: Running,
    time_limit: Duration,
    cancel: &Cancel,
    ready: impl FnOnce(),
) -> Result<Captured> {
    let mut ready = Some(ready);
    let mut said = Vec::new();
    let mut limit = Instant::now() + STARTING;
    let mut ended = None;
    loop {
        // It could only fail if the system refused to wait for a program.
        let next = running
            .next(Some(limit), cancel, EXIT_CHECK)
            .unwrap_or(Next::Ended);
        match next {
            Next::Output(bytes) => {
                said.extend(bytes);
                if contains(&said, STARTED)
                    && let Some(ready) = ready.take()
                {
                    limit = Instant::now() + time_limit + OVERTIME;
                    ready();
                }
            }
            Next::OutputClosed => {}
            Next::Ended => break,
            // Nothing is recorded yet, so there is nothing to finish. Dropping it ends it.
            Next::Canceled if ready.is_some() => {
                return Err(Error::new(Code::Canceled, "Canceled."));
            }
            Next::TimedOut if ready.is_some() => {
                return Err(Error::new(
                    Code::Timeout,
                    "The device sent no picture in time.",
                ));
            }
            // It had its time to finish.
            Next::TimedOut if ended.is_some() => break,
            next => {
                ended = Some(match next {
                    Next::Canceled => Ended::Requested,
                    _ => Ended::TimeLimit,
                });
                running.ask_to_end();
                limit = Instant::now() + FINISHING;
            }
        }
    }
    let ended = ended.unwrap_or(if contains(&said, LIMIT_REACHED) {
        Ended::TimeLimit
    } else {
        Ended::Interrupted
    });
    Ok(Captured {
        ended,
        ending: running.finish(),
        stderr: std::mem::take(&mut running.stderr),
    })
}

fn contains(said: &[u8], words: &str) -> bool {
    String::from_utf8_lossy(said).contains(words)
}

fn nothing_recorded(captured: &Captured, device: &Device, said: &str) -> Error {
    let is_gone =
        captured.ended == Ended::Interrupted && captured.ending == Ending::Exited(DISCONNECTED);
    let error = if is_gone {
        Error::new(
            Code::DeviceNotReady,
            format!("{} was disconnected.", device.serial),
        )
    } else {
        Error::new(Code::RecordingFailed, "Nothing could be recorded.")
    };
    match said {
        "" => error,
        said => error.with("recorderOutput", said),
    }
}

/// The device's setting that shows a dot wherever it is touched. This only reads it.
struct Taps<'a> {
    adb: &'a Adb,
    device: &'a Device,
}

impl Taps<'_> {
    fn are_shown(&self, session: Session) -> Result<bool> {
        let target = adb::target(self.device.transport_id.as_deref(), &self.device.serial);
        let get = ["shell", "settings", "get", "system", "show_touches"];
        let value = self.adb.text(&[&target[..], &get].concat(), session)?;
        Ok(value.trim() == "1")
    }

    /// Says what is wrong if they stay on, or if nobody can tell.
    fn wait_until_hidden(&self) -> Option<Warning> {
        let warn = |message: &str| Some(Warning::new(WarningCode::ShowTapsNotRestored, message));
        let unknown = "It could not be checked that Show taps is off again on the device.";
        // The recording may have been canceled, and this has to go on.
        let Ok(cancel) = Cancel::new() else {
            return warn(unknown);
        };
        let session = Session {
            deadline: Instant::now() + RESTORING,
            cancel: &cancel,
        };
        let mut was_on = false;
        loop {
            match self.are_shown(session) {
                Ok(false) => return None,
                Ok(true) => was_on = true,
                // Time ran out while asking once more.
                Err(error) if was_on && error.code == Code::Timeout => {
                    return warn("Show taps is still on on the device.");
                }
                Err(_) => return warn(unknown),
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_smaller_recording_has_an_even_longest_side() {
        let said = "Physical size: 1080x2424\nOverride size: 540x1212\n";
        for (percent, expected) in [(75, 1818), (50, 1212), (25, 606)] {
            assert_eq!(scaled_side(said, percent), Some(expected));
        }
        assert_eq!(scaled_side("Physical size: 2001x1000", 50), Some(1002));
        assert_eq!(scaled_side("  Physical size: 3x1\r\n", 25), Some(2));
        for said in ["", "Physical size: wide", "Override size: 540x1212"] {
            assert_eq!(scaled_side(said, 50), None, "{said}");
        }
    }
}
