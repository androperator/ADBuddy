//! Finds and runs `adb`.

use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use serde::Serialize;

use crate::catalog;
use crate::devices::Device;
use crate::host::{Host, is_blank};
use crate::process::{self, Cancel, Ending, Limits, Output};
use crate::sdk;
use crate::{Code, Error, Result};

/// Where an SDK has it.
const ADB: &str = "platform-tools/adb";

/// Room for text replies. Screenshots set their own limit.
const TEXT_LIMIT: usize = 4 * 1024 * 1024;
/// Room for all that a device's `dumpsys` writes about one thing.
const ASK_LIMIT: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum AdbSource {
    #[serde(rename = "--adb")]
    AdbOption,
    #[serde(rename = "--sdk")]
    SdkOption,
    #[serde(rename = "ADB_PATH")]
    AdbPath,
    #[serde(rename = "ANDROID_HOME")]
    AndroidHome,
    #[serde(rename = "ANDROID_SDK_ROOT")]
    AndroidSdkRoot,
    #[serde(rename = "PATH")]
    Path,
    #[serde(rename = "standardLocation")]
    StandardLocation,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Adb {
    #[serde(serialize_with = "crate::error::path_text")]
    pub path: PathBuf,
    pub source: AdbSource,
}

/// Locations the caller chose explicitly. They win over the environment, and `adb` wins
/// over the one in `sdk`.
#[derive(Clone, Debug, Default)]
pub struct Choice {
    pub adb: Option<PathBuf>,
    pub sdk: Option<PathBuf>,
}

/// The deadline and cancellation shared by every adb call of one operation.
#[derive(Clone, Copy)]
pub struct Session<'a> {
    pub deadline: Instant,
    pub cancel: &'a Cancel,
}

impl Adb {
    /// An explicit choice is used or refused, never replaced by another adb. Other
    /// places are skipped if they hold no usable adb.
    pub fn locate(choice: &Choice, host: &Host) -> Result<Self> {
        if let Some(path) = &choice.adb {
            return explicit(path, AdbSource::AdbOption, host);
        }
        if let Some(sdk) = &choice.sdk {
            sdk::refuse_blank(choice)?;
            return explicit(&sdk.join(ADB), AdbSource::SdkOption, host);
        }
        if let Some(path) = host.vars.get("ADB_PATH") {
            if is_blank(path) {
                return Err(Error::new(Code::AdbInvalid, "ADB_PATH is set but blank."));
            }
            return explicit(Path::new(path), AdbSource::AdbPath, host);
        }

        let candidates = sdk::candidates("adb", host, &|sdk| vec![sdk.join(ADB)]);
        for (path, source) in &candidates {
            if is_program(path) && !host.is_own_program(path) {
                return Ok(Self {
                    path: absolute(path),
                    source: *source,
                });
            }
        }
        Err(Error::new(Code::AdbNotFound, "Could not find adb.")
            .with("searched", sdk::searched(&candidates)))
    }

    /// Uses the server on `port` of this computer, whatever the environment says. `-P` alone
    /// would leave the host to a variable.
    pub fn command_for(&self, port: u16) -> Command {
        let mut command = Command::new(&self.path);
        for name in [
            "ANDROID_SERIAL",
            "ADB_SERVER_SOCKET",
            "ANDROID_ADB_SERVER_ADDRESS",
            "ANDROID_ADB_SERVER_PORT",
        ] {
            command.env_remove(name);
        }
        command.args(["-P", &port.to_string()]);
        command
    }

    /// Runs adb and returns what happened. An error means it could not be run at all.
    pub fn run<S: AsRef<OsStr>>(
        &self,
        args: &[S],
        stdout_limit: usize,
        session: Session,
    ) -> Result<Output> {
        self.run_command(&mut self.command(args), stdout_limit, session)
    }

    pub(crate) fn command<S: AsRef<OsStr>>(&self, args: &[S]) -> Command {
        let mut command = Command::new(&self.path);
        // Targets are always named in the arguments.
        command.args(args).env_remove("ANDROID_SERIAL");
        command
    }

    pub(crate) fn run_command(
        &self,
        command: &mut Command,
        stdout_limit: usize,
        session: Session,
    ) -> Result<Output> {
        process::run(
            command,
            Limits {
                deadline: session.deadline,
                stdout: stdout_limit,
                cancel: session.cancel,
            },
        )
        .map_err(|error| {
            Error::new(Code::AdbFailed, format!("Could not run adb: {error}"))
                .with("adb", self.path.to_string_lossy())
        })
    }

    /// Runs `command` in the device's shell for a text reply, without changing the device.
    /// Whatever is not fixed in it must be [`quoted`].
    pub(crate) fn ask(&self, device: &Device, command: &str, session: Session) -> Result<String> {
        let [how, whom] = target(device.transport_id.as_deref(), &device.serial);
        let output = self.run(&[how, whom, "shell", command], ASK_LIMIT, session)?;
        if output.succeeded() {
            return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
        }
        // Some of Android's commands say on one what went wrong, and some on the other.
        let said = catalog::text(&output);
        Err(gone(&output, device).unwrap_or_else(|| failure_with(output.ending, said.as_bytes())))
    }

    /// Runs adb for a text reply. Any ending but success is an error.
    pub fn text<S: AsRef<OsStr>>(&self, args: &[S], session: Session) -> Result<String> {
        self.text_of(Command::new(&self.path).args(args), session)
    }

    /// As [`Adb::text`], for a command that the caller has put together.
    pub fn text_of(&self, command: &mut Command, session: Session) -> Result<String> {
        command.env_remove("ANDROID_SERIAL");
        let output = self.run_command(command, TEXT_LIMIT, session)?;
        if output.succeeded() {
            return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
        }
        Err(failure_with(output.ending, &output.stderr))
    }
}

/// Arguments that name one connection, or else a device by its serial.
pub fn target<'a>(transport_id: Option<&'a str>, serial: &'a str) -> [&'a str; 2] {
    match transport_id {
        Some(id) => ["-t", id],
        None => ["-s", serial],
    }
}

/// The text as one word for a device's shell, whatever is in it. adb hands that shell one
/// line, however many arguments it was given itself.
pub(crate) fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// An error if adb said that it has lost the device.
pub(crate) fn gone(output: &Output, device: &Device) -> Option<Error> {
    let said = String::from_utf8_lossy(&output.stderr);
    // Newer versions begin with `adb: `.
    let said = said.trim_start();
    let said = ["error: ", "adb: "]
        .iter()
        .find_map(|start| said.strip_prefix(start))?;
    let is_gone = ["no device with transport id", "device '", "device offline"]
        .iter()
        .any(|start| said.starts_with(start));
    let failed = matches!(output.ending, Ending::Exited(status) if status != 0);
    (failed && is_gone).then(|| {
        let message = format!("{} is not connected any more.", device.serial);
        Error::new(Code::DeviceNotReady, message).with("serial", device.serial.as_str())
    })
}

/// As [`failure`], with what adb said about it.
pub(crate) fn failure_with(ending: Ending, stderr: &[u8]) -> Error {
    let error = failure(ending, Code::AdbFailed);
    let said = String::from_utf8_lossy(stderr);
    let said = said.trim();
    if ending == Ending::TimedOut || said.is_empty() {
        error
    } else {
        error.with("adbOutput", said)
    }
}

/// Describes an adb run that did not succeed. `code` is for failures of adb itself.
pub fn failure(ending: Ending, code: Code) -> Error {
    match ending {
        Ending::Canceled => Error::new(Code::Canceled, "Canceled."),
        Ending::TimedOut => Error::new(Code::Timeout, "adb did not finish in time."),
        Ending::TooMuchOutput => Error::new(code, "adb returned more data than expected."),
        Ending::Exited(status) => {
            Error::new(code, format!("adb exited with status {status}.")).with("exitCode", status)
        }
        Ending::Signaled(signal) => {
            Error::new(code, format!("adb was ended by signal {signal}.")).with("signal", signal)
        }
    }
}

impl Adb {
    /// The SDK that this adb is a part of.
    pub fn sdk(&self) -> Option<PathBuf> {
        let folder_of = |adb: &Path| {
            adb.ends_with(ADB)
                .then(|| adb.ancestors().nth(2))?
                .map(Path::to_owned)
        };
        folder_of(&self.path).or_else(|| folder_of(&self.path.canonicalize().ok()?))
    }
}

fn explicit(path: &Path, source: AdbSource, host: &Host) -> Result<Adb> {
    let path = absolute(path);
    let problem = if !path.exists() {
        "does not exist"
    } else if !is_program(&path) {
        "is not a program that can be run"
    } else if host.is_own_program(&path) {
        "is adbuddy itself, not the real adb"
    } else {
        return Ok(Adb { path, source });
    };
    let shown = path.to_string_lossy();
    Err(Error::new(Code::AdbInvalid, format!("{shown} {problem}."))
        .with("path", shown)
        .with("source", serde_json::to_value(source).unwrap_or_default()))
}

pub(crate) fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_owned())
}

pub fn is_program(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|data| data.is_file() && data.permissions().mode() & 0o111 != 0)
}
