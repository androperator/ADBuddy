//! What this process inherited: environment, home folder and its own program file.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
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

    pub fn is_own_program(&self, path: &Path) -> bool {
        let Some(own) = &self.own_program else {
            return false;
        };
        match (std::fs::metadata(path), std::fs::metadata(own)) {
            (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
            _ => false,
        }
    }
}

pub fn is_blank(value: &OsStr) -> bool {
    value.to_string_lossy().trim().is_empty()
}
