//! Runs Google's DroidSim, which shows one app in a window of its own.
//!
//! A window is two programs that outlive whoever opened it: the app, and an endpoint that lists it
//! in adb. They are found again by the instance's name in the list of processes.

use std::fs::{self, File, TryLockError};
use std::io::{Read, Seek, SeekFrom};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::adb::{self, Choice, Session};
use crate::host::Host;
use crate::install;
use crate::process::{self, Cancel, Ending, Limits, Output};
use crate::{Code, Error, Result};

const TEXT_LIMIT: usize = 1024 * 1024;
/// How much of the end of what a window said is searched for DroidSim's own words.
const LAST_WORDS: u64 = 64 * 1024;
const POLL: Duration = Duration::from_millis(100);
/// For what is left to do when a window has closed. Somebody else's `stop` may be before us.
const CLEANING_UP: Duration = Duration::from_secs(20);
/// For an endpoint to start and to end.
const ENDING: Duration = Duration::from_secs(5);
/// Until a window that no longer answers, or not yet, counts as open.
const SETTLING: Duration = Duration::from_secs(2);
/// For a window to answer. Others wait meanwhile.
const ANSWERING: Duration = Duration::from_secs(5);
/// `ctl` ends with this if no app is running in the instance.
const NOT_RUNNING: i32 = 3;

/// Without a pack that is there already, `android-cli` could start to download one.
fn program(host: &Host) -> Option<PathBuf> {
    let android = host.home.as_ref()?.join(".android");
    let program = android.join("bin/android-cli");
    let has_pack = fs::read_dir(android.join("cli/packs"))
        .ok()?
        .filter_map(std::result::Result::ok)
        .any(|pack| adb::is_program(&pack.path().join("apksim/bin/apksim")));
    (has_pack && adb::is_program(&program)).then_some(program)
}

fn command(program: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(program);
    command
        .args(["apksim", "--"])
        .args(args)
        .env("ANDROID_CLI_APKSIM", "1");
    command
}

/// `code` is for a program that cannot be started.
pub(crate) fn run(
    args: &[&str],
    host: &Host,
    stdout_limit: usize,
    code: Code,
    session: Session,
) -> Result<Output> {
    let Some(program) = program(host) else {
        let message = "DroidSim is not set up here.";
        return Err(Error::new(Code::UnsupportedDevice, message));
    };
    let limits = Limits {
        deadline: session.deadline,
        stdout: stdout_limit,
        cancel: session.cancel,
    };
    process::run(&mut command(&program, args), limits)
        .map_err(|error| Error::new(code, format!("Could not run DroidSim: {error}")))
}

/// What DroidSim itself said. Other lines are from the app that runs in it, and can be private.
pub(crate) fn message(stderr: &[u8]) -> Option<String> {
    let said = String::from_utf8_lossy(stderr);
    said.lines().find_map(own_words).map(str::to_owned)
}

fn own_words(line: &str) -> Option<&str> {
    let starts = ["droidsim: ", "droidsim adbd: ", "droidsim ctl: "];
    starts.iter().find_map(|start| line.strip_prefix(start))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Display {
    pub width: u32,
    pub height: u32,
    pub density_dpi: u32,
}

/// The screen of the unit's window, or `None` if it does not say.
pub(crate) fn display(instance: &str, host: &Host, session: Session) -> Option<Display> {
    let args = ["ctl", instance, "display"];
    let output = run(&args, host, TEXT_LIMIT, Code::UnsupportedDevice, session).ok()?;
    output
        .succeeded()
        .then(|| serde_json::from_slice(&output.stdout).ok())?
}

/// DroidSim as it is set up on this Mac.
pub struct DroidSim {
    program: PathBuf,
}

/// An app's window, and what lists it in adb.
pub struct Window {
    pub instance: String,
    /// How adb lists it, unless no port was free that this could choose.
    pub serial: Option<String>,
    app: Part,
    endpoint: Option<Part>,
}

/// One of the two programs of a window.
struct Part {
    child: Child,
    /// It has no name anymore, and goes when nobody uses it.
    log: File,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    /// The window has closed.
    Closed,
    /// It is still open, and nobody waits for it now.
    Detached,
}

impl DroidSim {
    pub fn locate(host: &Host) -> Result<Self> {
        let refused = |message| Err(Error::new(Code::DroidsimNotSetUp, message));
        if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            return refused("DroidSim needs a Mac with Apple silicon.");
        }
        match program(host) {
            Some(program) => Ok(Self { program }),
            None => refused("DroidSim is not set up on this Mac."),
        }
    }

    /// The devices that a window can look like, including the user's own.
    pub fn profiles(&self, session: Session) -> Result<Vec<String>> {
        let output = self.run("profiles", &["profiles", "--names"], session)?;
        if !output.succeeded() {
            return Err(failure("profiles", &output));
        }
        let names = String::from_utf8_lossy(&output.stdout);
        let names = names.lines().map(str::trim).filter(|it| !it.is_empty());
        Ok(names.map(str::to_owned).collect())
    }

    /// Opens an APK that [`install::check_file`] returned.
    pub fn open(
        &self,
        file: &Path,
        profile: &str,
        choice: &Choice,
        host: &Host,
        session: Session,
    ) -> Result<(Window, Option<Error>)> {
        // Named after its package, the app finds its data again when it is reopened.
        let app = match install::read(file, choice, host, session) {
            Ok((package, _)) => package,
            // An SDK is not needed for more than the name. One that is not there is a mistake.
            Err(error)
                if error.code == Code::ApkInvalid
                    || error.code == Code::AndroidSdkToolMissing
                        && choice.sdk.as_ref().is_none_or(|sdk| sdk.is_dir()) =>
            {
                file.file_stem()
                    .map(|it| it.to_string_lossy().into_owned())
                    .unwrap_or_default()
            }
            Err(error) => return Err(error),
        };
        let instance = instance_name(&app, profile);
        let Some(file) = file.to_str() else {
            let shown = file.to_string_lossy();
            let message = format!("{shown} has a name that is no text. Rename the file.");
            return Err(Error::new(Code::ApkInvalid, message).with("file", shown));
        };

        // Until the list of processes has both programs, nobody else may choose a name or port.
        let _turn = self.turn(session)?;
        let settled = Instant::now() + SETTLING;
        loop {
            let answers = self.ask("ping", &instance, session)?;
            let is_running = self.is_running(&instance, session)?;
            if !answers.succeeded() && !is_running {
                break;
            }
            // Another window would use the same data. This one could be about to close.
            if answers.succeeded() || settled <= Instant::now() {
                let message = "This app is open with this profile already.";
                let error = Error::new(Code::DroidsimAlreadyOpen, message);
                return Err(error.with("instance", instance));
            }
            session.cancel.wait(POLL);
        }
        // It can outlive its app, and a second one would get a serial of its own.
        self.end_endpoints(&instance, session)
            .map_err(|error| error.with("instance", instance.clone()))?;
        let running = self.running(session)?;
        if session.cancel.is_requested() {
            return Err(Error::new(Code::Canceled, "Canceled."));
        }

        let window = ["--profile", profile, "--instance", &instance, "--window"];
        let app = self
            .start(&[&[file], &window[..]].concat())
            .map_err(|error| failed("app", format!("Could not run DroidSim: {error}")))?;
        let port = free_port(&running);
        let number = port.map(|port| port.to_string());
        let mut args = vec!["adbd", "--instance", &instance];
        // Without one, DroidSim takes the first that is free, where emulators start.
        args.extend(number.iter().flat_map(|number| ["--port", number]));
        let (endpoint, problem) = match self.start(&args) {
            Ok(endpoint) => (Some(endpoint), None),
            Err(error) => (
                None,
                Some(not_listed(&format!("Could not run it: {error}"))),
            ),
        };
        let window = Window {
            serial: port
                .filter(|_| endpoint.is_some())
                .map(|port| format!("emulator-{}", port - 1)),
            instance,
            app,
            endpoint,
        };
        Ok((window, problem))
    }

    /// Waits until the window closes, or `cancel` is requested, which leaves it open. `warn` is
    /// told if adb does not list it anymore.
    pub fn wait(
        &self,
        mut window: Window,
        cancel: &Cancel,
        mut warn: impl FnMut(&Error),
    ) -> Result<Ended> {
        let lost = |error| failed("app", format!("Lost track of the window: {error}"));
        // When a window closes, its endpoint can be gone a little before its app.
        let mut unlisted: Option<(Instant, Error)> = None;
        let status = loop {
            if let Some(status) = window.app.child.try_wait().map_err(lost)? {
                break status;
            }
            if let Some(endpoint) = &mut window.endpoint
                && let Ok(Some(status)) = endpoint.child.try_wait()
            {
                let said = endpoint.last_words();
                window.endpoint = None;
                // By itself it ends well only when the window is closing, however long that takes.
                if !status.success() {
                    let said = said.unwrap_or_else(|| format!("It ended with {status}."));
                    unlisted = Some((Instant::now() + 20 * POLL, not_listed(&said)));
                }
            }
            if let Some((_, error)) = unlisted.take_if(|(when, _)| *when <= Instant::now()) {
                warn(&error);
            }
            if cancel.wait(POLL) {
                return Ok(Ended::Detached);
            }
        };
        if let Err(error) = self.clean_up(&window.instance) {
            warn(&error);
        }
        let said = window.app.last_words();
        let (reason, message) = match status.code() {
            Some(0) => return Ok(Ended::Closed),
            Some(1) => (Some("crashed"), "The app crashed.".to_owned()),
            Some(3) => (Some("notResponding"), "The app stopped responding.".into()),
            _ => (None, ended_with(said.as_deref(), status)),
        };
        Err(failed("app", message)
            .with("instance", window.instance)
            .with("reason", reason)
            .with("exitCode", status.code())
            .with("droidsimOutput", said))
    }

    /// Closes a window, whoever opened it. Returns whether there was one, once it is gone.
    pub fn stop(&self, instance: &str, session: Session) -> Result<bool> {
        let named = |error: Error| error.with("instance", instance);
        // Otherwise, somebody could open it again between the steps, and lose half of it.
        let _turn = self.turn(session)?;
        let mut was_open = false;
        let mut was_told = false;
        loop {
            // Again if it is just opening and does not listen yet. One that is closing already may
            // answer anything.
            if !was_told {
                let was_running = self.is_running(instance, session)?;
                let output = self.ask("quit", instance, session)?;
                match output.ending {
                    Ending::Exited(0) => (was_told, was_open) = (true, true),
                    Ending::Exited(NOT_RUNNING) => {}
                    _ if was_running && self.is_closing(instance, session)? => was_open = true,
                    _ => return Err(named(failure("quit", &output))),
                }
            }
            if !self.is_running(instance, session)? {
                break;
            }
            was_open = true;
            if session.cancel.wait(POLL) {
                return Err(named(Error::new(Code::Canceled, "Canceled.")));
            }
            if session.deadline <= Instant::now() {
                let message = "The window was told to close, but it is still open.";
                return Err(named(failed("quit", message)));
            }
        }
        // adb lists it until this is gone too.
        let was_listed = self.end_endpoints(instance, session).map_err(named)?;
        Ok(was_open || was_listed)
    }

    /// Ends what lists a closed window in adb.
    fn clean_up(&self, instance: &str) -> Result<()> {
        // Whoever stopped waiting is not to be kept for long, but must not leave this undone.
        let never = Cancel::new().map_err(|error| failed("adbd", error.to_string()))?;
        let session = Session {
            deadline: Instant::now() + CLEANING_UP,
            cancel: &never,
        };
        let _turn = self.turn(session)?;
        // The program that is gone can have started others, which end just after it.
        for _ in 0..10 {
            if !self.is_running(instance, session)? {
                return self.end_endpoints(instance, session).map(|_| ());
            }
            std::thread::sleep(POLL);
        }
        // Somebody has opened it again, and it has a new endpoint.
        Ok(())
    }

    /// Whether it goes within a moment.
    fn is_closing(&self, instance: &str, session: Session) -> Result<bool> {
        let settled = session.deadline.min(Instant::now() + SETTLING);
        while self.is_running(instance, session)? {
            if settled <= Instant::now() {
                return Ok(false);
            }
            if session.cancel.wait(POLL) {
                return Err(Error::new(Code::Canceled, "Canceled."));
            }
        }
        Ok(true)
    }

    fn is_running(&self, instance: &str, session: Session) -> Result<bool> {
        let running = self.running(session)?;
        Ok(running.iter().any(|it| it.is_app_of(instance)))
    }

    /// Returns once there are none, and whether there were any. Only for whoever has the turn, as
    /// nobody starts one then.
    fn end_endpoints(&self, instance: &str, session: Session) -> Result<bool> {
        let give_up = session.deadline.min(Instant::now() + ENDING);
        let mut any = false;
        loop {
            let running = self.running(session)?;
            let mut left = running.iter().filter(|it| it.is_endpoint_of(instance));
            if left.clone().next().is_none() {
                return Ok(any);
            }
            any = true;
            // Without it, the `android-cli` that starts it has not come that far.
            if let Some(it) = left.find(|it| it.is_itself()) {
                // SAFETY: only sends a signal, to a program that was just listed as ours.
                let sent = unsafe { libc::kill(it.pid, libc::SIGTERM) } == 0;
                let error = std::io::Error::last_os_error();
                if !sent && error.raw_os_error() != Some(libc::ESRCH) {
                    let message = format!("adb still lists the closed window: {error}");
                    return Err(failed("leftover", message));
                }
            }
            if session.cancel.wait(POLL) {
                return Err(Error::new(Code::Canceled, "Canceled."));
            }
            if give_up <= Instant::now() {
                let message = "adb still lists the closed window. Its endpoint does not end.";
                return Err(failed("leftover", message));
            }
        }
    }

    /// Not even a window that never answers can hold up the rest for long.
    fn ask(&self, step: &str, instance: &str, session: Session) -> Result<Output> {
        let deadline = session.deadline.min(Instant::now() + ANSWERING);
        let short = Session {
            deadline,
            ..session
        };
        let output = self.run(step, &["ctl", instance, step], short)?;
        match output.ending {
            Ending::Canceled => Err(failure(step, &output)),
            Ending::TimedOut if session.deadline <= Instant::now() => Err(failure(step, &output)),
            _ => Ok(output),
        }
    }

    fn run(&self, step: &str, args: &[&str], session: Session) -> Result<Output> {
        run_for(step, &mut command(&self.program, args), session)
    }

    fn start(&self, args: &[&str]) -> std::io::Result<Part> {
        // Not a pipe: nobody may be there to empty it.
        let (path, log) = process::create_log("droidsim")?;
        let _ = fs::remove_file(path);
        let mut command = command(&self.program, args);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log.try_clone()?);
        let child = process::spawn_detached(&mut command)?;
        Ok(Part { child, log })
    }

    /// Waits for others that open or close windows. It ends when the returned file closes.
    fn turn(&self, session: Session) -> Result<File> {
        let folder = self.program.parent().unwrap_or(Path::new("/"));
        let broken = |error| failed("look", format!("Could not wait for others: {error}"));
        let turn = File::open(folder).map_err(broken)?;
        loop {
            match turn.try_lock() {
                Ok(()) => return Ok(turn),
                Err(TryLockError::Error(error)) => return Err(broken(error)),
                Err(TryLockError::WouldBlock) => {}
            }
            if session.cancel.wait(POLL) {
                return Err(Error::new(Code::Canceled, "Canceled."));
            }
            if session.deadline <= Instant::now() {
                let message = "Another command is opening or closing DroidSim windows.";
                return Err(Error::new(Code::Timeout, message));
            }
        }
    }

    /// The programs of all windows of this account.
    fn running(&self, session: Session) -> Result<Vec<Running>> {
        let mut ps = Command::new("/bin/ps");
        // Lines of any length, and also programs without a terminal.
        ps.args(["-xwwo", "pid=,command="]);
        let output = run_for("look", &mut ps, session)?;
        if !output.succeeded() {
            let message = "Could not list the running programs.";
            return Err(match output.ending {
                Ending::Canceled | Ending::TimedOut => failure("look", &output),
                _ => failed("look", message),
            });
        }
        let listed = String::from_utf8_lossy(&output.stdout);
        Ok(listed.lines().filter_map(Running::read).collect())
    }
}

impl Part {
    /// The last that DroidSim itself said. All else can be private.
    fn last_words(&mut self) -> Option<String> {
        let mut said = Vec::new();
        let length = self.log.metadata().ok()?.len();
        let start = SeekFrom::Start(length.saturating_sub(LAST_WORDS));
        self.log.seek(start).ok()?;
        (&self.log).take(LAST_WORDS).read_to_end(&mut said).ok()?;
        let said = String::from_utf8_lossy(&said);
        said.lines().rev().find_map(own_words).map(str::to_owned)
    }
}

/// A program of a window, as `ps` shows it.
#[derive(Debug, PartialEq)]
struct Running {
    pid: i32,
    instance: String,
    kind: Kind,
}

#[derive(Debug, PartialEq)]
enum Kind {
    App,
    /// `is_itself` is not true for the `android-cli` that started it, and ends with it.
    Endpoint {
        port: Option<u16>,
        is_itself: bool,
    },
}

impl Running {
    /// `4711 /Users/me/.android/cli/packs/1/apksim/bin/apksim adbd --instance NAME --port 5585`,
    /// or `… android-cli apksim -- FILE --profile P --instance NAME --window`
    fn read(line: &str) -> Option<Self> {
        let words: Vec<&str> = line.split_whitespace().collect();
        let after = |name: &str| {
            let at = words.iter().rposition(|word| *word == name)?;
            words.get(at + 1).copied()
        };
        let of = |start: usize| words[start..].iter().copied();
        let program = (1..words.len())
            .find(|at| words[*at] == "apksim" || words[*at].ends_with("/apksim"))?;
        let mut args = of(program + 1).peekable();
        let is_itself = args.next_if_eq(&"--").is_none() && words[program].contains('/');
        let kind = if args.peek() == Some(&"adbd") {
            Kind::Endpoint {
                port: after("--port").and_then(|port| port.parse().ok()),
                is_itself,
            }
        } else if words.contains(&"--window") {
            Kind::App
        } else {
            return None;
        };
        Some(Self {
            pid: words[0].parse().ok()?,
            instance: after("--instance")?.into(),
            kind,
        })
    }

    fn is_app_of(&self, instance: &str) -> bool {
        self.kind == Kind::App && self.instance == instance
    }

    fn is_endpoint_of(&self, instance: &str) -> bool {
        self.kind != Kind::App && self.instance == instance
    }

    fn is_itself(&self) -> bool {
        matches!(self.kind, Kind::Endpoint { is_itself, .. } if is_itself)
    }
}

/// From the top of the range that adb looks at. Emulators fill it from the bottom, where scripts
/// expect them. The port below is the other one of the pair.
fn free_port(running: &[Running]) -> Option<u16> {
    let is_taken = |wanted: u16| {
        running
            .iter()
            .any(|it| matches!(it.kind, Kind::Endpoint { port, .. } if port == Some(wanted)))
    };
    let is_free = |port| {
        let here = (Ipv4Addr::LOCALHOST, port);
        // Something that listens on all addresses does not prevent this one from being taken.
        TcpListener::bind(here).is_ok()
            && TcpStream::connect_timeout(&here.into(), Duration::from_secs(1)).is_err()
    };
    (5555..=5585)
        .rev()
        .step_by(2)
        // One that has just started does not listen yet.
        .find(|port| !is_taken(*port) && is_free(*port) && is_free(*port - 1))
}

/// The start keeps the app's data apart from that of windows opened with other tools, and is
/// left out of the device's name.
fn instance_name(app: &str, profile: &str) -> String {
    const START: &str = "adbuddy-";
    const LONGEST: usize = 64;
    let clean = |text: &str| -> String {
        let is_fine = |it: char| it.is_ascii_alphanumeric() || "._-".contains(it);
        text.chars()
            .map(|it| if is_fine(it) { it } else { '-' })
            .collect()
    };
    let mut end = clean(profile);
    end.truncate(20);
    let app = clean(app);
    let room = LONGEST - START.len() - 1 - end.len();
    format!("{START}{}-{end}", &app[app.len().saturating_sub(room)..])
}

/// Whether it can be the name of an instance.
pub fn is_instance(name: &str) -> bool {
    let is_fine = |it: char| it.is_ascii_alphanumeric() || "._-".contains(it);
    !name.starts_with('-') && (1..=64).contains(&name.len()) && name.chars().all(is_fine)
}

fn run_for(step: &str, command: &mut Command, session: Session) -> Result<Output> {
    let limits = Limits {
        deadline: session.deadline,
        stdout: TEXT_LIMIT,
        cancel: session.cancel,
    };
    process::run(command, limits)
        .map_err(|error| failed(step, format!("Could not run DroidSim: {error}")))
}

fn failed(step: &str, message: impl Into<String>) -> Error {
    Error::new(Code::DroidsimFailed, message).with("step", step)
}

fn not_listed(why: &str) -> Error {
    let message = format!("adb does not list the window. {why}");
    failed("adbd", message)
}

fn failure(step: &str, output: &Output) -> Error {
    match output.ending {
        Ending::Canceled => Error::new(Code::Canceled, "Canceled."),
        Ending::TimedOut => Error::new(Code::Timeout, "DroidSim did not finish in time."),
        Ending::Exited(status) => {
            let message = message(&output.stderr)
                .unwrap_or_else(|| format!("DroidSim exited with status {status}."));
            failed(step, message).with("exitCode", status)
        }
        _ => failed(step, "DroidSim was ended before it had finished."),
    }
}

fn ended_with(said: Option<&str>, status: ExitStatus) -> String {
    match said {
        Some(said) => said.into(),
        None => format!("DroidSim ended with {status}."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_an_instance_after_its_app() {
        assert_eq!(
            instance_name("com.example", "tablet"),
            "adbuddy-com.example-tablet"
        );
        assert_eq!(instance_name("Mein Ä pp", "a/b"), "adbuddy-Mein---pp-a-b");
        let long = instance_name(&"x".repeat(100), &"y".repeat(100));
        assert_eq!(long.len(), 64);
        assert!(is_instance(&long));
        for name in ["", "-x", "a b", "a/b", &"a".repeat(65)] {
            assert!(!is_instance(name), "{name}");
        }
    }

    #[test]
    fn leaves_alone_ports_of_windows_that_do_not_listen_yet() {
        let running: Vec<_> = (5555..=5585)
            .map(|port| Running {
                pid: 1,
                instance: "x".into(),
                kind: Kind::Endpoint {
                    port: Some(port),
                    is_itself: true,
                },
            })
            .collect();
        assert_eq!(free_port(&running), None);
        // Others may use any of them on this computer, so only the kind of port is sure.
        if let Some(port) = free_port(&[]) {
            assert!((5555..=5585).contains(&port) && port % 2 == 1);
        }
    }

    #[test]
    fn reads_the_programs_of_windows() {
        let read = |line: &str| Running::read(line);
        let endpoint = |port, is_itself| {
            Some(Running {
                pid: 47,
                instance: "x".into(),
                kind: Kind::Endpoint { port, is_itself },
            })
        };
        assert_eq!(
            read(
                " 47 /Users/a b/.android/cli/packs/1/apksim/bin/apksim adbd --instance x --port 5585"
            ),
            endpoint(Some(5585), true)
        );
        assert_eq!(
            read("47 /U/.android/bin/android-cli apksim -- adbd --instance x"),
            endpoint(None, false)
        );
        let app =
            read("47 /U/bin/android-cli apksim -- /a b.apk --profile p --instance x --window");
        assert!(app.is_some_and(|app| app.is_app_of("x") && !app.is_app_of("x-2")));
        for other in [
            "",
            "47",
            "47 /U/apksim ctl x ping",
            "47 grep adbd --instance x",
            "47 vim /U/apksim/notes adbd --instance x --window",
            "x /U/apksim adbd --instance x",
        ] {
            assert_eq!(read(other), None, "{other}");
        }
    }
}
