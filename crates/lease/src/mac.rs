//! The real [`World`]: this Mac, its adb server and its emulators.

use std::ffi::{c_int, c_uint, c_void};
use std::fs::{self, File};
use std::io::{self, Read};
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use adbuddy_core::adb::{Adb, Session};
use adbuddy_core::avd_files::{self, Built, Trash};
use adbuddy_core::host::Host;
use adbuddy_core::process::Cancel;
use adbuddy_core::wire::{self, Console};

use crate::avds::{self, Avd};
use crate::change::Files;
use crate::endpoint;
use crate::error::Refusal;
use crate::host::{self, Lookup};
use crate::launch::{Journal, Outcome, Program};
use crate::records::{Launch, SdkOperation};
use crate::store::{Section, random_hex};
use crate::time::Time;
use crate::world::{Answer, Signal, World};
use crate::{Code, Result};

const START_SERVER: Duration = Duration::from_secs(30);
const LIST: Duration = Duration::from_secs(10);
const SHELL: Duration = Duration::from_secs(15);
/// A phone is only asked for a few properties.
const PHONE: Duration = Duration::from_secs(5);
const CONSOLE: Duration = Duration::from_secs(5);
const KILL: Duration = Duration::from_secs(15);

pub struct Mac {
    /// Only for starting its server. Where one runs, no adb is needed.
    adb: adbuddy_core::Result<Adb>,
    /// The SDK's `emulator`, which only a launch needs.
    emulator: adbuddy_core::Result<PathBuf>,
    port: u16,
    avd_home: PathBuf,
    console_token: Option<PathBuf>,
    started: Instant,
}

impl Mac {
    pub fn new(
        adb: adbuddy_core::Result<Adb>,
        emulator: adbuddy_core::Result<PathBuf>,
        host: &Host,
    ) -> Result<Self> {
        Ok(Self {
            adb,
            emulator,
            port: endpoint::resolve(host)?,
            avd_home: avds::home(host).ok_or_else(|| {
                Refusal::new(Code::AdbQueryFailed, "This account has no home folder.")
            })?,
            console_token: None,
            started: Instant::now(),
        })
    }

    /// Reads the console's password from here instead of where the emulator writes it.
    #[doc(hidden)]
    pub fn with_console_token(mut self, file: PathBuf) -> Self {
        self.console_token = Some(file);
        self
    }

    fn console(&self, port: u16, limit: Duration) -> Console<'static> {
        let mut console = Console::new(port, within(limit), None);
        if let Some(file) = &self.console_token {
            console.token_file = Some(file.clone());
        }
        console
    }
}

fn within(limit: Duration) -> Instant {
    Instant::now() + limit
}

fn reason(error: impl std::fmt::Display) -> String {
    error.to_string()
}

impl World for Mac {
    fn prepare(&self, cancel: Option<&Cancel>) -> Result<()> {
        if wire::devices(self.port, within(LIST), cancel).is_ok() {
            return Ok(());
        }
        if cancel.is_some_and(Cancel::is_requested) {
            return Err(crate::Error::Canceled);
        }
        let never = Cancel::new().map_err(|error| crate::Error::CannotTell(reason(error)))?;
        let session = Session {
            deadline: within(START_SERVER),
            cancel: cancel.unwrap_or(&never),
        };
        let adb = self.adb.as_ref().map_err(Clone::clone)?;
        let started = adb.text_of(adb.command_for(self.port).arg("start-server"), session);
        // It fails when it is canceled, but that says nothing about the server.
        if cancel.is_some_and(Cancel::is_requested) {
            return Err(crate::Error::Canceled);
        }
        started
            .map(drop)
            .map_err(|error| crate::Error::CannotTell(reason(error)))
    }

    fn endpoint(&self) -> String {
        endpoint::key(self.port)
    }

    fn now(&self) -> Time {
        Time::now()
    }

    fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    fn sleep(&self, time: Duration) {
        std::thread::sleep(time);
    }

    fn random_hex(&self) -> Answer<String> {
        random_hex().map_err(reason)
    }

    fn host_name(&self) -> String {
        host::name()
    }

    fn host_boot(&self) -> Answer<String> {
        host::boot_id().map_err(reason)
    }

    fn is_missing(&self, path: &str) -> bool {
        matches!(fs::metadata(path), Err(error) if error.kind() == io::ErrorKind::NotFound)
    }

    fn sha256(&self, path: &str) -> Answer<String> {
        sha256(Path::new(path)).map_err(|error| format!("Cannot read {path}: {error}"))
    }

    fn avds(&self) -> Answer<Vec<Avd>> {
        avds::discover(&self.avd_home)
    }

    fn avd_home(&self) -> PathBuf {
        self.avd_home.clone()
    }

    fn avd_files(&self, name: &str) -> Answer<Files> {
        let folder = self.avd_home.join(format!("{name}.avd"));
        let resolved = fs::canonicalize(&folder).unwrap_or(folder.clone());
        Ok(Files {
            name: adbuddy_core::avds::spelled(&self.avd_home, name).map_err(reason)?,
            folder: resolved.to_string_lossy().into_owned(),
            has_folder: folder.symlink_metadata().is_ok(),
        })
    }

    fn swap(&self, _: &Section, name: &str, built: Option<&Built>) -> Result<Trash> {
        Ok(avd_files::swap(&self.avd_home, name, built)?)
    }

    fn sdk_files_consistent(
        &self,
        operation: SdkOperation,
        name: &str,
        path: &str,
    ) -> Answer<bool> {
        avds::sdk_files_consistent(&self.avd_home, operation, name, Path::new(path))
    }

    fn processes(&self) -> Answer<Vec<host::Listed>> {
        host::processes(None).map_err(reason)
    }

    fn look_up(&self, pid: u64) -> Lookup {
        host::look_up(pid)
    }

    fn listeners(&self, port: u16) -> Answer<Vec<u64>> {
        host::listeners(port).map_err(reason)
    }

    fn signal_group(&self, pgid: u64, signal: Signal) {
        let signal = match signal {
            Signal::Terminate => libc::SIGTERM,
            Signal::Kill => libc::SIGKILL,
        };
        if let Some(pgid) = c_int::try_from(pgid).ok().filter(|pgid| *pgid > 1) {
            // SAFETY: `kill` takes no pointers.
            unsafe { libc::kill(-pgid, signal) };
        }
    }

    fn emulator_programs(&self, options: &[String]) -> Result<(String, String)> {
        let find = |path: &Path| {
            fs::canonicalize(path).map_err(|error| {
                Refusal::new(
                    Code::AndroidSdkToolMissing,
                    format!("Cannot find {}: {error}", path.display()),
                )
            })
        };
        let launcher = find(self.emulator.as_ref().map_err(Clone::clone)?)?;
        let name = if options.iter().any(|option| option == "-no-window") {
            "qemu-system-aarch64-headless"
        } else {
            "qemu-system-aarch64"
        };
        let qemu = find(&launcher.with_file_name("qemu/darwin-aarch64").join(name))?;
        let text = |path: PathBuf| path.to_string_lossy().into_owned();
        Ok((text(launcher), text(qemu)))
    }

    fn is_port_free(&self, port: u16) -> bool {
        TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok()
    }

    fn launch(
        &self,
        lock: &Section,
        avd: &str,
        port: u16,
        launch: &Launch,
        journal: &mut dyn Journal,
    ) -> Result<Outcome> {
        let port = port.to_string();
        let mut args = vec!["-avd", avd, "-port", &port];
        args.extend(launch.options.iter().map(String::as_str));
        let program = Program {
            path: PathBuf::from(&launch.launcher.path),
            args: args.into_iter().map(Into::into).collect(),
            env: vec![
                (
                    "ANDROID_ADB_SERVER_PORT".into(),
                    self.port.to_string().into(),
                ),
                ("ANDROID_AVD_HOME".into(), self.avd_home.clone().into()),
            ],
            log: PathBuf::from(&launch.log),
        };
        lock.launch(&program, journal)
    }

    fn devices(&self) -> Answer<Vec<wire::Listed>> {
        wire::devices(self.port, within(LIST), None).map_err(reason)
    }

    fn avd_name(&self, port: u16) -> Answer<String> {
        self.console(port, CONSOLE).avd_name().map_err(reason)
    }

    fn kill_emulator(&self, port: u16) {
        // The console may close before it answers.
        let _ = self.console(port, KILL).kill();
    }

    fn shell(&self, serial: &str, command: &str) -> Answer<wire::ShellOutput> {
        wire::shell(self.port, serial, command, within(SHELL), None).map_err(reason)
    }

    fn shell_each(&self, serials: &[String], command: &str) -> Vec<Answer<wire::ShellOutput>> {
        let ask = |serial| wire::shell(self.port, serial, command, within(PHONE), None);
        std::thread::scope(|scope| {
            let asked: Vec<_> = serials
                .iter()
                .map(|serial| scope.spawn(move || ask(serial)))
                .collect();
            let answers = asked.into_iter().map(|thread| thread.join());
            answers
                .map(|answer| match answer {
                    Ok(answer) => answer.map_err(reason),
                    Err(panic) => std::panic::resume_unwind(panic),
                })
                .collect()
        })
    }
}

/// With macOS's own code, which is fast enough for an emulator's large files.
fn sha256(path: &Path) -> io::Result<String> {
    /// `CC_SHA256_CTX` in macOS's `CommonCrypto/CommonDigest.h`.
    #[repr(C)]
    struct Context {
        count: [u32; 2],
        hash: [u32; 8],
        buffer: [u32; 16],
    }
    unsafe extern "C" {
        fn CC_SHA256_Init(context: *mut Context) -> c_int;
        fn CC_SHA256_Update(context: *mut Context, data: *const c_void, length: c_uint) -> c_int;
        fn CC_SHA256_Final(digest: *mut u8, context: *mut Context) -> c_int;
    }

    let mut file = File::open(path)?;
    let mut chunk = vec![0u8; 1024 * 1024];
    let mut digest = [0u8; 32];
    let mut context = Context {
        count: [0; 2],
        hash: [0; 8],
        buffer: [0; 16],
    };
    // SAFETY: `context` has the layout these functions expect.
    unsafe { CC_SHA256_Init(&mut context) };
    loop {
        let length = file.read(&mut chunk)?;
        if length == 0 {
            break;
        }
        // SAFETY: as above, and `chunk` holds at least `length` bytes.
        unsafe { CC_SHA256_Update(&mut context, chunk.as_ptr().cast(), length as c_uint) };
    }
    // SAFETY: as above, and `digest` has the 32 bytes that are written.
    unsafe { CC_SHA256_Final(digest.as_mut_ptr(), &mut context) };
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_that_cannot_be_read_is_not_missing() {
        use std::os::unix::fs::PermissionsExt;
        let adb = Adb {
            path: "/none".into(),
            source: adbuddy_core::adb::AdbSource::AdbOption,
        };
        let mac = Mac::new(Ok(adb), Ok("/none".into()), &Host::default()).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let (closed, inside) = (folder.path().join("a"), folder.path().join("a/b"));
        let is_missing = || mac.is_missing(inside.to_str().unwrap());
        assert!(is_missing());
        fs::create_dir_all(&inside).unwrap();
        assert!(!is_missing());
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
        let answer = is_missing();
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(!answer);
    }

    #[test]
    fn hashes_files() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("file");
        for (text, hash) in [
            (
                "",
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            ),
            (
                "abc",
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            ),
        ] {
            fs::write(&file, text).unwrap();
            assert_eq!(sha256(&file).unwrap(), hash);
        }
        assert!(sha256(folder.path().join("none").as_path()).is_err());
    }
}
