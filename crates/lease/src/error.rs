use std::path::{Path, PathBuf};
use std::time::Duration;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    /// The lease folder or a file in it cannot be used.
    Store {
        path: PathBuf,
        message: String,
    },
    /// Someone else kept the lock for the whole wait.
    LockTimeout {
        waited: Duration,
        /// What has the lock open, as `lsof` prints it, when that could be found out.
        holders: Option<String>,
    },
    Canceled,
    /// Another phone's serial differs from this one only in letter case.
    PhoneNameTaken {
        phone: String,
        taken_by: String,
    },
    /// This Mac could not answer a question that a decision depends on.
    CannotTell(String),
    /// The program was never allowed to run.
    LaunchFailed(String),
}

impl Error {
    pub(crate) fn store(path: &Path, message: impl Into<String>) -> Self {
        Self::Store {
            path: path.into(),
            message: message.into(),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Store { path, message } => write!(f, "{}: {message}", path.display()),
            Self::LockTimeout { waited, .. } => {
                write!(
                    f,
                    "The lease lock was not free within {} s.",
                    waited.as_secs()
                )
            }
            Self::Canceled => f.write_str("Canceled."),
            Self::PhoneNameTaken { phone, taken_by } => write!(
                f,
                "{phone} differs only in letter case from the recorded phone {taken_by}."
            ),
            Self::CannotTell(message) | Self::LaunchFailed(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}
