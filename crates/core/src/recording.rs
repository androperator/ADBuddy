//! Records a device's screen, with the scrcpy that comes with the Mac app.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant, SystemTime};

use serde::Serialize;

use crate::adb::{self, Adb, Session};
use crate::devices::Device;
use crate::error::path_text;
use crate::media::{Frame, Helper, TemporaryFolder, failed};
use crate::mirror::{DISCONNECTED, Scrcpy};
use crate::process::{Cancel, Ending, Next, Running};
use crate::recording_files::{HIDDEN, Hidden, framed_name, move_new};
use crate::{Code, Error, Result};

/// The longest recording.
pub const LONGEST: Duration = Duration::from_secs(180);

const EXIT_CHECK: Duration = Duration::from_millis(100);
/// Until the first picture.
const STARTING: Duration = Duration::from_secs(30);
/// The recorder ends at the time limit by itself. This is how much later we step in.
const OVERTIME: Duration = Duration::from_secs(15);
/// For ending before there is a picture. Killing it at once could leave Show taps on.
const GIVING_UP: Duration = Duration::from_secs(2);
/// For completing the last clip.
const FINISHING: Duration = Duration::from_secs(10);
/// For one clip. The longest one took 48 seconds on a Mac with an M-series processor.
const FRAMING: Duration = Duration::from_secs(600);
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
    /// [`add_frames`] follows, so the names of the framed copies have to be free.
    pub with_frames: bool,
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
    FrameFailed,
    FrameCanceled,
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
    let left_on = sets_taps
        .then(|| taps.wait_until_hidden(captured.was_ready))
        .flatten();

    let said = String::from_utf8_lossy(&captured.stderr);
    let (clips, is_cut) = hidden.clips(said.contains(NOT_NAMED));
    if clips.is_empty() {
        let error = nothing_recorded(&captured, device, said.trim());
        return Err(match left_on {
            Some(problem) => error.with("showTaps", problem.message),
            None => error,
        });
    }
    if captured.ended == Ended::Interrupted {
        let why = if captured.ending == Ending::Exited(DISCONNECTED) {
            format!(
                "{} was disconnected, or stopped sending its screen",
                device.serial
            )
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
    let clips = hidden.publish(
        clips,
        &device.name,
        time,
        options.with_frames,
        &mut warnings,
    );
    Ok(Recording {
        ended: captured.ended,
        clips,
        warnings,
    })
}

/// One clip in the end.
#[derive(Debug, Serialize)]
pub struct Clip {
    /// The framed copy if there is one.
    #[serde(serialize_with = "path_text")]
    pub output: PathBuf,
    #[serde(serialize_with = "file_text")]
    pub original: Option<PathBuf>,
    /// `skin` or `generic`.
    pub frame: Option<String>,
}

impl From<PathBuf> for Clip {
    fn from(output: PathBuf) -> Self {
        Self {
            output,
            original: None,
            frame: None,
        }
    }
}

pub struct Framing {
    pub helper: Helper,
    pub frame: Frame,
    pub label: Option<String>,
}

/// Makes a framed copy of each clip, beside it. Without one, there is a warning.
pub fn add_frames(
    clips: Vec<PathBuf>,
    framing: &Framing,
    cancel: &Cancel,
    warnings: &mut Vec<Warning>,
) -> Vec<Clip> {
    let with_frame = |clip: PathBuf| match add_frame(&clip, framing, cancel) {
        Ok((output, kind)) => Clip {
            output,
            original: Some(clip),
            frame: Some(kind),
        },
        Err(error) => {
            let (code, why) = match error.code {
                Code::Canceled => (WarningCode::FrameCanceled, "that was canceled."),
                _ => (WarningCode::FrameFailed, &*error.message),
            };
            warnings.push(Warning {
                code,
                message: format!("The clip has no frame: {why}"),
                file: Some(clip.clone()),
            });
            clip.into()
        }
    };
    clips.into_iter().map(with_frame).collect()
}

fn add_frame(clip: &Path, framing: &Framing, cancel: &Cancel) -> Result<(PathBuf, String)> {
    let output = framed_name(clip);
    let folder = clip.parent().unwrap_or(Path::new("."));
    let could_not_save = |error| failed("helper", format!("Could not save the copy: {error}"));
    let hidden = TemporaryFolder::inside(folder, HIDDEN).map_err(could_not_save)?;
    let drawn = hidden.0.join("framed.mp4");
    let session = Session {
        deadline: Instant::now() + FRAMING,
        cancel,
    };
    let wishes = (&framing.frame, framing.label.as_deref());
    let kind = framing.helper.frame_clip(clip, &drawn, wishes, session)?;
    move_new(&drawn, &output).map_err(could_not_save)?;
    Ok((output, kind))
}

struct Captured {
    ended: Ended,
    was_ready: bool,
    ending: Ending,
    stderr: Vec<u8>,
}

/// The one place that decides how a recording ended. On return, nothing of it runs.
fn capture(
    mut running: Running,
    time_limit: Duration,
    cancel: &Cancel,
    ready: impl FnOnce(),
) -> Captured {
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
                    let left = match ended {
                        None => time_limit + OVERTIME,
                        Some(_) => FINISHING,
                    };
                    limit = Instant::now() + left;
                    ready();
                }
            }
            Next::OutputClosed => {}
            Next::Ended => break,
            // It had its time to finish.
            Next::TimedOut if ended.is_some() => break,
            next => {
                ended = Some(match next {
                    Next::Canceled => Ended::Requested,
                    _ => Ended::TimeLimit,
                });
                running.ask_to_end();
                let is_recording = ready.is_none();
                limit = Instant::now() + if is_recording { FINISHING } else { GIVING_UP };
            }
        }
    }
    let ended = ended.unwrap_or(if contains(&said, LIMIT_REACHED) {
        Ended::TimeLimit
    } else {
        Ended::Interrupted
    });
    Captured {
        ended,
        was_ready: ready.is_none(),
        ending: running.finish(),
        stderr: std::mem::take(&mut running.stderr),
    }
}

fn contains(said: &[u8], words: &str) -> bool {
    String::from_utf8_lossy(said).contains(words)
}

fn nothing_recorded(captured: &Captured, device: &Device, said: &str) -> Error {
    let error = match (captured.ended, captured.ending) {
        (Ended::Requested, _) if !captured.was_ready => {
            return Error::new(Code::Canceled, "Canceled.");
        }
        (Ended::TimeLimit, _) if !captured.was_ready => {
            Error::new(Code::Timeout, "The device sent no picture in time.")
        }
        (Ended::Interrupted, Ending::Exited(DISCONNECTED)) => Error::new(
            Code::DeviceNotReady,
            format!(
                "{} was disconnected, or stopped sending its screen.",
                device.serial
            ),
        ),
        _ => Error::new(Code::RecordingFailed, "Nothing could be recorded."),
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

    /// Says what is wrong if they stay on, or if nobody can tell. If the recording never
    /// started, the device may be about to turn them on, so one look is not enough.
    fn wait_until_hidden(&self, were_shown: bool) -> Option<Warning> {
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
        let mut last = None;
        loop {
            match self.are_shown(session) {
                Ok(false) if were_shown || last == Some(true) => return None,
                Ok(shown) => last = Some(shown),
                // Time ran out while asking once more.
                Err(error) if error.code == Code::Timeout && last.is_some() => {
                    let is_on = last == Some(true);
                    return is_on
                        .then(|| warn("Show taps is still on on the device."))
                        .flatten();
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
