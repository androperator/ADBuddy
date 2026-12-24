//! Finds, starts, stops, clears and removes apps, and opens links.

use serde_json::Value;

use crate::adb::{self, Adb, Session, quoted};
use crate::catalog;
use crate::devices::Device;
use crate::process::{Ending, Output};
use crate::{Code, Error, Result};

/// Room for all that a device says about its activities.
const OUTPUT_LIMIT: usize = 16 * 1024 * 1024;
/// How much of what adb said is kept in an error.
const OUTPUT_KEPT: usize = 4_000;

/// What can be done to an app. Each is one command to the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Stop,
    Clear,
    Start,
    Uninstall,
}

impl Step {
    pub fn name(self) -> &'static str {
        match self {
            Step::Stop => "stop",
            Step::Clear => "clear",
            Step::Start => "start",
            Step::Uninstall => "uninstall",
        }
    }

    fn failure(self) -> &'static str {
        match self {
            Step::Stop => "could not be stopped",
            Step::Clear => "still has its data",
            Step::Start => "could not be started",
            Step::Uninstall => "could not be uninstalled",
        }
    }
}

/// Whether Android would take this for an app's name. It is safe in a device's shell then.
pub fn is_package(text: &str) -> bool {
    text.len() <= 255
        && text.starts_with(|first: char| first.is_ascii_alphabetic())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._".contains(&byte))
}

/// The link without blanks around it, or `None` if no app could open it.
pub fn link(text: &str) -> Option<&str> {
    let link = text.trim();
    if link.contains(|it: char| it.is_whitespace() || it.is_control()) {
        return None;
    }
    let (scheme, rest) = link.split_once(':')?;
    let is_scheme = scheme.starts_with(|first: char| first.is_ascii_alphabetic())
        && scheme
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"+-.".contains(&byte));
    if !is_scheme || rest.is_empty() {
        return None;
    }
    if ["http", "https"]
        .iter()
        .any(|it| scheme.eq_ignore_ascii_case(it))
    {
        let host = rest.strip_prefix("//")?.split(['/', '?', '#']).next()?;
        let host = host.rsplit('@').next()?;
        if host.is_empty() || host.starts_with(':') {
            return None;
        }
    }
    Some(link)
}

/// The app that is in front.
pub fn foreground(adb: &Adb, device: &Device, session: Session) -> Result<String> {
    let [how, whom] = adb::target(device.transport_id.as_deref(), &device.serial);
    let asked = [how, whom, "shell", "dumpsys activity activities"];
    let output = adb.run(&asked, OUTPUT_LIMIT, session)?;
    if !output.succeeded() {
        let error = adb::gone(&output, device)
            .unwrap_or_else(|| adb::failure_with(output.ending, &output.stderr));
        return Err(error);
    }
    let activities = String::from_utf8_lossy(&output.stdout);
    front(&activities).map(str::to_owned).ok_or_else(|| {
        let message = format!("Could not tell which app is in front on {}.", device.serial);
        Error::new(Code::NoForegroundApp, message)
    })
}

/// Android 6 to 16 write one of these before the activity in front.
fn front(activities: &str) -> Option<&str> {
    // The first is also the end of `mResumedActivity:`.
    const MARKS: [&str; 3] = ["ResumedActivity:", "topResumedActivity=", "mFocusedApp="];
    activities.lines().find_map(|line| {
        let start = MARKS.iter().filter_map(|mark| line.find(mark)).min()?;
        // ActivityRecord{1a2b3c u0 com.example/.MainActivity t12}
        line[start..].split(' ').skip(1).find_map(|word| {
            let (package, _) = word.split_once('/')?;
            is_package(package).then_some(package)
        })
    })
}

/// Does `steps` in order, and stops at the first that fails.
pub fn perform(
    adb: &Adb,
    device: &Device,
    package: &str,
    steps: &[Step],
    session: Session,
) -> Result<()> {
    for (index, step) in steps.iter().enumerate() {
        take(adb, device, package, *step, session).map_err(|error| {
            let done: Vec<Value> = steps[..index].iter().map(|it| it.name().into()).collect();
            error
                .with("package", package)
                .with("step", step.name())
                .with("done", done)
        })?;
    }
    Ok(())
}

fn take(adb: &Adb, device: &Device, package: &str, step: Step, session: Session) -> Result<()> {
    let app = quoted(package);
    let command = match step {
        Step::Stop => format!("am force-stop {app}"),
        Step::Clear => format!("pm clear {app}"),
        Step::Start => format!("monkey -p {app} -c android.intent.category.LAUNCHER 1"),
        Step::Uninstall => String::new(),
    };
    let what = match step {
        // adb looks after what older devices need.
        Step::Uninstall => ["uninstall", package],
        _ => ["shell", &command],
    };
    let output = change(adb, device, &what, session)?;
    let said = String::from_utf8_lossy(&output.stdout);
    let mut lines = said.lines().map(str::trim);
    let worked = output.succeeded()
        && match step {
            Step::Clear | Step::Uninstall => lines.any(|line| line == "Success"),
            // Android 6 and older end with 0 whatever happens.
            Step::Start => !lines.any(|line| line.starts_with("** No activities found")),
            Step::Stop => true,
        };
    if worked {
        return Ok(());
    }
    let message = format!("{package} on {} {}.", device.serial, step.failure());
    Err(with_output(
        Error::new(Code::AppActionFailed, message),
        &output,
    ))
}

/// Opens a link in `package`, or in the app that Android chooses.
pub fn open_link(
    adb: &Adb,
    device: &Device,
    link: &str,
    package: Option<&str>,
    session: Session,
) -> Result<()> {
    let mut intent = format!("-W -a android.intent.action.VIEW -d {}", quoted(link));
    if let Some(package) = package {
        intent += &format!(" -p {}", quoted(package));
    }
    start_activity(adb, device, &intent, session)
}

/// Runs `am start`. Whatever is not fixed in `intent` must be [`quoted`].
pub(crate) fn start_activity(
    adb: &Adb,
    device: &Device,
    intent: &str,
    session: Session,
) -> Result<()> {
    let command = format!("am start {intent}");
    let output = change(adb, device, &["shell", &command], session)?;
    let said = catalog::text(&output);
    // Android 13 and older end with 0 even if nothing was opened. What it starts comes first,
    // with the whole link, so only the start of a line counts.
    let complaint = said.lines().map(str::trim).find(|line| {
        [
            "Error:",
            "Error type",
            "Exception",
            "Security exception",
            "java.lang.",
        ]
        .iter()
        .any(|start| line.starts_with(start))
    });
    if output.succeeded() && complaint.is_none() {
        return Ok(());
    }
    let message = format!("Nothing was opened on {}.", device.serial);
    Err(with_output(Error::new(Code::OpenFailed, message), &output))
}

/// Runs an adb command that changes the device. If it is not known how that ended, the error
/// says so in `outcome`.
pub(crate) fn change(
    adb: &Adb,
    device: &Device,
    what: &[&str],
    session: Session,
) -> Result<Output> {
    if session.cancel.is_requested() {
        return Err(Error::new(Code::Canceled, "Canceled."));
    }
    let [how, whom] = adb::target(device.transport_id.as_deref(), &device.serial);
    let mut command = adb.command(&[&[how, whom], what].concat());
    // This way of installing begins before the whole app is there, and leaves more behind if
    // it is cut off.
    command.env("ADB_INSTALL_DEFAULT_INCREMENTAL", "0");
    let output = adb.run_command(&mut command, OUTPUT_LIMIT, session)?;
    let mut error = match output.ending {
        Ending::Canceled | Ending::TimedOut => adb::failure(output.ending, Code::AdbFailed),
        _ => match adb::gone(&output, device) {
            Some(error) => error,
            None => return Ok(output),
        },
    };
    error.message += " The device may have done it anyway.";
    Err(with_output(error, &output).with("outcome", "unknown"))
}

/// Adds the end of what adb said, where the reason is.
pub(crate) fn with_output(error: Error, output: &Output) -> Error {
    let said = catalog::text(output);
    let said = said.trim();
    let skipped = said.chars().count().saturating_sub(OUTPUT_KEPT);
    match said.chars().skip(skipped).collect::<String>().as_str() {
        "" => error,
        said => error.with("adbOutput", said),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_only_names_that_android_has() {
        for name in ["com.example", "android", "com.Example_1.app2"] {
            assert!(is_package(name), "{name}");
        }
        let long = "a".repeat(256);
        for name in ["", "-r", "1a", ".a", "a;b", "a b", "a'b", "a/b", "é", &long] {
            assert!(!is_package(name), "{name}");
        }
    }

    #[test]
    fn takes_only_links_that_can_be_opened() {
        for text in [
            "https://a.example/?x=1&y=$(id)#z",
            "HTTP://u:p@[::1]:80",
            "app:x",
            "my-app+1.x://é/'\"`",
            " \nmarket://details?id=a\t",
        ] {
            assert_eq!(link(text), Some(text.trim()));
        }
        for text in [
            "",
            "a.example",
            "/a:b",
            "-a:b",
            "1a:b",
            "app:",
            "https://",
            "https:///path",
            "http:a.example",
            "http://:80/",
            "https://u@/",
            "app://a b",
            "app://a\nb",
            "app://a\u{7}b",
            "app://a\u{a0}b",
        ] {
            assert_eq!(link(text), None, "{text:?}");
        }
    }

    #[test]
    fn finds_the_app_in_front() {
        for (activities, package) in [
            (
                "  mResumedActivity: ActivityRecord{1a u0 com.a/.Main t12}",
                Some("com.a"),
            ),
            (
                "  topResumedActivity=ActivityRecord{1a u0 com.b/com.x.Main t12}",
                Some("com.b"),
            ),
            (
                "  ResumedActivity: ActivityRecord{1a u0 com.c/.Main t12}",
                Some("com.c"),
            ),
            (
                "  mFocusedApp=null\n  mFocusedApp=AppWindowToken{1 token=Token{2 \
                 ActivityRecord{3 u0 com.d/.Main t4}}}",
                Some("com.d"),
            ),
            // It is an earlier line that counts, and never one without a mark.
            (
                "Hist #0: ActivityRecord{1 u0 com.old/.Main t1}\n mResumedActivity: \
                 ActivityRecord{1 u0 com.a/.Main t1}\n mFocusedApp=ActivityRecord{1 u0 com.b/.M t2}",
                Some("com.a"),
            ),
            ("  mResumedActivity: null", None),
            ("  mFocusedApp=ActivityRecord{1 u0 a;b/.Main t1}", None),
            ("", None),
        ] {
            assert_eq!(front(activities), package, "{activities}");
        }
    }
}
