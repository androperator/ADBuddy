//! Runs `adbuddy head-unit`. Elsewhere than on a Mac, nothing would keep the head unit from
//! watching the keyboard and the mouse.

use adbuddy_core::Result;
use serde_json::Value;

use crate::args::HeadUnit;

#[cfg(not(target_os = "macos"))]
pub fn run(_: &HeadUnit) -> Result<Value> {
    let message = "The head unit commands work only on macOS.";
    Err(adbuddy_core::Error::new(adbuddy_core::Code::Usage, message))
}

#[cfg(target_os = "macos")]
pub fn run(command: &HeadUnit) -> Result<Value> {
    mac::run(command)
}

#[cfg(target_os = "macos")]
mod mac {
    use std::time::{Duration, Instant};

    use adbuddy_core::adb::{Adb, Choice, Session};
    use adbuddy_core::head_unit::{self, Finished, HeadUnit as Program, Page};
    use adbuddy_core::host::Host;
    use adbuddy_core::{Code, Error, Result, screenshot};
    use serde_json::{Value, json};

    use crate::args::{AdbOptions, ChangeOptions, HeadUnit, HeadUnitPage};
    use crate::target::{self, Prepared};
    use crate::{cancel_on_signal, choice, mirror, reply};

    const STATUS_LIMIT: Duration = Duration::from_secs(15);
    const INSTALL_LIMIT: Duration = Duration::from_secs(10 * 60);

    pub fn run(command: &HeadUnit) -> Result<Value> {
        match command {
            HeadUnit::Status {
                device,
                transport_id,
                adb,
            } => status(device.as_deref(), transport_id.as_deref(), adb),
            HeadUnit::Install {
                accept_licenses,
                tools,
            } => {
                let choice = Choice {
                    sdk: tools.sdk.clone(),
                    ..Choice::default()
                };
                let session = Session {
                    deadline: Instant::now() + tools.timeout.unwrap_or(INSTALL_LIMIT),
                    cancel: cancel_on_signal()?,
                };
                let host = Host::from_process();
                let installed = head_unit::install(&choice, &host, *accept_licenses, session)?;
                Ok(json!(installed))
            }
            HeadUnit::Open { page, target } => {
                let prepared = prepare(target)?;
                let (page, name) = match page {
                    HeadUnitPage::Settings => (Page::Settings, "settings"),
                    HeadUnitPage::Store => (Page::Store, "store"),
                };
                head_unit::open(&prepared.adb, &prepared.device, page, prepared.session())?;
                Ok(json!({ "opened": name }))
            }
            HeadUnit::Start(target) => start(target),
        }
    }

    fn prepare(target: &ChangeOptions) -> Result<Prepared> {
        let droidsim = "DroidSim has no Android Auto.";
        let prepared = target::prepare(&target.sdk, &target.device, droidsim)?;
        prepared.allow_change(&target.lease)?;
        Ok(prepared)
    }

    fn status(
        serial: Option<&str>,
        transport_id: Option<&str>,
        options: &AdbOptions,
    ) -> Result<Value> {
        let host = Host::from_process();
        let choice = choice(&options.sdk);
        let program = match Program::locate(&choice, &host) {
            Ok(found) => Some(found.program().to_string_lossy().into_owned()),
            Err(error) if error.code == Code::HeadUnitNotInstalled => None,
            Err(error) => return Err(error),
        };
        // Without a device there is no need for adb.
        let app = match serial {
            None => None,
            Some(serial) => {
                let adb = Adb::locate(&choice, &host)?;
                let session = Session {
                    deadline: Instant::now() + options.timeout.unwrap_or(STATUS_LIMIT),
                    cancel: cancel_on_signal()?,
                };
                let device = screenshot::find_device(&adb, Some(serial), transport_id, session)?;
                Some(head_unit::app(&adb, &device, session)?)
            }
        };
        Ok(json!({ "installed": program.is_some(), "executable": program, "androidAuto": app }))
    }

    fn start(target: &ChangeOptions) -> Result<Value> {
        let unit = Program::locate(&choice(&target.sdk), &Host::from_process())?;
        unit.check_protection()?;
        let prepared = prepare(target)?;
        let shown = prepared.device_data();
        let Finished { ended, warning } =
            unit.run(&prepared.adb, &prepared.device, prepared.cancel, |pid| {
                reply::tell("started", json!({ "device": shown, "pid": pid })).is_ok()
            })?;
        let warning =
            warning.map(|it: Error| json!({ "code": "TUNNEL_LEFT", "message": it.message }));
        Ok(json!({ "ended": mirror::name(ended), "warning": warning }))
    }
}
