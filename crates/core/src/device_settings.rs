//! Changes a few of a device's settings, and makes sure of them where Android says enough.

use crate::adb::{Adb, Session};
use crate::apps;
use crate::devices::Device;
use crate::{Code, Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    DarkTheme(Theme),
    Navigation(Navigation),
    /// The outlines of everything on the screen.
    LayoutBounds(bool),
    /// How long each frame took to draw.
    GpuBars(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    On,
    Off,
    /// Whichever it is not.
    Toggle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Navigation {
    Gestures,
    Buttons,
}

/// Which part of a change failed.
#[derive(Clone, Copy)]
enum Step {
    Read,
    Unsupported,
    Set,
    Verify,
    Refresh,
}

impl Setting {
    pub fn name(self) -> &'static str {
        match self {
            Setting::DarkTheme(_) => "dark-theme",
            Setting::Navigation(_) => "navigation",
            Setting::LayoutBounds(_) => "layout-bounds",
            Setting::GpuBars(_) => "gpu-bars",
        }
    }
}

fn on_off(is_on: bool) -> &'static str {
    if is_on { "on" } else { "off" }
}

/// Returns what the setting is now.
pub fn apply(
    adb: &Adb,
    device: &Device,
    setting: Setting,
    session: Session,
) -> Result<&'static str> {
    let change = Change {
        adb,
        device,
        setting,
        session,
    };
    match setting {
        Setting::DarkTheme(theme) => change.theme(theme),
        Setting::Navigation(navigation) => change.navigation(navigation),
        Setting::LayoutBounds(is_on) => {
            change.property("debug.layout", if is_on { "true" } else { "false" })?;
            Ok(on_off(is_on))
        }
        Setting::GpuBars(is_on) => {
            let value = if is_on { "visual_bars" } else { "false" };
            change.property("debug.hwui.profile", value)?;
            Ok(on_off(is_on))
        }
    }
}

pub fn open(adb: &Adb, device: &Device, session: Session) -> Result<()> {
    let intent = "-W -a android.settings.SETTINGS";
    apps::start_activity(adb, device, intent, apps::nothing_opened(device), session)
}

struct Change<'a> {
    adb: &'a Adb,
    device: &'a Device,
    setting: Setting,
    session: Session<'a>,
}

impl Change<'_> {
    fn theme(&self, theme: Theme) -> Result<&'static str> {
        let is_on = match theme {
            Theme::On => true,
            Theme::Off => false,
            Theme::Toggle => {
                let said = self.ask(Step::Read, "dumpsys uimode")?;
                let has = |word| said.split_whitespace().any(|it| it == word);
                if has("mComputedNightMode=true") {
                    false
                } else if has("mComputedNightMode=false") {
                    true
                } else {
                    let message = "The device does not say whether its theme is dark.";
                    return Err(self.failed(Step::Read, message));
                }
            }
        };
        let night = if is_on { "yes" } else { "no" };
        // It says what the theme is then. Android 7 and older cannot do it and end with 0.
        self.set(
            &format!("cmd uimode night {night}"),
            Some(&format!("Night mode: {night}")),
        )?;
        Ok(on_off(is_on))
    }

    fn navigation(&self, navigation: Navigation) -> Result<&'static str> {
        let (value, overlay) = match navigation {
            Navigation::Gestures => ("gestures", "gestural"),
            Navigation::Buttons => ("buttons", "threebutton"),
        };
        let overlay = format!("com.android.internal.systemui.navbar.{overlay}");
        // All of them: what a name after it means differs between versions of Android.
        let list = "cmd overlay list --user current";
        let is_listed = |said: &str, sign: &str| {
            let line = format!("{sign} {overlay}");
            said.lines().any(|it| it.trim() == line)
        };
        let said = self.ask(Step::Read, list)?;
        if !is_listed(&said, "[ ]") && !is_listed(&said, "[x]") {
            let message = "This device does not have that kind of navigation.";
            return Err(self.failed(Step::Unsupported, message));
        }
        self.set(
            &format!("cmd overlay enable-exclusive --user current --category {overlay}"),
            None,
        )?;
        if !is_listed(&self.ask(Step::Verify, list)?, "[x]") {
            let message = "Android did not switch to that kind of navigation.";
            return Err(self.failed(Step::Verify, message));
        }
        Ok(value)
    }

    fn property(&self, name: &str, value: &str) -> Result<()> {
        self.set(&format!("setprop {name} {value}"), None)?;
        // Has Android tell all running apps that a property changed ('_SPR').
        let command = "service call activity 1599295570";
        let told = apps::shell(self.adb, self.device, command, self.session)
            .map_err(|error| self.at(Step::Refresh, error))?;
        // There is nothing in the answer, which versions of Android say differently.
        let empty = [
            "Result: Parcel(NULL)",
            "Result: Parcel(Error: 0xffffffffffffffb6 \"Not a data message\")",
            // On 32-bit Android.
            "Result: Parcel(Error: 0xffffffb6 \"Not a data message\")",
        ];
        if told.has_line(&empty) {
            return Ok(());
        }
        let message = "The setting is saved, but running apps were not told. Restart an app to \
                       see it there.";
        let error = self.failed(Step::Refresh, message);
        Err(told.explain(error))
    }

    /// Asks the device without changing it.
    fn ask(&self, step: Step, command: &str) -> Result<String> {
        self.adb
            .ask(self.device, command, self.session)
            .map_err(|error| self.at(step, error))
    }

    /// `proof` is a line that says that it is done, if there is one.
    fn set(&self, command: &str, proof: Option<&str>) -> Result<()> {
        let refused = Error::new(
            Code::DeviceSettingFailed,
            "The setting could not be changed.",
        );
        apps::shell(self.adb, self.device, command, self.session)
            .and_then(|answer| answer.judge(proof, refused))
            .map_err(|error| self.at(Step::Set, error))
    }

    fn failed(&self, step: Step, message: &str) -> Error {
        self.at(step, Error::new(Code::DeviceSettingFailed, message))
    }

    fn at(&self, step: Step, error: Error) -> Error {
        let (name, changed) = match step {
            Step::Read => ("read", Some(false)),
            Step::Unsupported => ("unsupported", Some(false)),
            // Once it began, only a refusal says that nothing happened.
            Step::Set if error.details.contains_key("outcome") => ("set", None),
            Step::Set => ("set", Some(false)),
            Step::Verify => ("verify", None),
            Step::Refresh => ("refresh", Some(true)),
        };
        let mut error = error;
        // What went wrong is that the device could not be asked, after it was changed.
        let is_interrupted = error.code != Code::DeviceSettingFailed;
        if is_interrupted && matches!(step, Step::Verify | Step::Refresh) {
            error.message += match step {
                Step::Verify => " The change was sent, but could not be confirmed.",
                _ => " The setting is saved, but running apps may not know of it.",
            };
            error = error.with("outcome", "unknown");
        }
        if error.code == Code::AdbFailed {
            error.code = Code::DeviceSettingFailed;
        }
        error
            .with("setting", self.setting.name())
            .with("step", name)
            .with("changed", changed)
    }
}
