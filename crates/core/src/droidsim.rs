//! Runs Google's DroidSim, which shows one app in a window of its own.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use serde::Deserialize;

use crate::adb::{self, Session};
use crate::host::Host;
use crate::process::{self, Limits, Output};
use crate::{Code, Error, Result};

const TEXT_LIMIT: usize = 1024 * 1024;

/// Without a pack that is there already, `android-cli` could start to download one.
fn program(host: &Host) -> Option<PathBuf> {
    let android = host.home.as_ref()?.join(".android");
    let program = android.join("bin/android-cli");
    let has_pack = fs::read_dir(android.join("cli/packs"))
        .ok()?
        .filter_map(std::result::Result::ok)
        .any(|pack| adb::is_program(&pack.path().join("apksim/bin/apksim")));
    (has_pack && adb::is_program(&program)).then_some(program)
}

/// `code` is for a program that cannot be started.
pub(crate) fn run(
    args: &[&str],
    host: &Host,
    stdout_limit: usize,
    code: Code,
    session: Session,
) -> Result<Output> {
    let Some(program) = program(host) else {
        let message = "DroidSim is not set up here.";
        return Err(Error::new(Code::UnsupportedDevice, message));
    };
    let mut command = Command::new(program);
    command
        .args(["apksim", "--"])
        .args(args)
        .env("ANDROID_CLI_APKSIM", "1");
    let limits = Limits {
        deadline: session.deadline,
        stdout: stdout_limit,
        cancel: session.cancel,
    };
    process::run(&mut command, limits)
        .map_err(|error| Error::new(code, format!("Could not run DroidSim: {error}")))
}

/// What DroidSim itself said. Other lines are from the app that runs in it, and can be private.
pub(crate) fn message(stderr: &[u8]) -> Option<String> {
    let starts = ["droidsim: ", "droidsim adbd: ", "droidsim ctl: "];
    String::from_utf8_lossy(stderr)
        .lines()
        .find_map(|line| starts.iter().find_map(|start| line.strip_prefix(start)))
        .map(str::to_owned)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Display {
    pub width: u32,
    pub height: u32,
    pub density_dpi: u32,
}

/// The screen of the unit's window, or `None` if it does not say.
pub(crate) fn display(instance: &str, host: &Host, session: Session) -> Option<Display> {
    let args = ["ctl", instance, "display"];
    let output = run(&args, host, TEXT_LIMIT, Code::UnsupportedDevice, session).ok()?;
    output
        .succeeded()
        .then(|| serde_json::from_slice(&output.stdout).ok())?
}
