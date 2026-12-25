//! The JSON object every command ends with.

use std::os::fd::AsFd;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use adbuddy_core::process::{self, Cancel, Stopped};
use adbuddy_core::{Code, Error};
use serde::Serialize;
use serde_json::{Map, Value};

use crate::hints;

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
    hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<ReplyError<'a>>,
}

#[derive(Serialize)]
struct ReplyError<'a> {
    code: Code,
    message: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    hint: Option<String>,
    #[serde(skip_serializing_if = "Map::is_empty")]
    details: &'a Map<String, Value>,
}

impl<'a> From<&'a Error> for ReplyError<'a> {
    fn from(error: &'a Error) -> Self {
        Self {
            code: error.code,
            message: &error.message,
            hint: hints::for_error(error),
            details: &error.details,
        }
    }
}

/// A line that a command prints before its last one, which alone has `ok`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Event<'a> {
    protocol_version: u32,
    event: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<ReplyError<'a>>,
}

impl<'a> Event<'a> {
    fn new(event: &'a str, data: Option<Value>, error: Option<ReplyError<'a>>) -> Self {
        Self {
            protocol_version: PROTOCOL_VERSION,
            event,
            data,
            error,
        }
    }
}

/// Nobody reads what the command prints.
pub struct Unread;

pub fn tell(event: &str, data: Value) -> Result<(), Unread> {
    write_line(Stream::Stdout, &Event::new(event, Some(data), None))
}

pub fn tell_error(event: &str, error: &Error) -> Result<(), Unread> {
    let error = Some(ReplyError::from(error));
    write_line(Stream::Stdout, &Event::new(event, None, error))
}

/// For a command that knows what to do while nobody reads: it waits until someone does, the
/// output is closed, or `cancel` is requested. Then there is the usual time to read it.
pub struct Patient<'a>(pub &'a Cancel);

impl Patient<'_> {
    pub fn tell(&self, event: &str, data: Value) -> Result<(), Unread> {
        self.write(&Event::new(event, Some(data), None))
    }

    /// For an error that the command gets over by itself, so there is nothing to do about it.
    pub fn tell_passing_error(&self, event: &str, error: &Error) -> Result<(), Unread> {
        let error = ReplyError {
            hint: None,
            ..ReplyError::from(error)
        };
        self.write(&Event::new(event, None, Some(error)))
    }

    fn write(&self, event: &Event) -> Result<(), Unread> {
        let line = line(event)?;
        let mut rest = &line[..];
        let stdout = std::io::stdout();
        loop {
            let deadline = Instant::now() + PRINT_LIMIT;
            match process::write_rest(stdout.as_fd(), &mut rest, deadline, Some(self.0)) {
                Ok(()) => return Ok(()),
                Err(Stopped::TimedOut) => {}
                Err(Stopped::Canceled) => break,
                Err(Stopped::Failed(_)) => return Err(Unread),
            }
        }
        write(Stream::Stdout, rest)
    }
}

pub fn succeed(stream: Stream, data: Value, hint: Option<String>) -> ExitCode {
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
        error: Some(error.into()),
    };
    let exit = if error.code == Code::Usage { 2 } else { 1 };
    print(stream, &reply, ExitCode::from(exit))
}

fn print(stream: Stream, reply: &Reply, exit: ExitCode) -> ExitCode {
    // Whoever asked did not get the answer.
    write_line(stream, reply).map_or(ExitCode::FAILURE, |()| exit)
}

fn write_line(stream: Stream, value: &impl Serialize) -> Result<(), Unread> {
    write(stream, &line(value)?)
}

fn line(value: &impl Serialize) -> Result<Vec<u8>, Unread> {
    let mut line = serde_json::to_vec(value).map_err(|_| Unread)?;
    line.push(b'\n');
    Ok(line)
}

fn write(stream: Stream, line: &[u8]) -> Result<(), Unread> {
    // Only this could wait forever, and stopping halfway would leave half a line.
    let deadline = Instant::now() + PRINT_LIMIT;
    let written = match stream {
        Stream::Stdout => process::write_all(std::io::stdout().as_fd(), line, deadline, None),
        Stream::Stderr => process::write_all(std::io::stderr().as_fd(), line, deadline, None),
    };
    written.map_err(|_| Unread)
}
