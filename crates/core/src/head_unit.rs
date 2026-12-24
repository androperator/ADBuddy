//! Android Auto's Desktop Head Unit: a car's screen in a window, from the Android SDK.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::adb::{self, Adb, Choice, Session};
use crate::catalog::{self, Tools};
use crate::devices::Device;
use crate::host::Host;
use crate::mirror::Ended;
use crate::process::{self, Cancel, Ending, Next, Running};
use crate::{Code, Error, Result, sdk};

/// Its package in the SDK.
const PACKAGE: &str = "extras;google;auto";
const PROGRAM: &str = "extras/google/auto/desktop-head-unit";
/// Android Auto on the phone.
const APP: &str = "com.google.android.projection.gearhead";
/// Where Android Auto's own server listens on the phone.
const PHONE_PORT: u16 = 5277;

const SANDBOX: &str = "/usr/bin/sandbox-exec";
/// It draws a window, but it also opens every keyboard and mouse directly, to look for
/// controllers. macOS then asks whether it may watch all input. This keeps it from both.
const PROTECTION: &str = r#"(version 1)
(allow default)
(deny hid-control)
(deny iokit-open
    (iokit-user-client-class "IOHIDLibUserClient")
    (iokit-user-client-class "IOHIDUserClient")
    (iokit-user-client-class "IOHIDEventSystemUserClient"))
(deny mach-lookup
    (global-name "com.apple.tccd")
    (global-name "com.apple.tccd.system"))
"#;

const OPEN_TUNNEL: Duration = Duration::from_secs(10);
const CLOSE_TUNNEL: Duration = Duration::from_secs(5);
/// How long it may take to end after it was asked to.
const TIME_TO_END: Duration = Duration::from_secs(3);
const EXIT_CHECK: Duration = Duration::from_millis(250);
const OUTPUT_KEPT: usize = 4_000;

#[derive(Debug)]
pub struct HeadUnit {
    program: PathBuf,
    /// What runs it with less than all rights. Only tests use another.
    sandbox: PathBuf,
}

#[derive(Debug)]
pub struct Finished {
    pub ended: Ended,
    /// The tunnel to the phone, if it could not be removed.
    pub warning: Option<Error>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Installed {
    pub executable: PathBuf,
    /// Whether it was this call that installed it.
    pub installed: bool,
}

/// Android Auto on a phone.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct App {
    /// `None` if it is not there at all.
    pub version: Option<String>,
    /// Phones come with one that can do nothing but be updated.
    pub is_stub: bool,
    /// Whether it lets a head unit connect. `None` if the phone does not say.
    pub server_running: Option<bool>,
}

/// What can be opened on a phone, to get it ready.
#[derive(Clone, Copy, Debug)]
pub enum Page {
    Settings,
    /// Android Auto in Google Play.
    Store,
}

impl HeadUnit {
    pub fn locate(choice: &Choice, host: &Host) -> Result<Self> {
        let program = sdk::extra(PROGRAM, choice, host).map_err(|error| match error.code {
            Code::AndroidSdkToolMissing => Error {
                code: Code::HeadUnitNotInstalled,
                message: "The Android Auto Desktop Head Unit is not installed.".into(),
                ..error
            },
            _ => error,
        })?;
        Ok(Self {
            program,
            sandbox: SANDBOX.into(),
        })
    }

    pub fn program(&self) -> &Path {
        &self.program
    }

    /// Fails unless it can be kept away from the keyboard and the mouse.
    pub fn check_protection(&self) -> Result<()> {
        if adb::is_program(&self.sandbox) {
            return Ok(());
        }
        let message = format!(
            "The head unit was not started: {} is missing, which keeps it from watching the \
             keyboard and the mouse.",
            self.sandbox.display()
        );
        Err(Error::new(Code::HeadUnitProtectionMissing, message))
    }

    /// Shows it until its window is closed, the phone is gone or `cancel` is requested.
    /// `started` gets its process, and says whether to go on.
    pub fn run(
        &self,
        adb: &Adb,
        device: &Device,
        cancel: &Cancel,
        started: impl FnOnce(u32) -> bool,
    ) -> Result<Finished> {
        self.check_protection()?;
        let tunnel = Tunnel::open(adb, device)?;
        let ended = if cancel.is_requested() {
            Err(Error::new(Code::Canceled, "Canceled."))
        } else {
            self.show(tunnel.port, cancel, started)
        };
        let warning = tunnel.close().err();
        match ended {
            Ok(ended) => Ok(Finished { ended, warning }),
            Err(error) => Err(match warning {
                Some(warning) => error.with("warning", warning.message),
                None => error,
            }),
        }
    }

    fn show(&self, port: u16, cancel: &Cancel, started: impl FnOnce(u32) -> bool) -> Result<Ended> {
        let failed = |message: String| Error::new(Code::HeadUnitFailed, message);
        let mut command = Command::new(&self.sandbox);
        command
            .args(["-p", PROTECTION])
            .arg(&self.program)
            .arg(format!("--adb=127.0.0.1:{port}"));
        // Its libraries are beside it, and not beside a link to it.
        let real = self.program.canonicalize().ok();
        if let Some(folder) = real.as_ref().unwrap_or(&self.program).parent() {
            command.current_dir(folder);
        }
        // It takes commands there, and may end when there are no more.
        let (input, _held_open) = {
            let _starting = process::spawn_lock();
            std::io::pipe().map_err(|error| failed(format!("Could not create a pipe: {error}")))?
        };
        let mut running = Running::start(&mut command, input.into())
            .map_err(|error| failed(format!("Could not start the head unit: {error}")))?;
        // The reason that it ends for comes last.
        running.keeps_end = true;

        let mut ended = Ended::Closed;
        let mut deadline = None;
        let mut said = Vec::new();
        let ask_to_end = |running: &mut Running| {
            running.ask_to_end();
            (Ended::Requested, Some(Instant::now() + TIME_TO_END))
        };
        if !started(running.id()) {
            (ended, deadline) = ask_to_end(&mut running);
        }
        loop {
            let next = running
                .next(deadline, cancel, EXIT_CHECK)
                .map_err(|error| failed(format!("Lost track of the head unit: {error}")))?;
            match next {
                Next::Canceled => (ended, deadline) = ask_to_end(&mut running),
                Next::Output(bytes) => {
                    said.extend(bytes);
                    let old = said.len().saturating_sub(4 * OUTPUT_KEPT);
                    said.drain(..old);
                }
                Next::OutputClosed => {}
                Next::Ended | Next::TimedOut => break,
            }
        }
        let ending = running.finish();
        if ended == Ended::Requested || ending == Ending::Exited(0) {
            return Ok(ended);
        }
        let error = failed(match ending {
            Ending::Signaled(signal) => format!("The head unit was ended by signal {signal}."),
            Ending::Exited(status) => format!("The head unit ended with status {status}."),
            _ => "The head unit ended.".into(),
        });
        said.push(b'\n');
        said.extend(&running.stderr);
        let said = String::from_utf8_lossy(&said);
        let said = said.trim();
        let skipped = said.chars().count().saturating_sub(OUTPUT_KEPT);
        let said: String = said.chars().skip(skipped).collect();
        // As where this runs in a sandbox itself. The head unit never began.
        let error = if ending == Ending::Exited(71) && said.contains("sandbox_apply") {
            let message = "The head unit was not started: macOS refused what keeps it from \
                           watching the keyboard and the mouse.";
            Error::new(Code::HeadUnitProtectionMissing, message)
        } else {
            error
        };
        Err(match said.as_str() {
            "" => error,
            said => error.with("output", said),
        })
    }
}

/// A port of this computer that leads to Android Auto on the phone.
struct Tunnel<'a> {
    adb: &'a Adb,
    device: &'a Device,
    port: u16,
}

impl<'a> Tunnel<'a> {
    /// This cannot be canceled: the port would stay, and nobody would know which it is.
    fn open(adb: &'a Adb, device: &'a Device) -> Result<Self> {
        let failed = |error: Error| {
            Error {
                message: format!(
                    "Could not connect to Android Auto's port: {}",
                    error.message
                ),
                code: match error.code {
                    Code::AdbFailed => Code::HeadUnitFailed,
                    other => other,
                },
                ..error
            }
            .with("step", "tunnel")
        };
        let to = format!("tcp:{PHONE_PORT}");
        let answer = uninterrupted(OPEN_TUNNEL, |session| {
            let [how, whom] = adb::target(device.transport_id.as_deref(), &device.serial);
            // adb picks a free port, so nobody else's is replaced.
            adb.text(&[how, whom, "forward", "tcp:0", &to], session)
        });
        let answer = answer.map_err(|error| {
            let mut error = failed(error);
            if error.code == Code::Timeout {
                error.message += " A port of this computer may still lead to the phone.";
            }
            error
        })?;
        match answer.trim().parse() {
            Ok(port) if port != 0 => Ok(Self { adb, device, port }),
            _ => {
                let error = Error::new(Code::HeadUnitFailed, "adb did not say which port it is.");
                Err(failed(error).with("adbOutput", answer.trim()))
            }
        }
    }

    fn close(self) -> Result<()> {
        let port = format!("tcp:{}", self.port);
        let removed = uninterrupted(CLOSE_TUNNEL, |session| {
            let id = self.device.transport_id.as_deref();
            let [how, whom] = adb::target(id, &self.device.serial);
            self.adb
                .text(&[how, whom, "forward", "--remove", &port], session)
        });
        let Err(error) = removed else {
            return Ok(());
        };
        // It goes by itself when the phone does.
        let left = uninterrupted(CLOSE_TUNNEL, |session| {
            self.adb.text(&["forward", "--list"], session)
        });
        if left.is_ok_and(|list| !list.split_whitespace().any(|word| word == port)) {
            return Ok(());
        }
        let message = format!(
            "Port {} of this computer still leads to the phone: {}",
            self.port, error.message
        );
        Err(Error { message, ..error }.with("port", self.port))
    }
}

/// Runs `work` with a limit, whether or not somebody cancels.
fn uninterrupted<T>(limit: Duration, work: impl FnOnce(Session) -> Result<T>) -> Result<T> {
    let never = Cancel::new().map_err(|error| {
        Error::new(Code::AdbFailed, format!("Could not create a pipe: {error}"))
    })?;
    work(Session {
        deadline: Instant::now() + limit,
        cancel: &never,
    })
}

/// Downloads it unless it is there. As for system images, `accept_licenses` is the user's
/// word, and without it nothing is downloaded.
pub fn install(
    choice: &Choice,
    host: &Host,
    accept_licenses: bool,
    session: Session,
) -> Result<Installed> {
    let missing = match HeadUnit::locate(choice, host) {
        Ok(found) => {
            return Ok(Installed {
                executable: found.program,
                installed: false,
            });
        }
        Err(error) if error.code == Code::HeadUnitNotInstalled => error,
        Err(error) => return Err(error),
    };
    let failed = |message: String| Error::new(Code::HeadUnitNotInstalled, message);
    // `sdkmanager` may be that of another SDK, where nobody would find what it installs.
    let Some(sdk) = first_sdk(&missing) else {
        let message = "There is no Android SDK to install the head unit into.";
        return Err(with_places(
            failed(message.into()).with("hasSdk", false),
            &missing,
        ));
    };
    if !accept_licenses {
        let message = "Installing the head unit accepts the licenses of the Android SDK.";
        return Err(failed(message.into()).with("license", true));
    }
    let failed = |message| failed(message).with("license", false);
    let tools = Tools::locate(choice, host).on(sdk.clone());
    let output = catalog::fetch(&tools, PACKAGE, session, failed)?;
    // Some versions of `sdkmanager` do not mark it as a program.
    make_program(&sdk.join(PROGRAM));
    let found = HeadUnit::locate(choice, host).map_err(|_| {
        let message = "sdkmanager ended, but the head unit is not where it should be.";
        let error = failed(message.into()).with("output", catalog::tail(&output));
        with_places(error, &missing)
    })?;
    Ok(Installed {
        executable: found.program,
        installed: true,
    })
}

/// The first folder that was searched for the head unit as an SDK, if any exists.
fn first_sdk(missing: &Error) -> Option<PathBuf> {
    let searched = missing.details.get("searched")?.as_array()?;
    let programs = searched.iter().filter_map(|it| it.as_str());
    programs
        .filter_map(|it| Some(PathBuf::from(it.strip_suffix(PROGRAM)?.strip_suffix('/')?)))
        .find(|sdk| sdk.is_dir())
}

/// Adds where the head unit was looked for.
fn with_places(error: Error, missing: &Error) -> Error {
    match missing.details.get("searched") {
        Some(searched) => error.with("searched", searched.clone()),
        None => error,
    }
}

fn make_program(file: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(data) = file.metadata() {
        let mode = data.permissions().mode() | 0o100;
        // Looking for the program again says whether this worked.
        let _ = std::fs::set_permissions(file, PermissionsExt::from_mode(mode));
    }
}

/// Looks at Android Auto on a phone, and changes nothing there.
pub fn app(adb: &Adb, device: &Device, session: Session) -> Result<App> {
    let [how, whom] = adb::target(device.transport_id.as_deref(), &device.serial);
    let package = adb.text(&[how, whom, "shell", "dumpsys", "package", APP], session)?;
    let version = version(&package);
    let is_stub = version
        .as_ref()
        .is_some_and(|it| it.to_lowercase().contains("stub"));
    let mut app = App {
        version,
        is_stub,
        server_running: Some(false),
    };
    if app.version.is_some() && !is_stub {
        let files = ["/proc/net/tcp", "/proc/net/tcp6"];
        let command = [how, whom, "shell", "cat", files[0], files[1]];
        app.server_running = match adb.text(&command, session) {
            Ok(sockets) => listens(&sockets),
            Err(error) if error.code == Code::AdbFailed => None,
            Err(error) => return Err(error),
        };
    }
    Ok(app)
}

/// The first is what runs. One that an update replaced comes after it.
fn version(package: &str) -> Option<String> {
    let version = package
        .lines()
        .find_map(|line| line.trim().strip_prefix("versionName="))?;
    Some(version.to_owned()).filter(|version| !version.is_empty())
}

/// Whether anything listens on Android Auto's port, or `None` if this is no list of sockets.
fn listens(sockets: &str) -> Option<bool> {
    /// `TCP_LISTEN` in Linux.
    const LISTENS: &str = "0A";
    let port = format!(":{PHONE_PORT:04X}");
    sockets.contains("local_address").then(|| {
        sockets.lines().any(|line| {
            let fields: Vec<_> = line.split_whitespace().collect();
            matches!(fields[..], [_, local, _, LISTENS, ..] if local.to_uppercase().ends_with(&port))
        })
    })
}

pub fn open(adb: &Adb, device: &Device, page: Page, session: Session) -> Result<()> {
    let [how, whom] = adb::target(device.transport_id.as_deref(), &device.serial);
    let store = format!("market://details?id={APP}");
    let start = [how, whom, "shell", "am", "start", "-a"];
    let what: &[&str] = match page {
        Page::Settings => &["com.android.settings.action.SETTINGS", "-p", APP],
        Page::Store => &[
            "android.intent.action.VIEW",
            "-d",
            &store,
            "-p",
            "com.android.vending",
        ],
    };
    let output = adb.run(&[&start, what].concat(), 64 * 1024, session)?;
    if matches!(output.ending, Ending::Canceled | Ending::TimedOut) {
        return Err(adb::failure(output.ending, Code::AdbFailed));
    }
    // Older phones end with 0 even if there is nothing to open.
    let said = catalog::text(&output);
    if output.succeeded() && !["Error:", "Exception"].iter().any(|it| said.contains(it)) {
        return Ok(());
    }
    let message = match page {
        Page::Settings => "The phone could not open Android Auto's settings.",
        Page::Store => "The phone could not open Android Auto in Google Play.",
    };
    let said: String = said.trim().chars().take(OUTPUT_KEPT).collect();
    Err(Error::new(Code::HeadUnitFailed, message)
        .with("step", "open")
        .with("output", said))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_version_that_runs() {
        // As Android 16 prints a system app that was updated.
        let updated = "Packages:\n  Package [com.google.android.projection.gearhead] (1):\n    \
            versionName=14.2.654004-release\nHidden system packages:\n    versionName=1.2.5-stub\n";
        assert_eq!(version(updated).unwrap(), "14.2.654004-release");
        assert_eq!(version("Unable to find package: x"), None);
        assert_eq!(version("versionName=\n"), None);
    }

    #[test]
    fn finds_the_head_unit_server() {
        let heading = "  sl  local_address rem_address   st tx_queue\n";
        let socket = |address: &str, state: &str| {
            format!("{heading}   0: {address} 00000000:0000 {state} 00000000:00000000\n")
        };
        let v6 = "00000000000000000000000000000000:149D";
        assert_eq!(listens(&socket("0100007F:149D", "0A")), Some(true));
        assert_eq!(listens(&socket(v6, "0A")), Some(true));
        // Connected, on another port, and where 149D is only a part.
        assert_eq!(listens(&socket("0100007F:149D", "01")), Some(false));
        assert_eq!(listens(&socket("0100007F:149E", "0A")), Some(false));
        assert_eq!(listens(&socket("0100149D:0050", "0A")), Some(false));
        assert_eq!(listens("cat: /proc/net/tcp: Permission denied"), None);
    }

    #[test]
    fn never_starts_without_protection() {
        let unit = HeadUnit {
            program: "/bin/echo".into(),
            sandbox: "/nowhere/sandbox-exec".into(),
        };
        let error = unit.check_protection().unwrap_err();
        assert_eq!(error.code, Code::HeadUnitProtectionMissing);
    }
}
