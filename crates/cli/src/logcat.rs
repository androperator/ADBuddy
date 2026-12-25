//! The `logcat` command.

use std::process::ExitCode;

use adbuddy_core::logcat::{self, Ended, Filter, Follow, Gap, Level, Range, Update};
use adbuddy_core::{Code, Error, Result};
use serde_json::{Value, json};

use crate::args::{LogLevel, LogcatArgs};
use crate::reply::{self, Patient, Stream, Unread};
use crate::target::{self, Prepared};

const DROIDSIM: &str = "DroidSim keeps no log that adb can read.";
const READING: std::time::Duration = std::time::Duration::from_secs(60);

pub fn run(args: &LogcatArgs) -> ExitCode {
    let filter = Filter {
        package: args.package.clone(),
        level: match args.level {
            LogLevel::V => Level::V,
            LogLevel::D => Level::D,
            LogLevel::I => Level::I,
            LogLevel::W => Level::W,
            LogLevel::E => Level::E,
            LogLevel::F => Level::F,
        },
    };
    let range = Range {
        lines: args.lines,
        since: args.since,
    };
    let result = if args.follow || args.time.is_some() {
        let what = Follow {
            filter,
            range,
            time: args.time,
        };
        match follow(args, &what) {
            Ok(result) => result,
            // A last line would not be read either.
            Err(Unread) => return ExitCode::FAILURE,
        }
    } else {
        past(args, &filter, &range)
    };
    match result {
        Ok(data) => reply::succeed(Stream::Stdout, data, None),
        Err(error) => reply::fail(Stream::Stdout, &error),
    }
}

fn past(args: &LogcatArgs, filter: &Filter, range: &Range) -> Result<Value> {
    if range.lines == 0 {
        let message = "--lines 0 needs --follow or --for.";
        return Err(Error::new(Code::Usage, message));
    }
    let of = target::find(&args.sdk, &args.device, DROIDSIM)?;
    let session = of.session_of(READING);
    let past = logcat::past(&of.adb, &of.device, filter, range, session)?;
    Ok(json!({
        "device": of.device_data(),
        "entries": past.entries,
        "hasOlder": past.has_older,
    }))
}

fn follow(args: &LogcatArgs, what: &Follow) -> std::result::Result<Result<Value>, Unread> {
    let of = match target::prepare(&args.sdk, &args.device, DROIDSIM) {
        Ok(of) => of,
        Err(error) => return Ok(Err(error)),
    };
    let tell = |update| tell(&of, update);
    let ended = logcat::follow(&of.adb, &of.device, what, of.cancel, tell)?;
    Ok(ended.map(|ended| {
        let ended = match ended {
            Ended::TimeLimit => "timeLimit",
            Ended::Requested => "requested",
        };
        json!({ "device": of.device_data(), "ended": ended })
    }))
}

fn tell(of: &Prepared, update: Update) -> std::result::Result<(), Unread> {
    let reply = Patient(of.cancel);
    match update {
        Update::Connected { is_installed } => {
            let data = json!({ "device": of.device_data(), "packageInstalled": is_installed });
            reply.tell("connected", data)
        }
        Update::Entries(entries) => reply.tell("entries", json!({ "entries": entries })),
        Update::Gap(gap) => {
            let (reason, count) = match gap {
                Gap::SlowReader(count) => ("slowReader", Some(count)),
                Gap::NotInLog => ("notInLog", None),
                Gap::Restarted => ("restarted", None),
                Gap::ClockChanged => ("clockChanged", None),
            };
            reply.tell("gap", json!({ "reason": reason, "count": count }))
        }
        Update::Disconnected(error) => reply.tell_passing_error("disconnected", &error),
    }
}
