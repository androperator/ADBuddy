//! Installs an APK, and finds out what opens it.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crate::adb::{self, Adb, Choice, Session, quoted};
use crate::apps;
use crate::catalog;
use crate::devices::Device;
use crate::host::Host;
use crate::{Code, Error, Result, sdk};

/// Reading an APK takes a moment. The installation should not wait for more.
const READING: Duration = Duration::from_secs(30);

/// What an APK shows when it is opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub package: String,
    pub activity: String,
}

/// Makes the path absolute, so that adb cannot take it for an option.
pub fn check_file(file: &Path) -> Result<PathBuf> {
    let file = adb::absolute(file);
    let is_apk = file
        .extension()
        .is_some_and(|it| it.eq_ignore_ascii_case("apk"));
    // Opening it is the only sure way to know that it can be read.
    if is_apk && file.is_file() && File::open(&file).is_ok() {
        return Ok(file);
    }
    let shown = file.to_string_lossy();
    let message = format!("{shown} is not a readable .apk file.");
    Err(Error::new(Code::ApkInvalid, message).with("file", shown))
}

/// Asks the SDK's `aapt2`.
pub fn target(file: &Path, adb: &Adb, choice: &Choice, host: &Host, s: Session) -> Result<Target> {
    // The SDK that adb is in comes before others.
    let choice = Choice {
        adb: Some(adb.path.clone()),
        sdk: choice.sdk.clone(),
    };
    let (package, said) = read(file, &choice, host, s)?;
    let activity = name_in(&said, "launchable-activity:")
        .filter(|it| !it.contains(|it: char| it.is_whitespace() || it.is_control()));
    match activity {
        Some(activity) => Ok(Target {
            package,
            activity: activity.into(),
        }),
        None => Err(Error::new(
            Code::ApkNotLaunchable,
            "This APK does not declare a launchable activity.",
        )),
    }
}

/// The package in an APK, and all that `aapt2` says about it.
pub(crate) fn read(
    file: &Path,
    choice: &Choice,
    host: &Host,
    s: Session,
) -> Result<(String, String)> {
    let aapt2 = sdk::build_tool("aapt2", choice, host)?;
    let session = Session {
        deadline: s.deadline.min(Instant::now() + READING),
        ..s
    };
    let mut command = Command::new(aapt2);
    let output = catalog::run(command.args(["dump", "badging"]).arg(file), None, session)?;
    let said = String::from_utf8_lossy(&output.stdout).into_owned();
    let package = name_in(&said, "package:").filter(|it| apps::is_package(it));
    match package.filter(|_| output.succeeded()) {
        Some(package) => Ok((package.into(), said)),
        None => {
            let shown = file.to_string_lossy();
            let error = Error::new(Code::ApkInvalid, format!("aapt2 could not read {shown}."));
            Err(error.with("file", shown))
        }
    }
}

/// `package: name='com.example' versionCode='1'`
fn name_in<'a>(badging: &'a str, line: &str) -> Option<&'a str> {
    let rest = badging
        .lines()
        .find_map(|it| it.trim().strip_prefix(line))?;
    let (_, value) = rest.split_once(" name='")?;
    let (name, _) = value.split_once('\'')?;
    Some(name).filter(|name| !name.is_empty())
}

/// Installs `file`, which [`check_file`] returned, or updates the app that is there.
pub fn install(adb: &Adb, device: &Device, file: &Path, session: Session) -> Result<()> {
    let Some(path) = file.to_str() else {
        // It would arrive as another name.
        let shown = file.to_string_lossy();
        let message = format!("{shown} has a name that is no text. Rename the file.");
        return Err(Error::new(Code::ApkInvalid, message).with("file", shown));
    };
    // Newer versions of adb write the file's name before the reason, and it can hold any text.
    let reason = |said: &str| reason(&said.replace(path, "")).map(str::to_owned);
    let result = apps::change(adb, device, &["install", "-r", path], session);
    let output = match result {
        Ok(output) => output,
        Err(error) => {
            // The device's answer may have come just before the end.
            let said = error.details.get("adbOutput").and_then(|it| it.as_str());
            return Err(match said.and_then(reason) {
                Some(reason) => refused(device, &reason).with("adbOutput", said),
                None => error,
            });
        }
    };
    let said = catalog::text(&output);
    match reason(&said) {
        Some(reason) => Err(apps::with_output(refused(device, &reason), &output)),
        None if output.succeeded() && said.lines().any(|line| line.trim() == "Success") => Ok(()),
        None => {
            let message = format!("{} did not say that the app was installed.", device.serial);
            let error = Error::new(Code::InstallFailed, message).with("reason", None::<String>);
            Err(apps::with_output(error, &output).with("outcome", "unknown"))
        }
    }
}

fn refused(device: &Device, reason: &str) -> Error {
    let message = format!("{} refused the app: {reason}.", device.serial);
    Error::new(Code::InstallFailed, message).with("reason", reason)
}

/// Why the device refused, as in `Failure [INSTALL_FAILED_OLDER_SDK: Requires …]`. Newer
/// versions of adb write the file's name before that, which can hold any text.
fn reason(said: &str) -> Option<&str> {
    let line = said.lines().map(str::trim).find(|line| {
        ["Failure [", "adb: failed to install ", "Failed to install "]
            .iter()
            .any(|start| line.starts_with(start))
    })?;
    let (_, reason) = line.rsplit_once("Failure [")?;
    let end = reason.find(|it: char| !(it.is_ascii_alphanumeric() || it == '_'));
    Some(&reason[..end.unwrap_or(reason.len())]).filter(|reason| !reason.is_empty())
}

pub fn open(adb: &Adb, device: &Device, target: &Target, session: Session) -> Result<()> {
    let component = format!("{}/{}", target.package, target.activity);
    let intent = format!("-W -n {}", quoted(&component));
    let message = format!("Android could not open {}.", target.package);
    let error = Error::new(Code::OpenFailed, message);
    apps::start_activity(adb, device, &intent, error, session)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_aapt2_says() {
        let badging = "package: name='com.example' versionCode='1' versionName='1'\n\
            application-label:'It''s'\nlaunchable-activity: name='com.example.A$B'  label='x'\n";
        assert_eq!(name_in(badging, "package:"), Some("com.example"));
        assert_eq!(
            name_in(badging, "launchable-activity:"),
            Some("com.example.A$B")
        );
        assert_eq!(name_in("package: versionName='1'", "package:"), None);
        assert_eq!(name_in("package: name=''", "package:"), None);
    }

    #[test]
    fn reads_why_a_device_refused() {
        for (said, expected) in [
            // adb 37 with Android 7 and newer.
            (
                "Performing Streamed Install\n\nadb: failed to install /w/a.apk: Failure \
                 [INSTALL_FAILED_VERSION_DOWNGRADE: Downgrade detected: a [b]]",
                Some("INSTALL_FAILED_VERSION_DOWNGRADE"),
            ),
            (
                "adb: failed to install /Failure [X]/a.apk: Failure [INSTALL_FAILED_OLDER_SDK]",
                Some("INSTALL_FAILED_OLDER_SDK"),
            ),
            // Older devices.
            (
                "\tpkg: /data/local/tmp/a.apk\nFailure [INSTALL_FAILED_DEXOPT]\r\n",
                Some("INSTALL_FAILED_DEXOPT"),
            ),
            // adb of the time of Android 7.
            (
                "Failed to install /w/a.apk: Failure [INSTALL_FAILED_OLDER_SDK]",
                Some("INSTALL_FAILED_OLDER_SDK"),
            ),
            ("/w/Failure [X].apk: 1 file pushed.\nSuccess", None),
            ("Failure [", None),
            ("Success", None),
        ] {
            assert_eq!(reason(said), expected, "{said}");
        }
    }
}
