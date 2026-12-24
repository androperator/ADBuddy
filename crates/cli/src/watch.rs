//! `adbuddy devices --watch`.

use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

use adbuddy_core::adb::Adb;
use adbuddy_core::host::Host;
use adbuddy_core::process::Cancel;
use adbuddy_core::watch::{self, Update};
use adbuddy_core::{Code, Error, Result};
use serde_json::json;

use crate::args::SdkOptions;
use crate::input;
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
    input::cancel_when_closed(cancel, || INPUT_CLOSED.store(true, Ordering::SeqCst));
    Ok((adb, cancel))
}
