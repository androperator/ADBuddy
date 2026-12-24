//! What this process inherited: environment, home folder and its own program file.

use std::collections::HashMap;
use std::ffi::{CStr, OsStr, OsString};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default)]
pub struct Host {
    pub vars: HashMap<String, OsString>,
    pub home: Option<PathBuf>,
    /// Our own program, so that we never mistake ourselves for adb.
    pub own_program: Option<PathBuf>,
}

impl Host {
    pub fn from_process() -> Self {
        Self {
            vars: std::env::vars_os()
                .filter_map(|(key, value)| Some((key.into_string().ok()?, value)))
                .collect(),
            home: std::env::home_dir().filter(|home| home.is_absolute()),
            own_program: std::env::current_exe().ok(),
        }
    }

    /// The variable's value, or `None` if it is missing or blank.
    pub fn var(&self, name: &str) -> Option<&OsString> {
        self.vars.get(name).filter(|value| !is_blank(value))
    }

    /// Whether this is our program, or another copy of it: two of them would run each other
    /// forever.
    pub fn is_own_program(&self, path: &Path) -> bool {
        if path.canonicalize().is_ok_and(|it| it.ends_with("adbuddy")) {
            return true;
        }
        let Some(own) = &self.own_program else {
            return false;
        };
        match (std::fs::metadata(path), std::fs::metadata(own)) {
            (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
            _ => false,
        }
    }
}

/// The account's home folder, whatever `HOME` says. Every tool on the account has to agree
/// where leases are, including one that runs with a different `HOME`.
pub fn account_home() -> Option<PathBuf> {
    let mut buffer = vec![0; 16 * 1024];
    let mut found = std::ptr::null_mut();
    // SAFETY: an all-zero `passwd` is valid. `getpwuid_r` fills it with pointers into
    // `buffer`, and both outlive every use of `entry`.
    let home = unsafe {
        let mut entry: libc::passwd = std::mem::zeroed();
        let result = libc::getpwuid_r(
            libc::getuid(),
            &mut entry,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut found,
        );
        if result != 0 || found.is_null() || entry.pw_dir.is_null() {
            return None;
        }
        CStr::from_ptr(entry.pw_dir).to_bytes().to_vec()
    };
    Some(PathBuf::from(OsString::from_vec(home))).filter(|home| home.is_absolute())
}

pub fn is_blank(value: &OsStr) -> bool {
    value.to_string_lossy().trim().is_empty()
}
