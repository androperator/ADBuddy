//! Frames, labels and smaller copies of images, and frames for videos, drawn by `adbuddy-media`.
//!
//! That program is a part of this one: it is in the same folder, and nothing else runs it.

use std::fs::{self, DirBuilder};
use std::io::ErrorKind;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::adb::{self, Session};
use crate::host::Host;
use crate::process::{self, Ending, Limits};
use crate::screenshot::png_size;
use crate::{Code, Error, Result};

const NAME: &str = "adbuddy-media";
const VERSION: u32 = 1;

pub struct Helper {
    path: PathBuf,
}

/// What to draw. With nothing to draw, there is no need for this program.
#[derive(Debug, Default)]
pub struct Wishes {
    pub frame: Option<Frame>,
    pub label: Option<String>,
    pub half_size: bool,
}

/// Where a frame that looks like the device may be. Otherwise it is a generic one.
#[derive(Debug, Default)]
pub struct Frame {
    pub skins: Option<PathBuf>,
    pub avd: Option<PathBuf>,
}

#[derive(Debug)]
pub struct Image {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug)]
pub struct Images {
    /// The capture without a frame, but with the label if there is one.
    pub original: Image,
    pub output: Image,
    pub half: Option<Image>,
    /// `skin` or `generic`.
    pub frame: Option<String>,
}

#[derive(Deserialize)]
struct Answer {
    version: u32,
    ok: bool,
    frame: Option<String>,
    step: Option<String>,
    message: Option<String>,
}

impl Helper {
    pub fn locate(host: &Host) -> Result<Self> {
        let own = host.own_program.as_ref();
        // npm and people may link to us from elsewhere.
        let own = own.and_then(|path| path.canonicalize().ok());
        let path = own.map(|path| path.with_file_name(NAME));
        path.filter(|path| adb::is_program(path))
            .map(|path| Self { path })
            .ok_or_else(|| {
                Error::new(
                    Code::MediaHelperMissing,
                    "This adbuddy cannot draw on images: its adbuddy-media is not beside it.",
                )
            })
    }

    pub fn draw(
        &self,
        capture: &[u8],
        wishes: &Wishes,
        host: &Host,
        session: Session,
    ) -> Result<Images> {
        let parent = host.var("TMPDIR").map_or(Path::new("/tmp"), Path::new);
        let folder = TemporaryFolder::inside(parent, "adbuddy")
            .map_err(|error| failed("helper", format!("Could not make a folder: {error}")))?;
        fs::write(folder.0.join("capture.png"), capture)
            .map_err(|error| failed("helper", format!("Could not keep the image: {error}")))?;
        let request = json!({
            "version": VERSION,
            "folder": folder.0.to_string_lossy(),
            "frame": wishes.frame.as_ref().map(Frame::json),
            "label": wishes.label,
            "halfSize": wishes.half_size,
        });
        let frame = self.run("image", &request, session)?;
        if frame.is_some() != wishes.frame.is_some() {
            return Err(failed(
                "helper",
                "adbuddy-media did not do what it was asked.",
            ));
        }
        let read = |name: &str| {
            let png = fs::read(folder.0.join(name))
                .map_err(|_| failed("helper", format!("adbuddy-media did not make {name}.")))?;
            let (width, height) = png_size(&png)
                .map_err(|problem| failed("helper", format!("{name} is not valid: {problem}.")))?;
            Ok(Image { png, width, height })
        };
        let original = if wishes.label.is_some() {
            "labeled.png"
        } else {
            "capture.png"
        };
        Ok(Images {
            original: read(original)?,
            output: read("output.png")?,
            half: wishes.half_size.then(|| read("half.png")).transpose()?,
            frame,
        })
    }

    /// Draws a frame around a clip, and `label` on it. Returns the kind of frame. After a
    /// failure, whatever is at `output` is no video.
    pub fn frame_clip(
        &self,
        clip: &Path,
        output: &Path,
        (frame, label): (&Frame, Option<&str>),
        session: Session,
    ) -> Result<String> {
        let request = json!({
            "version": VERSION,
            "input": clip.to_string_lossy(),
            "output": output.to_string_lossy(),
            "frame": frame.json(),
            "label": label,
        });
        let kind = self.run("video", &request, session)?;
        let is_there = output.metadata().is_ok_and(|data| data.len() > 0);
        kind.filter(|_| is_there)
            .ok_or_else(|| failed("helper", "adbuddy-media did not make a video."))
    }

    fn run(&self, job: &str, request: &Value, session: Session) -> Result<Option<String>> {
        let limits = Limits {
            deadline: session.deadline,
            stdout: 64 * 1024,
            cancel: session.cancel,
        };
        let mut command = Command::new(&self.path);
        command.args([job, &request.to_string()]);
        let output = process::run(&mut command, limits)
            .map_err(|error| failed("helper", format!("Could not run adbuddy-media: {error}")))?;
        match output.ending {
            Ending::Canceled => {
                return Err(adb::failure(output.ending, Code::ImageProcessingFailed));
            }
            Ending::TimedOut => {
                return Err(Error::new(
                    Code::Timeout,
                    "The drawing was not finished in time.",
                ));
            }
            _ => {}
        }
        let answer = serde_json::from_slice::<Answer>(&output.stdout).ok();
        match answer.filter(|answer| answer.version == VERSION) {
            Some(answer) if answer.ok && output.succeeded() => Ok(answer.frame),
            Some(Answer {
                ok: false,
                step: Some(step),
                message: Some(message),
                ..
            }) => Err(failed(&step, message)),
            _ => Err(failed("helper", "adbuddy-media stopped without an answer.")),
        }
    }
}

impl Frame {
    fn json(&self) -> Value {
        let text = |path: &Option<PathBuf>| {
            path.as_ref()
                .map(|path| path.to_string_lossy().into_owned())
        };
        json!({ "skins": text(&self.skins), "avd": text(&self.avd) })
    }
}

pub fn failed(step: &str, message: impl Into<String>) -> Error {
    Error::new(Code::ImageProcessingFailed, message).with("step", step)
}

/// Is gone, with everything in it, when this value is.
pub(crate) struct TemporaryFolder(pub(crate) PathBuf);

impl TemporaryFolder {
    pub(crate) fn inside(parent: &Path, name: &str) -> std::io::Result<Self> {
        private_folder(&std::path::absolute(parent)?, name).map(Self)
    }
}

impl Drop for TemporaryFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Makes a folder that only this user can look into. Its name starts with `name`.
pub(crate) fn private_folder(parent: &Path, name: &str) -> std::io::Result<PathBuf> {
    let mut number = 0;
    loop {
        let path = parent.join(format!("{name}-{}-{number}", std::process::id()));
        match DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => return Ok(path),
            // From other work, or from a program that was killed.
            Err(error) if error.kind() == ErrorKind::AlreadyExists => number += 1,
            Err(error) => return Err(error),
        }
    }
}
