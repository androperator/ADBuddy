//! Runs `adbuddy device`.

use std::time::Duration;

use adbuddy_core::device_settings::{self, Navigation, Setting, Theme};
use adbuddy_core::{Result, device_details};
use serde_json::{Value, json};

use crate::args::{
    ChangeOptions, DeviceCommand, DeviceSetting, NavigationKind, OnOffToggle, Switch,
};
use crate::target;

const DROIDSIM: &str = "DroidSim has no settings. It shows one app, and not a whole device.";
const SHOW: Duration = Duration::from_secs(15);
const CHANGE: Duration = Duration::from_secs(30);

pub fn run(command: &DeviceCommand) -> Result<Value> {
    match command {
        DeviceCommand::Show { device, adb } => {
            let of = target::find_any(&adb.sdk, device.as_deref())?;
            let session = of.session_of(adb.timeout.unwrap_or(SHOW));
            let details = device_details::read(&of.adb, &of.device, &of.host, session)?;
            let mut answer = json!(details);
            answer["device"] = of.device_data();
            Ok(answer)
        }
        DeviceCommand::OpenSettings(options) => {
            let to = prepare(options)?;
            device_settings::open(&to.adb, &to.device, to.session_of(CHANGE))?;
            Ok(json!({ "device": to.device_data() }))
        }
        DeviceCommand::Set(setting) => {
            let (setting, options) = chosen(setting);
            let to = prepare(options)?;
            let session = to.session_of(CHANGE);
            let value = device_settings::apply(&to.adb, &to.device, setting, session)?;
            let device = to.device_data();
            Ok(json!({ "device": device, "setting": setting.name(), "value": value }))
        }
    }
}

fn prepare(options: &ChangeOptions) -> Result<target::Prepared> {
    let to = target::find(&options.sdk, options.device.as_deref(), DROIDSIM)?;
    to.allow_change(&options.lease)?;
    Ok(to)
}

fn chosen(setting: &DeviceSetting) -> (Setting, &ChangeOptions) {
    let is_on = |value: &Switch| matches!(value, Switch::On);
    match setting {
        DeviceSetting::DarkTheme { value, target } => {
            let theme = match value {
                OnOffToggle::On => Theme::On,
                OnOffToggle::Off => Theme::Off,
                OnOffToggle::Toggle => Theme::Toggle,
            };
            (Setting::DarkTheme(theme), target)
        }
        DeviceSetting::Navigation { value, target } => {
            let navigation = match value {
                NavigationKind::Gestures => Navigation::Gestures,
                NavigationKind::Buttons => Navigation::Buttons,
            };
            (Setting::Navigation(navigation), target)
        }
        DeviceSetting::LayoutBounds { value, target } => {
            (Setting::LayoutBounds(is_on(value)), target)
        }
        DeviceSetting::GpuBars { value, target } => (Setting::GpuBars(is_on(value)), target),
    }
}
