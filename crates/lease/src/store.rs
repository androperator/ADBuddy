//! The lease folder: its lock, one file per device in use, and the maintenance switch.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::mem::MaybeUninit;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use adbuddy_core::host::account_home;
use adbuddy_core::process::{self, Cancel, Limits};
use serde_json::Value;

use crate::error::Refusal;
use crate::records::{PhoneRecord, Record, is_avd_name, is_phone_serial, name_key};
use crate::{Code, Error, Result};

/// How long an operation waits for the lock unless its caller chooses otherwise.
pub const LOCK_WAIT: Duration = Duration::from_secs(120);
const LOCK_RETRY: Duration = Duration::from_millis(10);

#[derive(Clone, Debug)]
pub struct Store {
    root: PathBuf,
    /// Whether to wait until the disk has what was written.
    sync: bool,
}

/// A record, and the file it was read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stored<T> {
    pub file: PathBuf,
    pub record: T,
}

/// A file that is not a valid record. It blocks its device until someone looks at it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Corrupt {
    pub file: PathBuf,
    pub name: String,
    pub reason: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Records<T> {
    pub valid: Vec<Stored<T>>,
    pub corrupt: Vec<Corrupt>,
    /// Whether a file was gone before it could be read. Its record may have moved to one that
    /// was not there yet when the folder was listed.
    pub has_gap: bool,
}

impl<T> Records<T> {
    /// Whether there was certainly no record. One that was gone may only have moved.
    pub fn is_empty(&self) -> bool {
        self.valid.is_empty() && self.corrupt.is_empty() && !self.has_gap
    }
}

impl Store {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            sync: true,
        }
    }

    /// For tests that run thousands of operations, where a power cut costs nothing.
    #[doc(hidden)]
    pub fn without_syncing(root: impl Into<PathBuf>) -> Self {
        Self {
            sync: false,
            ..Self::new(root)
        }
    }

    /// The folder every tool on this account shares.
    pub fn default_root() -> Option<PathBuf> {
        Some(account_home()?.join(".androperator/devices"))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn leases(&self) -> PathBuf {
        self.root.join("leases")
    }

    fn phones(&self) -> PathBuf {
        self.root.join("phones")
    }

    /// Where a launch writes its output.
    pub fn log_file(&self, avd: &str, launch_id: &str) -> PathBuf {
        self.root
            .join("logs")
            .join(format!("{avd}-{launch_id}.log"))
    }

    fn lock_file(&self) -> PathBuf {
        self.root.join("fleet.lock")
    }

    /// Waits for the lock, creating the folder if need be. The lock is held until the
    /// section is dropped, or this process ends in any way.
    pub fn lock(&self, wait: Duration, cancel: Option<&Cancel>) -> Result<Section<'_>> {
        let deadline = Instant::now() + wait;
        let lock = self.prepare()?;
        loop {
            // Whatever the lock is for has not begun.
            if cancel.is_some_and(Cancel::is_requested) {
                return Err(Error::Canceled);
            }
            // SAFETY: `flock` takes no pointers, and `lock` is open.
            if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                return Ok(Section { store: self, lock });
            }
            let error = io::Error::last_os_error();
            if !matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) {
                return Err(Error::store(
                    &self.lock_file(),
                    format!("cannot lock: {error}"),
                ));
            }
            if Instant::now() >= deadline {
                return Err(Error::LockTimeout {
                    waited: wait,
                    holders: self.lock_holders(cancel),
                });
            }
            std::thread::sleep(LOCK_RETRY);
        }
    }

    /// Creates the folder with access for this account only, and opens the lock.
    fn prepare(&self) -> Result<File> {
        let failed =
            |error: io::Error| Error::store(&self.root, format!("cannot prepare: {error}"));
        for folder in [
            self.root.clone(),
            self.leases(),
            self.phones(),
            self.root.join("logs"),
        ] {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&folder)
                .and_then(|()| fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)))
                .map_err(failed)?;
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(self.lock_file())
            .map_err(failed)?;
        lock.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(failed)?;
        // On a network drive, neither the lock nor replacing a file is dependable.
        if !is_local(&lock).map_err(failed)? {
            return Err(Error::store(&self.root, "not on a local disk"));
        }
        Ok(lock)
    }

    fn lock_holders(&self, cancel: Option<&Cancel>) -> Option<String> {
        let never = Cancel::new().ok()?;
        let output = process::run(
            Command::new("/usr/sbin/lsof")
                .arg("-n")
                .arg(self.lock_file()),
            Limits {
                deadline: Instant::now() + Duration::from_secs(10),
                stdout: 64 * 1024,
                cancel: cancel.unwrap_or(&never),
            },
        )
        .ok()?;
        Some(String::from_utf8_lossy(&output.stdout).into_owned()).filter(|text| !text.is_empty())
    }

    /// Files are replaced whole, so this is safe without the lock, though what it returns
    /// may be out of date at once.
    pub fn read(&self) -> Result<Records<Record>> {
        read_records(&self.leases(), |text, name| {
            if is_avd_name(name) {
                Record::parse(text, name)
            } else {
                Err("invalid file name".into())
            }
        })
    }

    /// As [`Store::read`], for phones.
    pub fn read_phones(&self) -> Result<Records<PhoneRecord>> {
        read_records(&self.phones(), PhoneRecord::parse)
    }

    /// Whether a person has paused leases on this Mac.
    pub fn maintenance(&self) -> Result<bool> {
        let file = self.root.join("maintenance");
        match fs::metadata(&file) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(Error::store(&file, format!("cannot read: {error}"))),
        }
    }
}

/// The lock. Everything that changes a record or a leased device needs one of these.
#[derive(Debug)]
pub struct Section<'a> {
    store: &'a Store,
    /// Closing it is what releases the lock. Never unlock it: a program being started may
    /// share it, and unlocking would take the lock from that program too.
    #[allow(dead_code, reason = "held, not read")]
    lock: File,
}

impl Section<'_> {
    pub fn store(&self) -> &Store {
        self.store
    }

    /// Writes an AVD's record, replacing any that is filed under the same name.
    pub fn write(&self, record: &Record) -> Result<PathBuf> {
        let folder = self.store.leases();
        if !is_avd_name(&record.avd) {
            return Err(Error::store(
                &folder,
                format!("invalid AVD name {}", record.avd),
            ));
        }
        // On APFS a name that differs only in letter case is the same file, and replacing it
        // keeps the name it has.
        let name = json_files(&folder)?
            .into_iter()
            .find(|name| name_key(name) == name_key(&record.avd))
            .unwrap_or_else(|| record.avd.clone());
        let file = folder.join(format!("{name}.json"));
        self.replace(&folder, &name, &file, &record.to_json(), |text| {
            Record::parse(text, &name).map(drop)
        })?;
        Ok(file)
    }

    pub fn write_phone(&self, record: &PhoneRecord) -> Result<PathBuf> {
        let folder = self.store.phones();
        let phone = &record.phone;
        if !is_phone_serial(phone) {
            return Err(Error::store(
                &folder,
                format!("invalid phone serial {phone}"),
            ));
        }
        let taken_by = json_files(&folder)?
            .into_iter()
            .find(|name| name != phone && name_key(name) == name_key(phone));
        if let Some(taken_by) = taken_by {
            return Err(Refusal::new(
                Code::PhoneUnidentified,
                format!("{phone} differs only in letter case from the recorded phone {taken_by}."),
            )
            .with("phone", phone.clone())
            .with(
                "file",
                folder.join(format!("{taken_by}.json")).to_string_lossy(),
            )
            .into());
        }
        let file = folder.join(format!("{phone}.json"));
        self.replace(&folder, phone, &file, &record.to_json(), |text| {
            PhoneRecord::parse(text, phone).map(drop)
        })?;
        Ok(file)
    }

    /// Removes a record. One that is already gone counts as removed.
    pub fn remove<T>(&self, stored: &Stored<T>) -> Result<()> {
        self.remove_file(&stored.file)
    }

    pub fn set_maintenance(&self, on: bool) -> Result<()> {
        let file = self.store.root.join("maintenance");
        if !on {
            return self.remove_file(&file);
        }
        OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(&file)
            .and_then(|_| self.sync_folder(&self.store.root))
            .map_err(|error| Error::store(&file, format!("cannot create: {error}")))
    }

    /// Replaces a file whole, so that a reader or a crash never sees part of one.
    fn replace(
        &self,
        folder: &Path,
        name: &str,
        file: &Path,
        record: &Value,
        check: impl Fn(&[u8]) -> std::result::Result<(), String>,
    ) -> Result<()> {
        let failed = |error: io::Error| Error::store(file, format!("cannot write: {error}"));
        let mut text = serde_json::to_vec_pretty(record).map_err(|error| failed(error.into()))?;
        text.push(b'\n');
        // A corrupt record blocks its device until someone removes it by hand.
        check(&text).map_err(|reason| {
            Error::store(
                file,
                format!("refusing to write an invalid record: {reason}"),
            )
        })?;
        let temporary = folder.join(format!(".{name}.{}.tmp", random_hex().map_err(failed)?));
        let written = (|| {
            let mut out = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&temporary)?;
            out.write_all(&text)?;
            if self.store.sync {
                out.sync_all()?;
            }
            fs::rename(&temporary, file)?;
            self.sync_folder(folder)
        })();
        written.map_err(|error| {
            let _ = fs::remove_file(&temporary);
            failed(error)
        })
    }

    fn remove_file(&self, file: &Path) -> Result<()> {
        let removed = match fs::remove_file(file) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => self.sync_folder(file.parent().unwrap_or(file)),
        };
        removed.map_err(|error| Error::store(file, format!("cannot remove: {error}")))
    }

    fn sync_folder(&self, folder: &Path) -> io::Result<()> {
        if self.store.sync {
            File::open(folder)?.sync_all()?;
        }
        Ok(())
    }
}

/// The names, without `.json`, of the record files in a folder. A folder that cannot be
/// read is an error: taking it for empty would free every device in it.
fn json_files(folder: &Path) -> Result<Vec<String>> {
    let failed = |error: io::Error| Error::store(folder, format!("cannot read: {error}"));
    let mut names = Vec::new();
    for entry in fs::read_dir(folder).map_err(failed)? {
        // APFS and HFS+ keep names as Unicode, so nothing is lost here.
        let name = entry
            .map_err(failed)?
            .file_name()
            .to_string_lossy()
            .into_owned();
        if let Some(name) = name.strip_suffix(".json")
            && !name.starts_with('.')
        {
            names.push(name.to_owned());
        }
    }
    names.sort();
    Ok(names)
}

fn read_records<T>(
    folder: &Path,
    parse: impl Fn(&[u8], &str) -> std::result::Result<T, String>,
) -> Result<Records<T>> {
    let mut records = Records {
        valid: Vec::new(),
        corrupt: Vec::new(),
        has_gap: false,
    };
    // Whoever takes the lock first creates it.
    if matches!(folder.try_exists(), Ok(false)) {
        return Ok(records);
    }
    for name in json_files(folder)? {
        let file = folder.join(format!("{name}.json"));
        let mut text = Vec::new();
        match File::open(&file).and_then(|mut open| open.read_to_end(&mut text)) {
            Ok(_) => {}
            // Removed since the folder was read.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                records.has_gap = true;
                continue;
            }
            Err(error) => return Err(Error::store(&file, format!("cannot read: {error}"))),
        }
        match parse(&text, &name) {
            Ok(record) => records.valid.push(Stored { file, record }),
            Err(reason) => records.corrupt.push(Corrupt { file, name, reason }),
        }
    }
    Ok(records)
}

/// Eight hex digits, the form of lease and launch IDs.
pub fn random_hex() -> io::Result<String> {
    let mut bytes = [0u8; 4];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(format!("{:08x}", u32::from_be_bytes(bytes)))
}

fn is_local(file: &File) -> io::Result<bool> {
    let mut info = MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: `file` is open, and `fstatfs` fills `info` when it returns 0.
    let info = unsafe {
        if libc::fstatfs(file.as_raw_fd(), info.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        info.assume_init()
    };
    Ok(info.f_flags & libc::MNT_LOCAL as u32 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_a_local_disk_from_a_network_one() {
        let local = File::open(std::env::temp_dir()).unwrap();
        assert!(is_local(&local).unwrap());
        // macOS keeps this for network folders, whether or not there are any.
        let network = File::open("/System/Volumes/Data/home").unwrap();
        assert!(!is_local(&network).unwrap());
    }
}
