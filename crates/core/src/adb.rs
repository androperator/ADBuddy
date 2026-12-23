//! Finds and runs `adb`.

use std::ffi::{OsStr, OsString};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use serde::Serialize;

use crate::host::{Host, is_blank};
use crate::process::{self, Cancel, Ending, Limits, Output};
use crate::{Code, Error, Result};

/// Room for text replies. Screenshots set their own limit.
const TEXT_LIMIT: usize = 4 * 1024 * 1024;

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

/// Locations the caller chose explicitly. They win over the environment.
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
            return explicit(&in_sdk(sdk), AdbSource::SdkOption, host);
        }
        if let Some(path) = host.vars.get("ADB_PATH") {
            if is_blank(path) {
                return Err(Error::new(Code::AdbInvalid, "ADB_PATH is set but blank."));
            }
            return explicit(Path::new(path), AdbSource::AdbPath, host);
        }

        let mut candidates = Vec::new();
        for (name, source) in [
            ("ANDROID_HOME", AdbSource::AndroidHome),
            ("ANDROID_SDK_ROOT", AdbSource::AndroidSdkRoot),
        ] {
            if let Some(sdk) = host.var(name) {
                candidates.push((in_sdk(Path::new(sdk)), source));
            }
        }
        if let Some(path) = host.var("PATH") {
            candidates.extend(
                std::env::split_paths(path)
                    // A relative entry would run whatever is in the current folder.
                    .filter(|folder| folder.is_absolute())
                    .map(|folder| (folder.join("adb"), AdbSource::Path)),
            );
        }
        if let Some(home) = &host.home {
            for sdk in ["Library/Android/sdk", "Android/Sdk"] {
                candidates.push((in_sdk(&home.join(sdk)), AdbSource::StandardLocation));
            }
        }

        for (path, source) in &candidates {
            if is_program(path) && !host.is_own_program(path) {
                return Ok(Self {
                    path: absolute(path),
                    source: *source,
                });
            }
        }
        let searched: Vec<_> = candidates
            .iter()
            .map(|(path, _)| path.to_string_lossy().into_owned())
            .collect();
        Err(Error::new(Code::AdbNotFound, "Could not find adb.").with("searched", searched))
    }

    /// Runs adb and returns what happened. An error means it could not be run at all.
    pub fn run<S: AsRef<OsStr>>(
        &self,
        args: &[S],
        stdout_limit: usize,
        session: Session,
    ) -> Result<Output> {
        process::run(
            Command::new(&self.path)
                .args(args)
                // Targets are always named in the arguments.
                .env_remove("ANDROID_SERIAL"),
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

    /// Runs adb for a text reply. Any ending but success is an error.
    pub fn text<S: AsRef<OsStr>>(&self, args: &[S], session: Session) -> Result<String> {
        let output = self.run(args, TEXT_LIMIT, session)?;
        if output.succeeded() {
            return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
        }
        let error = failure(output.ending, Code::AdbFailed);
        let said = String::from_utf8_lossy(&output.stderr);
        let said = said.trim();
        Err(if output.ending == Ending::TimedOut || said.is_empty() {
            error
        } else {
            error.with("adbOutput", said)
        })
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

fn in_sdk(sdk: &Path) -> PathBuf {
    let trimmed: OsString = sdk.to_string_lossy().trim().into();
    // Only trim names that are ordinary text; others are used exactly as given.
    let sdk = if sdk.to_str().is_some() {
        Path::new(&trimmed)
    } else {
        sdk
    };
    sdk.join("platform-tools/adb")
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_owned())
}

fn is_program(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|data| data.is_file() && data.permissions().mode() & 0o111 != 0)
}
