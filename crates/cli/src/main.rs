mod args;
mod emulator;
#[cfg(target_os = "macos")]
mod guard;
mod hints;
mod lease;
mod reply;
mod signals;
mod watch;

use std::os::fd::AsFd;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use adbuddy_core::adb::{Adb, Choice, Session};
use adbuddy_core::host::Host;
use adbuddy_core::process::{self, Cancel, Stopped};
use adbuddy_core::screenshot::{self, Target};
use adbuddy_core::{Code, Error, Result, avds, devices};
use clap::Parser;
use serde_json::{Value, json};

use args::{AdbOptions, Cli, Command, Guard, ScreenshotArgs, SdkOptions};
use reply::{Stream, fail, succeed};

fn main() -> ExitCode {
    #[cfg(target_os = "macos")]
    if guard::is_called() {
        return guard::run();
    }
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
        Command::Devices { watch: true, adb } => watch::run(&adb.sdk),
        Command::Devices { watch: false, adb } => answer(list_devices(&adb)),
        Command::Avds => answer(avds::list(&Host::from_process()).map(|list| json!(list))),
        Command::Screenshot(args) => {
            let stream = Stream::for_results(args.stdout);
            match take_screenshot(&args) {
                Ok(data) => succeed(stream, data, None),
                Err(error) => fail(stream, &error),
            }
        }
        Command::Lease(command) => answer_with(lease::run(&command), |data| {
            hints::for_lease(&command, data)
        }),
        #[cfg(target_os = "macos")]
        Command::Guard(Guard::Path) => answer(guard::path()),
        #[cfg(target_os = "macos")]
        Command::Guard(Guard::Status) => answer(guard::status()),
        #[cfg(not(target_os = "macos"))]
        Command::Guard(Guard::Path | Guard::Status) => answer(Err(lease::unsupported())),
        Command::Emulator(command) => answer(emulator::run(&command)),
        Command::Version => answer(Ok(version())),
        Command::Capabilities => answer(Ok(capabilities())),
    }
}

fn answer(result: Result<Value>) -> ExitCode {
    let hint = |data: &Value| hints::for_list(data).map(str::to_owned);
    answer_with(result, hint)
}

fn answer_with(result: Result<Value>, hint: impl Fn(&Value) -> Option<String>) -> ExitCode {
    match result {
        Ok(data) => {
            let hint = hint(&data);
            succeed(Stream::Stdout, data, hint)
        }
        Err(error) => fail(Stream::Stdout, &error),
    }
}

fn choice(sdk: &SdkOptions) -> Choice {
    Choice {
        adb: sdk.adb.clone(),
        sdk: sdk.sdk.clone(),
    }
}

/// Ctrl-C and requests to stop reach this from now on.
fn cancel_on_signal() -> Result<&'static Cancel> {
    let cancel = Cancel::new().map_err(|error| {
        Error::new(Code::AdbFailed, format!("Could not create a pipe: {error}"))
    })?;
    Ok(signals::cancel_on_signal(cancel))
}

/// Finds adb and runs `work` with a deadline, stopping it on Ctrl-C.
fn with_adb<T>(
    options: &AdbOptions,
    default_timeout: Duration,
    work: impl FnOnce(&Adb, &Host, Session) -> Result<T>,
) -> Result<T> {
    let host = Host::from_process();
    let adb = Adb::locate(&choice(&options.sdk), &host)?;
    let cancel = cancel_on_signal()?;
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
                Some(session.cancel),
            )
            .map_err(|stopped| match stopped {
                Stopped::Canceled => Error::new(Code::Canceled, "Canceled."),
                Stopped::TimedOut => {
                    Error::new(Code::Timeout, "Nothing read the image from stdout in time.")
                }
                Stopped::Failed(error) => Error::new(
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
        "leases": lease::capability(),
    })
}
