//! Frames, labels and smaller copies, drawn by `adbuddy-media`.
//!
//! That program is a part of this one: it is in the same folder, and nothing else runs it.

use std::fs::{self, DirBuilder};
use std::io::ErrorKind;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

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
        let folder = TemporaryFolder::new(host)
            .map_err(|error| failed("helper", format!("Could not make a folder: {error}")))?;
        fs::write(folder.0.join("capture.png"), capture)
            .map_err(|error| failed("helper", format!("Could not keep the image: {error}")))?;
        let text = |path: &Option<PathBuf>| {
            path.as_ref()
                .map(|path| path.to_string_lossy().into_owned())
        };
        let request = json!({
            "version": VERSION,
            "folder": folder.0.to_string_lossy(),
            "frame": wishes.frame.as_ref().map(|frame| json!({
                "skins": text(&frame.skins),
                "avd": text(&frame.avd),
            })),
            "label": wishes.label,
            "halfSize": wishes.half_size,
        });
        let frame = self.run(&request, session)?;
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

    fn run(&self, request: &Value, session: Session) -> Result<Option<String>> {
        let limits = Limits {
            deadline: session.deadline,
            stdout: 64 * 1024,
            cancel: session.cancel,
        };
        let mut command = Command::new(&self.path);
        command.args(["image", &request.to_string()]);
        let output = process::run(&mut command, limits)
            .map_err(|error| failed("helper", format!("Could not run adbuddy-media: {error}")))?;
        match output.ending {
            Ending::Canceled => {
                return Err(adb::failure(output.ending, Code::ImageProcessingFailed));
            }
            Ending::TimedOut => {
                return Err(Error::new(
                    Code::Timeout,
                    "The image was not finished in time.",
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

pub fn failed(step: &str, message: impl Into<String>) -> Error {
    Error::new(Code::ImageProcessingFailed, message).with("step", step)
}

/// Only this user can look into it. It is gone when this value is.
struct TemporaryFolder(PathBuf);

impl TemporaryFolder {
    fn new(host: &Host) -> std::io::Result<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let parent = host.var("TMPDIR").map_or(Path::new("/tmp"), Path::new);
        let parent = std::path::absolute(parent)?;
        loop {
            let name = format!(
                "adbuddy-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            );
            let path = parent.join(name);
            match DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for TemporaryFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
