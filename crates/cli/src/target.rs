//! What the commands that use one device do before they start.

use std::time::{Duration, Instant};

use adbuddy_core::adb::{Adb, Session};
use adbuddy_core::devices::{self, Device, Kind};
use adbuddy_core::host::Host;
use adbuddy_core::process::Cancel;
use adbuddy_core::{Code, Error, Result, screenshot};
use serde_json::{Value, json};

use crate::args::{DeviceChoice, LeaseUse, SdkOptions};
use crate::{cancel_on_signal, choice, input, lease};

/// For finding the device. Asking for its lease has a time limit of its own.
const PREPARING: Duration = Duration::from_secs(15);

pub struct Prepared {
    pub adb: Adb,
    pub device: Device,
    /// Requested by a signal, and for [`prepare`] when a pipe that is the input closes.
    pub cancel: &'static Cancel,
    pub host: Host,
}

/// As [`find`], for what goes on until its input is closed.
pub fn prepare(sdk: &SdkOptions, which: &DeviceChoice, droidsim: &str) -> Result<Prepared> {
    let cancel = cancel_on_signal()?;
    if input::can_close() {
        input::cancel_when_closed(cancel, || {});
    }
    find_with(cancel, sdk, which, Some(droidsim))
}

/// Finds adb and the device. `droidsim` says why DroidSim is refused.
pub fn find(sdk: &SdkOptions, which: &DeviceChoice, droidsim: &str) -> Result<Prepared> {
    find_with(cancel_on_signal()?, sdk, which, Some(droidsim))
}

/// As [`find`], for what works with DroidSim too.
pub fn find_any(sdk: &SdkOptions, which: &DeviceChoice) -> Result<Prepared> {
    find_with(cancel_on_signal()?, sdk, which, None)
}

fn find_with(
    cancel: &'static Cancel,
    sdk: &SdkOptions,
    which: &DeviceChoice,
    droidsim: Option<&str>,
) -> Result<Prepared> {
    let host = Host::from_process();
    let adb = Adb::locate(&choice(sdk), &host)?;
    let session = Session {
        deadline: Instant::now() + PREPARING,
        cancel,
    };
    let inherited = host
        .var("ANDROID_SERIAL")
        .map(|serial| serial.to_string_lossy().trim().to_owned());
    let mut device = {
        let serial = which.device.as_deref().or(inherited.as_deref());
        screenshot::find_device(&adb, serial, which.transport_id.as_deref(), session)?
    };
    if let (Kind::DroidSim, Some(droidsim)) = (device.kind, droidsim) {
        return Err(Error::new(Code::UnsupportedDevice, droidsim).with("serial", device.serial));
    }
    devices::identify_one(&mut device, &adb, session)?;
    Ok(Prepared {
        adb,
        device,
        cancel,
        host,
    })
}

impl Prepared {
    /// For asking the device something.
    pub fn session(&self) -> Session<'_> {
        self.session_of(PREPARING)
    }

    pub fn session_of(&self, limit: Duration) -> Session<'_> {
        Session {
            deadline: Instant::now() + limit,
            cancel: self.cancel,
        }
    }

    pub fn allow_change(&self, lease: &LeaseUse) -> Result<()> {
        let serial = &self.device.serial;
        lease::allow_change(lease, serial, &self.adb, &self.host, self.cancel)
    }

    pub fn device_data(&self) -> Value {
        json!({ "serial": self.device.serial, "kind": self.device.kind })
    }
}
