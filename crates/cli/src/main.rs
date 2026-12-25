mod apps;
mod args;
mod avds;
mod device;
mod droidsim;
mod emulator;
#[cfg(target_os = "macos")]
mod guard;
mod head_unit;
mod hints;
mod input;
mod lease;
mod logcat;
mod mcp;
mod mirror;
mod record;
mod reply;
mod screenshot;
mod settings;
mod signals;
mod target;
mod watch;

use std::process::ExitCode;
use std::time::{Duration, Instant};

use adbuddy_core::adb::{Adb, Choice, Session};
use adbuddy_core::droidsim::DroidSim;
use adbuddy_core::host::Host;
use adbuddy_core::media::Helper;
use adbuddy_core::mirror::Scrcpy;
use adbuddy_core::process::Cancel;
use adbuddy_core::{Code, Error, Result, devices};
use clap::Parser;
use serde_json::{Value, json};

use args::{AdbOptions, Cli, Command, Guard, SdkOptions};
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
        Command::Avds { storage } => answer(avds::run(storage)),
        Command::Screenshot(args) => {
            let stream = Stream::for_results(args.stdout);
            match screenshot::run(&args) {
                Ok(data) => succeed(stream, data, None),
                Err(error) => fail(stream, &error),
            }
        }
        Command::Mirror(args) => answer(mirror::run(&args)),
        Command::Record(args) => answer(record::run(&args)),
        Command::Lease(command) => answer_with(lease::run(&command), |data| {
            hints::for_lease(&command, data)
        }),
        #[cfg(target_os = "macos")]
        Command::Guard(Guard::Path) => answer(guard::path()),
        #[cfg(target_os = "macos")]
        Command::Guard(Guard::Status) => answer(guard::status()),
        #[cfg(not(target_os = "macos"))]
        Command::Guard(Guard::Path | Guard::Status) => answer(Err(lease::unsupported())),
        Command::Install(args) => answer(apps::install(&args)),
        Command::App(command) => answer(apps::run(&command)),
        Command::Device(command) => answer(device::run(&command)),
        Command::OpenLink(args) => answer(apps::open_link(&args)),
        Command::Logcat(args) => logcat::run(&args),
        Command::Emulator(command) => answer(emulator::run(&command)),
        Command::DroidSim(command) => answer(droidsim::run(&command)),
        Command::HeadUnit(command) => answer(head_unit::run(&command)),
        Command::Settings { change } => answer(settings::run(change.as_ref())),
        Command::Mcp(sdk) => match mcp::run(&sdk) {
            Ok(()) => ExitCode::SUCCESS,
            // Only its protocol belongs on stdout.
            Err(error) => fail(Stream::Stderr, &error),
        },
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

fn availability<T>(found: Result<T>) -> Value {
    let problem = found.err();
    json!({
        "available": problem.is_none(),
        "reason": problem.map(|error| error.message),
    })
}

fn capabilities() -> Value {
    let host = Host::from_process();
    json!({
        "platform": platform(),
        "commands": args::command_names(),
        "leases": lease::capability(),
        // Frames, labels and copies of half the size.
        "framing": availability(Helper::locate(&host)),
        "mirroring": availability(Scrcpy::locate(&host)),
        "droidsim": availability(DroidSim::locate(&host)),
        "recording": availability(Scrcpy::locate(&host)),
    })
}
