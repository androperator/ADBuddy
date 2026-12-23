//! The JSON object every command ends with.

use std::os::fd::AsFd;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use adbuddy_core::process::{self, Cancel};
use adbuddy_core::{Code, Error};
use serde::Serialize;
use serde_json::{Map, Value};

/// Raised only when a field is removed or changes meaning.
const PROTOCOL_VERSION: u32 = 1;
/// How long to wait for someone to read the answer.
const PRINT_LIMIT: Duration = Duration::from_secs(10);

#[derive(Clone, Copy)]
pub enum Stream {
    Stdout,
    Stderr,
}

impl Stream {
    /// Results go to stdout unless the command puts raw data there.
    pub fn for_results(raw_output: bool) -> Self {
        if raw_output {
            Self::Stderr
        } else {
            Self::Stdout
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Reply<'a> {
    protocol_version: u32,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hint: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<ReplyError<'a>>,
}

#[derive(Serialize)]
struct ReplyError<'a> {
    code: Code,
    message: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    hint: Option<&'a str>,
    #[serde(skip_serializing_if = "Map::is_empty")]
    details: &'a Map<String, Value>,
}

pub fn succeed(stream: Stream, data: Value, hint: Option<&str>) -> ExitCode {
    let reply = Reply {
        protocol_version: PROTOCOL_VERSION,
        ok: true,
        data: Some(data),
        hint,
        error: None,
    };
    print(stream, &reply, ExitCode::SUCCESS)
}

pub fn fail(stream: Stream, error: &Error) -> ExitCode {
    let reply = Reply {
        protocol_version: PROTOCOL_VERSION,
        ok: false,
        data: None,
        hint: None,
        error: Some(ReplyError {
            code: error.code,
            message: &error.message,
            hint: hint(error.code),
            details: &error.details,
        }),
    };
    let exit = if error.code == Code::Usage { 2 } else { 1 };
    print(stream, &reply, ExitCode::from(exit))
}

fn print(stream: Stream, reply: &Reply, exit: ExitCode) -> ExitCode {
    let Ok(mut line) = serde_json::to_vec(reply) else {
        return ExitCode::FAILURE;
    };
    line.push(b'\n');
    // The work is over and its programs have ended, so this is the only thing left that
    // could wait forever.
    let Ok(never) = Cancel::new() else {
        return ExitCode::FAILURE;
    };
    let deadline = Instant::now() + PRINT_LIMIT;
    let written = match stream {
        Stream::Stdout => process::write_all(std::io::stdout().as_fd(), &line, deadline, &never),
        Stream::Stderr => process::write_all(std::io::stderr().as_fd(), &line, deadline, &never),
    };
    // Whoever asked did not get the answer.
    written.map_or(ExitCode::FAILURE, |()| exit)
}

/// The next step for whoever ran the command. Wording may change at any time.
fn hint(code: Code) -> Option<&'static str> {
    Some(match code {
        Code::Usage => "Run adbuddy --help, or --help after a command.",
        Code::AdbNotFound => {
            "Install Android SDK Platform-Tools, or say where adb is with --adb, --sdk or ANDROID_HOME."
        }
        Code::AdbInvalid => "Correct the option or variable named in details, or leave it out.",
        Code::Timeout => {
            "Run adbuddy devices to see whether the device still answers. Use --timeout to wait longer."
        }
        Code::NoDevice => "Run adbuddy devices to see what is connected.",
        Code::DeviceNotFound => {
            "Run adbuddy devices to see what is connected. Without --device, the serial comes from ANDROID_SERIAL."
        }
        Code::DeviceAmbiguous => {
            "Name one with --device. If they share a serial, disconnect all but one."
        }
        Code::DeviceNotReady => {
            "Run adbuddy devices to see its state. If it is unauthorized, accept the prompt on the device."
        }
        Code::OutputExists => "Choose another file, or add --overwrite to replace it.",
        Code::CaptureFailed | Code::InvalidImage => {
            "Try again. If you used --display, check the ID. Do not use a partial file as a screenshot."
        }
        Code::AdbFailed
        | Code::Canceled
        | Code::UnsupportedDevice
        | Code::AvdHomeUnreadable
        | Code::OutputFailed => return None,
    })
}
