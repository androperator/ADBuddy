mod args;
mod reply;
mod signals;

use std::os::fd::AsFd;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use adbuddy_core::adb::{Adb, Choice, Session};
use adbuddy_core::host::Host;
use adbuddy_core::process::{self, Cancel, WriteStopped};
use adbuddy_core::screenshot::{self, Target};
use adbuddy_core::{Code, Error, Result, avds, devices};
use clap::Parser;
use serde_json::{Value, json};

use args::{AdbOptions, Cli, Command, ScreenshotArgs};
use reply::{Stream, fail, succeed};

fn main() -> ExitCode {
    signals::notice_finished_children();
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) if !error.use_stderr() => {
            // `--help` and `--version` are for people.
            return match error.print() {
                Ok(()) => ExitCode::SUCCESS,
                Err(_) => ExitCode::FAILURE,
            };
        }
        Err(error) => {
            let has = |name: &str| std::env::args_os().any(|argument| argument == name);
            let raw_output = has("screenshot") && has("--stdout");
            let stream = Stream::for_results(raw_output);
            return fail(stream, &Error::new(Code::Usage, args::describe(&error)));
        }
    };
    match cli.command {
        Command::Devices { adb } => answer(list_devices(&adb)),
        Command::Avds => answer(avds::list(&Host::from_process()).map(|list| json!(list))),
        Command::Screenshot(args) => {
            let stream = Stream::for_results(args.stdout);
            match take_screenshot(&args) {
                Ok(data) => succeed(stream, data, None),
                Err(error) => fail(stream, &error),
            }
        }
        Command::Version => answer(Ok(version())),
        Command::Capabilities => answer(Ok(capabilities())),
    }
}

fn answer(result: Result<Value>) -> ExitCode {
    match result {
        Ok(data) => {
            let nothing = |list: &str| data[list].as_array().is_some_and(Vec::is_empty);
            let hint = if nothing("devices") {
                Some(
                    "Nothing is connected. Connect a phone with USB debugging on, or start an emulator.",
                )
            } else if nothing("avds") {
                Some(
                    "There are no AVDs in this folder. If you expected some, check ANDROID_AVD_HOME.",
                )
            } else {
                None
            };
            succeed(Stream::Stdout, data, hint)
        }
        Err(error) => fail(Stream::Stdout, &error),
    }
}

/// Finds adb and runs `work` with a deadline, stopping it on Ctrl-C.
fn with_adb<T>(
    options: &AdbOptions,
    default_timeout: Duration,
    work: impl FnOnce(&Adb, &Host, Session) -> Result<T>,
) -> Result<T> {
    let host = Host::from_process();
    let choice = Choice {
        adb: options.adb.clone(),
        sdk: options.sdk.clone(),
    };
    let adb = Adb::locate(&choice, &host)?;
    let cancel = Cancel::new().map_err(|error| {
        Error::new(Code::AdbFailed, format!("Could not create a pipe: {error}"))
    })?;
    let cancel = signals::cancel_on_signal(cancel);
    let session = Session {
        deadline: Instant::now() + options.timeout.unwrap_or(default_timeout),
        cancel,
    };
    work(&adb, &host, session)
}

fn list_devices(options: &AdbOptions) -> Result<Value> {
    with_adb(options, Duration::from_secs(10), |adb, _, session| {
        let devices = devices::list_identified(adb, session)?;
        Ok(json!({ "adb": adb, "devices": devices }))
    })
}

fn take_screenshot(args: &ScreenshotArgs) -> Result<Value> {
    let target = args
        .output
        .as_deref()
        .map(|path| Target::new(path, args.overwrite))
        .transpose()?;
    with_adb(&args.adb, Duration::from_secs(30), |adb, host, session| {
        let inherited = host
            .var("ANDROID_SERIAL")
            .map(|serial| serial.to_string_lossy().trim().to_owned());
        let serial = args.device.as_deref().or(inherited.as_deref());
        let device = screenshot::find_device(adb, serial, session)?;

        // Data that cannot be delivered is kept beside the file it was meant for.
        let keep = |error: Error, bytes: &[u8]| match &target {
            Some(target) if !bytes.is_empty() => match target.save_partial(bytes) {
                Ok(path) => error.with("partialPath", path.to_string_lossy()),
                Err(problem) => error.with("partialError", problem.message),
            },
            _ => error,
        };
        let image = screenshot::capture(adb, &device, args.display.as_deref(), session)
            .map_err(|failed| keep(failed.error, &failed.partial))?;
        match &target {
            Some(target) => target
                .save(&image.png)
                .map_err(|error| keep(error, &image.png))?,
            None => process::write_all(
                std::io::stdout().as_fd(),
                &image.png,
                session.deadline,
                session.cancel,
            )
            .map_err(|stopped| match stopped {
                WriteStopped::Canceled => Error::new(Code::Canceled, "Canceled."),
                WriteStopped::TimedOut => {
                    Error::new(Code::Timeout, "Nothing read the image from stdout in time.")
                }
                WriteStopped::Failed(error) => Error::new(
                    Code::OutputFailed,
                    format!("Could not write the image: {error}"),
                ),
            })?,
        }
        Ok(json!({
            "device": { "serial": device.serial, "kind": device.kind },
            "output": target.as_ref().map(|target| target.path().to_string_lossy()),
            "display": args.display,
            "width": image.width,
            "height": image.height,
            "bytes": image.png.len(),
            "diagnosticBytes": image.diagnostic_bytes,
        }))
    })
}

fn platform() -> Value {
    json!({ "os": std::env::consts::OS, "arch": std::env::consts::ARCH })
}

fn version() -> Value {
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "commit": option_env!("ADBUDDY_COMMIT"),
        "platform": platform(),
    })
}

fn capabilities() -> Value {
    json!({
        "platform": platform(),
        "commands": args::command_names(),
        "leases": { "available": false, "reason": "notBuilt" },
    })
}
