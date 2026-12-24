//! `adbuddy devices --watch`.

use std::io::{ErrorKind, IsTerminal, Read};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use adbuddy_core::adb::Adb;
use adbuddy_core::host::Host;
use adbuddy_core::process::Cancel;
use adbuddy_core::watch::{self, Update};
use adbuddy_core::{Code, Error, Result};
use serde_json::json;

use crate::args::SdkOptions;
use crate::reply::{self, Stream};

static INPUT_CLOSED: AtomicBool = AtomicBool::new(false);

pub fn run(options: &SdkOptions) -> ExitCode {
    let (adb, cancel) = match prepare(options) {
        Ok(prepared) => prepared,
        Err(error) => return reply::fail(Stream::Stdout, &error),
    };
    let watched = watch::watch(&adb, cancel, |update| match update {
        Update::Devices(devices) => {
            reply::tell("devices", json!({ "adb": adb, "devices": devices }))
        }
        Update::Unavailable(error) => reply::tell_error("unavailable", error),
    });
    if watched.is_err() {
        // A last line would not be read either.
        return ExitCode::FAILURE;
    }
    if INPUT_CLOSED.load(Ordering::SeqCst) {
        return reply::succeed(Stream::Stdout, json!({ "ended": "inputClosed" }), None);
    }
    reply::fail(Stream::Stdout, &Error::new(Code::Canceled, "Canceled."))
}

fn prepare(options: &SdkOptions) -> Result<(Adb, &'static Cancel)> {
    let adb = Adb::locate(&crate::choice(options), &Host::from_process())?;
    let cancel = crate::cancel_on_signal()?;
    // Reading from a terminal would stop a background job, and people have Ctrl-C.
    if !std::io::stdin().is_terminal() {
        std::thread::spawn(|| {
            wait_until_input_closes();
            INPUT_CLOSED.store(true, Ordering::SeqCst);
            cancel.request();
        });
    }
    Ok((adb, cancel))
}

/// The input of a program that was started by an app closes when the app ends, however it does.
fn wait_until_input_closes() {
    let mut input = std::io::stdin().lock();
    let mut ignored = [0; 1024];
    loop {
        match input.read(&mut ignored) {
            Ok(0) => return,
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            // Whoever shares the input made it nonblocking.
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(_) => return,
        }
    }
}
