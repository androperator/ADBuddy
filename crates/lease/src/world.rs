//! Everything the lease engine sees or does outside its own records.
//!
//! The engine reaches it only through [`World`], so that tests can put it in front of any
//! situation: an emulator that hangs, a reused process ID, an adb server that is gone.

use std::path::PathBuf;
use std::time::Duration;

use adbuddy_core::avd_files::{Built, Trash};
use adbuddy_core::process::Cancel;
use adbuddy_core::wire;
use serde::Serialize;

use crate::Result;
use crate::avds::Avd;
use crate::change::Files;
use crate::host;
use crate::launch::{Journal, Outcome};
use crate::records::{Launch, SdkOperation};
use crate::store::Section;
use crate::time::Time;

/// The answer to a question about the Mac or a device, or why there is none. No answer is
/// never the same as "no".
pub type Answer<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Signal {
    #[serde(rename = "SIGTERM")]
    Terminate,
    #[serde(rename = "SIGKILL")]
    Kill,
}

/// Every call that asks a question has a time limit of its own, because the engine makes
/// these calls while it holds the lock.
pub trait World {
    /// Starts the adb server if none runs. That can take long, so it is called before the
    /// lock is taken.
    fn prepare(&self, cancel: Option<&Cancel>) -> Result<()>;
    /// The adb server, as records name it: `tcp:127.0.0.1:5037`.
    fn endpoint(&self) -> String;

    fn now(&self) -> Time;
    /// A clock for measuring waits, which setting the Mac's time does not move.
    fn elapsed(&self) -> Duration;
    fn sleep(&self, time: Duration);
    fn random_hex(&self) -> Answer<String>;

    fn host_name(&self) -> String;
    fn host_boot(&self) -> Answer<String>;
    /// Whether nothing is there. Not being able to look is not the same.
    fn is_missing(&self, path: &str) -> bool;
    fn sha256(&self, path: &str) -> Answer<String>;

    fn avds(&self) -> Answer<Vec<Avd>>;
    fn avd_home(&self) -> PathBuf;
    fn avd_files(&self, name: &str) -> Answer<Files>;
    /// Deletes the files of an AVD, and puts `built` there, if any. All of that happens or
    /// none of it. The `Section` is the lock.
    fn swap(&self, lock: &Section, name: &str, built: Option<&Built>) -> Result<Trash>;
    /// Whether an SDK command that has ended left the AVD's files whole.
    fn sdk_files_consistent(&self, operation: SdkOperation, name: &str, path: &str)
    -> Answer<bool>;

    fn processes(&self) -> Answer<Vec<host::Listed>>;
    fn look_up(&self, pid: u64) -> host::Lookup;
    /// The processes that listen on 127.0.0.1 at `port`, as far as they can be seen.
    fn listeners(&self, port: u16) -> Answer<Vec<u64>>;
    fn signal_group(&self, pgid: u64, signal: Signal);

    /// The emulator's launcher and the program that it runs for these options, with
    /// symbolic links resolved.
    fn emulator_programs(&self, options: &[String]) -> Result<(String, String)>;
    /// Whether a program could listen on 127.0.0.1 at `port`.
    fn is_port_free(&self, port: u16) -> bool;
    /// Starts the emulator as `launch` plans it. The `Section` is the lock.
    fn launch(
        &self,
        lock: &Section,
        avd: &str,
        port: u16,
        launch: &Launch,
        journal: &mut dyn Journal,
    ) -> Result<Outcome>;

    fn devices(&self) -> Answer<Vec<wire::Listed>>;
    /// Asks the emulator whose console is on `port` which AVD it runs.
    fn avd_name(&self, port: u16) -> Answer<String>;
    /// Tells that emulator to stop. Whether it did shows only in what runs afterwards.
    fn kill_emulator(&self, port: u16);
    fn shell(&self, serial: &str, command: &str) -> Answer<wire::ShellOutput>;
    /// Asks several phones the same at once, so that one that hangs holds up nobody for
    /// long. Never called with the lock.
    fn shell_each(&self, serials: &[String], command: &str) -> Vec<Answer<wire::ShellOutput>>;
}
