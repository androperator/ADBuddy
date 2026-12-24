//! Shows a device in a window of its own, with the scrcpy that comes with the Mac app.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::adb::{self, Adb};
use crate::devices::Device;
use crate::host::Host;
use crate::process::{Cancel, Ending, Next, Running};
use crate::{Code, Error, Result};

/// How often to look whether it has ended.
const EXIT_CHECK: Duration = Duration::from_millis(250);
/// How long the window may take to close.
const CLOSING: Duration = Duration::from_secs(5);
/// What scrcpy exits with once the device is gone: `SCRCPY_EXIT_DISCONNECTED` in its
/// `scrcpy.h`.
const DISCONNECTED: i32 = 2;

/// The scrcpy in the app that this program is a part of. One from elsewhere is never used.
pub struct Scrcpy {
    program: PathBuf,
    /// What it runs on the device, and its icon beside that.
    server: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    /// Somebody closed the window.
    Closed,
    Requested,
}

impl Scrcpy {
    pub fn locate(host: &Host) -> Result<Self> {
        let architecture = match std::env::consts::ARCH {
            "aarch64" => "arm64",
            other => other,
        };
        let own = host.own_program.as_ref();
        // People may link to us from elsewhere.
        let own = own.and_then(|path| path.canonicalize().ok());
        let contents = own.as_deref().and_then(|path| path.ancestors().nth(2));
        let found = contents.map(|contents| Self {
            program: contents.join(format!("MacOS/scrcpy-{architecture}")),
            server: contents.join(format!("Resources/Recording/{architecture}/scrcpy-server")),
        });
        found
            .filter(|found| adb::is_program(&found.program) && found.server.is_file())
            .ok_or_else(|| {
                Error::new(
                    Code::RecorderMissing,
                    "This adbuddy cannot show screens: only the one inside ADBuddy.app can.",
                )
            })
    }

    fn command(&self, adb: &Adb, device: &Device) -> Command {
        let mut command = Command::new(&self.program);
        command
            .arg(format!("--serial={}", device.serial))
            .env("ADB", &adb.path)
            .env("SCRCPY_SERVER_PATH", &self.server)
            .env(
                "SCRCPY_ICON_DIR",
                self.server.parent().unwrap_or(Path::new("/")),
            )
            .env_remove("ANDROID_SERIAL")
            .env_remove("ADBUDDY_RECORDING_SEGMENTS");
        command
    }

    /// Shows the device until its window is closed or `cancel` is requested. `started` gets
    /// the process that has the window, and says whether to go on.
    pub fn mirror(
        &self,
        adb: &Adb,
        device: &Device,
        view_only: bool,
        cancel: &Cancel,
        started: impl FnOnce(u32) -> bool,
    ) -> Result<Ended> {
        let mut command = self.command(adb, device);
        command.args([
            &format!("--window-title={} — ADBuddy", device.name),
            "--no-audio",
            "--video-codec=h264",
            "--no-clipboard-autosync",
        ]);
        if view_only {
            command.arg("--no-control");
        }
        let failed = |message: String| Error::new(Code::MirrorFailed, message);
        let mut running = Running::start(&mut command, Stdio::null())
            .map_err(|error| failed(format!("Could not start the mirror: {error}")))?;
        let mut give_up = None;
        if !started(running.id()) {
            running.ask_to_end();
            give_up = Some(Instant::now() + CLOSING);
        }
        loop {
            let next = running
                .next(give_up, cancel, EXIT_CHECK)
                .map_err(|error| failed(format!("Lost track of the mirror: {error}")))?;
            match next {
                Next::Output(_) | Next::OutputClosed => {}
                Next::Canceled => {
                    running.ask_to_end();
                    give_up = Some(Instant::now() + CLOSING);
                }
                Next::Ended | Next::TimedOut => break,
            }
        }
        let ending = running.finish();
        if give_up.is_some() {
            return Ok(Ended::Requested);
        }
        let said = String::from_utf8_lossy(&running.stderr);
        let error = match ending {
            Ending::Exited(0) => return Ok(Ended::Closed),
            Ending::Exited(DISCONNECTED) => Error::new(
                Code::DeviceNotReady,
                format!("{} was disconnected.", device.serial),
            ),
            Ending::Signaled(signal) => {
                failed(format!("The mirror was ended by signal {signal}.")).with("signal", signal)
            }
            _ => failed(format!("{} could not be shown.", device.serial)),
        };
        Err(match said.trim() {
            "" => error,
            said => error.with("recorderOutput", said),
        })
    }
}
