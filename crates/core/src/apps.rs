//! Finds, starts, stops, clears and removes apps, and opens links.

use serde_json::Value;
use std::time::Instant;

use crate::adb::{self, Adb, Session, quoted};
use crate::catalog;
use crate::devices::Device;
use crate::process::{Ending, Output};
use crate::{Code, Error, Result};

/// Room for all that a device says about its activities.
const OUTPUT_LIMIT: usize = 16 * 1024 * 1024;
/// How much of what adb said is kept in an error.
const OUTPUT_KEPT: usize = 4_000;

/// What the device's shell prints after a command, followed by the command's status.
const ENDED: &str = "adbuddy:ended:";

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
            Step::Clear => "could not be cleared",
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
    let activities = ask(adb, device, "dumpsys activity activities", session)?;
    front(&activities).map(str::to_owned).ok_or_else(|| {
        let message = format!("Could not tell which app is in front on {}.", device.serial);
        Error::new(Code::NoForegroundApp, message)
    })
}

/// Runs a command in the device's shell that changes nothing.
fn ask(adb: &Adb, device: &Device, command: &str, session: Session) -> Result<String> {
    let [how, whom] = adb::target(device.transport_id.as_deref(), &device.serial);
    let output = adb.run(&[how, whom, "shell", command], OUTPUT_LIMIT, session)?;
    if !output.succeeded() {
        let error = adb::gone(&output, device)
            .unwrap_or_else(|| adb::failure_with(output.ending, &output.stderr));
        return Err(error);
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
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
    let message = format!("{package} on {} {}.", device.serial, step.failure());
    let error = Error::new(Code::AppActionFailed, message);
    // What it says when it has worked, on versions whose status says nothing.
    let (command, proof) = match step {
        Step::Stop => (format!("am force-stop {app}"), None),
        Step::Clear => (format!("pm clear {app}"), Some("Success")),
        Step::Uninstall => (format!("pm uninstall {app}"), Some("Success")),
        Step::Start => {
            // `monkey` could do both at once, but it also turns on that the screen rotates.
            const ICON: &str = "-a android.intent.action.MAIN -c android.intent.category.LAUNCHER";
            let query =
                format!("cmd package query-activities --brief --user current {ICON} -p {app}");
            let said = ask(adb, device, &query, session)?;
            let Some(activity) = icon(&said, package) else {
                let said = said.trim();
                return Err(error.with("adbOutput", said));
            };
            // As launchers do it: a task that is there comes back as it was.
            let activity = quoted(activity);
            (
                format!("am start --user current -f 0x10200000 {ICON} -n {activity}"),
                None,
            )
        }
    };
    shell(adb, device, &command, session)?.judge(proof, error)
}

/// The first activity that has an icon in launchers, from what the package manager lists.
fn icon<'a>(said: &'a str, package: &str) -> Option<&'a str> {
    said.lines().map(str::trim).find(|line| {
        let activity = line.split_once('/').filter(|(owner, _)| *owner == package);
        activity.is_some_and(|(_, name)| !name.is_empty() && !name.contains(char::is_whitespace))
    })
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
    let message = format!("Nothing was opened on {}.", device.serial);
    let error = Error::new(Code::OpenFailed, message);
    start_activity(adb, device, &intent, error, session)
}

/// Runs `am start`. Whatever is not fixed in `intent` must be [`quoted`]. The `error` is for when
/// nothing was opened, or nobody knows.
pub(crate) fn start_activity(
    adb: &Adb,
    device: &Device,
    intent: &str,
    error: Error,
    session: Session,
) -> Result<()> {
    let command = format!("am start {intent}");
    shell(adb, device, &command, session)?.judge(None, error)
}

/// How a command ended that ran to its end.
pub(crate) struct Answer {
    status: i32,
    output: Output,
}

/// How lines start that say that nothing was done. What `am start` opens comes first, with the
/// whole link, so only the start of a line counts.
const REFUSALS: [&str; 14] = [
    "Error:",
    "Error type",
    "Exception",
    "Security exception",
    "java.lang.",
    "Failed to set property",
    "Failure [",
    "Failure - ",
    "No shell command implementation",
    "cmd: Can't find service",
    "/system/bin/sh: ",
    "setprop: ",
    "could not set property",
    "Could not set property",
];

impl Answer {
    /// Whether it is done, which the line `proof` says, if there is one. Android 13 and older end
    /// with 0 even if nothing was opened. If it is neither done nor refused, the error says that
    /// nobody knows. Other lines mean nothing: any program can print a warning first.
    pub fn judge(&self, proof: Option<&str>, error: Error) -> Result<()> {
        let said = catalog::text(&self.output);
        let is_refused = self.has_line(&REFUSALS)
            // All that `pm clear` says.
            || said.lines().any(|line| line.trim() == "Failed")
            || matches!(self.status, 126 | 127);
        let is_proven = proof.map_or(!is_refused, |it| self.has_line(&[it]));
        if self.status == 0 && is_proven {
            Ok(())
        } else if is_refused {
            Err(with_output(error, &self.output))
        } else {
            Err(unknown(error, &self.output))
        }
    }

    fn has_line(&self, starts: &[&str]) -> bool {
        let said = catalog::text(&self.output);
        said.lines()
            .any(|line| starts.iter().any(|start| line.trim().starts_with(start)))
    }
}

/// Runs a command that changes the device in its shell. Whatever is not fixed in `command` must
/// be [`quoted`].
///
/// If the connection breaks, adb itself is silent, and ends as if the command had failed or, with
/// Android 6 and older, worked. So the shell has to say how the command ended. If it does not,
/// nobody knows.
pub(crate) fn shell(adb: &Adb, device: &Device, command: &str, session: Session) -> Result<Answer> {
    let command = format!("{command}; echo {ENDED}$?");
    let mut output = change(adb, device, &["shell", &command], session)?;
    let said = String::from_utf8_lossy(&output.stdout).into_owned();
    let ended = said.rsplit_once(ENDED).and_then(|(said, status)| {
        let status: i32 = status.trim().parse().ok()?;
        Some((said, status))
    });
    let Some((said, status)) = ended else {
        let message = format!("The connection to {} broke off.", device.serial);
        let error = Error::new(Code::DeviceNotReady, message);
        let error = error.with("serial", device.serial.as_str());
        return Err(unknown(error, &output));
    };
    output.stdout = said.into();
    Ok(Answer { status, output })
}

/// Runs an adb command that changes the device. If it was cut off, the error says in `outcome`
/// that nobody knows how it ended. If not, the caller has to look for proof that it worked.
pub(crate) fn change(
    adb: &Adb,
    device: &Device,
    what: &[&str],
    session: Session,
) -> Result<Output> {
    if session.cancel.is_requested() {
        return Err(Error::new(Code::Canceled, "Canceled."));
    }
    if session.deadline <= Instant::now() {
        return Err(adb::failure(Ending::TimedOut, Code::AdbFailed));
    }
    let [how, whom] = adb::target(device.transport_id.as_deref(), &device.serial);
    let mut command = adb.command(&[&[how, whom], what].concat());
    // This way of installing begins before the whole app is there, and leaves more behind if
    // it is cut off.
    command.env("ADB_INSTALL_DEFAULT_INCREMENTAL", "0");
    let output = adb.run_command(&mut command, OUTPUT_LIMIT, session)?;
    let error = match output.ending {
        Ending::Exited(_) => match adb::gone(&output, device) {
            Some(error) => error,
            None => return Ok(output),
        },
        ending => adb::failure(ending, Code::AdbFailed),
    };
    Err(unknown(error, &output))
}

fn unknown(mut error: Error, output: &Output) -> Error {
    error.message += " The device may have done it anyway.";
    with_output(error, output).with("outcome", "unknown")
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
    fn tells_what_was_done_from_what_was_refused_and_what_nobody_knows() {
        const NOISE: &str = "WARNING: linker: libdvm.so has text relocations";
        let judge = |status, stdout: &str, proof| {
            let output = Output {
                ending: Ending::Exited(0),
                stdout: stdout.into(),
                stderr: NOISE.into(),
                stderr_bytes: NOISE.len() as u64,
            };
            let answer = Answer { status, output };
            let error = Error::new(Code::AppActionFailed, "No.");
            match answer.judge(proof, error) {
                Ok(()) => "done",
                Err(error) if error.details.contains_key("outcome") => "unknown",
                Err(_) => "refused",
            }
        };
        let success = Some("Success");
        for (status, said, proof, expected) in [
            (0, "Success\r\n", success, "done"),
            (0, "", None, "done"),
            (0, "Starting: Intent { dat=Error: }", None, "done"),
            (0, "Failed\r\n", success, "refused"),
            (1, "Failure [DELETE_FAILED_X]", success, "refused"),
            (1, "Failed", success, "refused"),
            (0, "Error: Activity not started", None, "refused"),
            (127, "", success, "refused"),
            (0, "/system/bin/sh: cmd: not found", success, "refused"),
            (1, "Failure - not installed for 0", success, "refused"),
            // The program or a part of Android ended in the middle.
            (137, "", None, "unknown"),
            (
                1,
                "cmd: Failure calling service package: Broken pipe (32)",
                success,
                "unknown",
            ),
            (1, "Success", success, "unknown"),
            (0, "", success, "unknown"),
            (0, "Not Success", success, "unknown"),
        ] {
            assert_eq!(judge(status, said, proof), expected, "{status} {said}");
        }
    }

    #[test]
    fn finds_the_activity_with_the_icon() {
        // From Android 16. Android 8 says the same.
        let listed = "2 activities found:\r\n  Activity #0:\r\n    priority=0 preferredOrder=0 \
            match=0x108000 specificIndex=-1 isDefault=true\r\n    com.a/.Main$1\r\n  \
            Activity #1:\r\n    priority=0\r\n    com.a/com.x.Other\r\n";
        assert_eq!(icon(listed, "com.a"), Some("com.a/.Main$1"));
        for said in [
            "",
            "No activities found",
            "com.b/.Main",
            "com.a/",
            "com.a/b c",
        ] {
            assert_eq!(icon(said, "com.a"), None, "{said}");
        }
    }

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
