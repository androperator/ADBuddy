//! What `mirror` and `record` do before they start scrcpy.

use std::time::{Duration, Instant};

use adbuddy_core::adb::{Adb, Session};
use adbuddy_core::devices::{self, Device, Kind};
use adbuddy_core::host::Host;
use adbuddy_core::mirror::Scrcpy;
use adbuddy_core::process::Cancel;
use adbuddy_core::{Code, Error, Result, screenshot};
use serde_json::{Value, json};

use crate::args::{LeaseUse, SdkOptions};
use crate::{cancel_on_signal, choice, input, lease};

/// For finding the device. Asking for its lease has a time limit of its own.
const PREPARING: Duration = Duration::from_secs(15);

pub struct Prepared {
    pub scrcpy: Scrcpy,
    pub adb: Adb,
    pub device: Device,
    /// Requested by a signal, or when a pipe that is the input closes.
    pub cancel: &'static Cancel,
    host: Host,
}

/// Finds the programs and the device. `droidsim` says why DroidSim is refused.
pub fn prepare(sdk: &SdkOptions, serial: Option<&str>, droidsim: &str) -> Result<Prepared> {
    let host = Host::from_process();
    let scrcpy = Scrcpy::locate(&host)?;
    let adb = Adb::locate(&choice(sdk), &host)?;
    let cancel = cancel_on_signal()?;
    if input::can_close() {
        input::cancel_when_closed(cancel, || {});
    }
    let session = Session {
        deadline: Instant::now() + PREPARING,
        cancel,
    };
    let inherited = host
        .var("ANDROID_SERIAL")
        .map(|serial| serial.to_string_lossy().trim().to_owned());
    let mut device = screenshot::find_device(&adb, serial.or(inherited.as_deref()), session)?;
    if device.kind == Kind::DroidSim {
        return Err(Error::new(Code::UnsupportedDevice, droidsim).with("serial", device.serial));
    }
    devices::identify_one(&mut device, &adb, session)?;
    Ok(Prepared {
        scrcpy,
        adb,
        device,
        cancel,
        host,
    })
}

impl Prepared {
    /// For asking the device something.
    pub fn session(&self) -> Session<'_> {
        Session {
            deadline: Instant::now() + PREPARING,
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
