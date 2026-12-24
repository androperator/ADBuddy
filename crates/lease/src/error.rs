use std::path::{Path, PathBuf};
use std::time::Duration;

use adbuddy_core::Code;

pub type Result<T> = std::result::Result<T, Error>;

/// An operation that would not go ahead, and what its caller needs to act on that.
pub use adbuddy_core::Error as Refusal;

impl From<Refusal> for Error {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

#[derive(Debug)]
pub enum Error {
    Refused(Refusal),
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
    /// This Mac could not answer a question that a decision depends on, which concerns every
    /// emulator.
    CannotTell(String),
    /// The program was never allowed to run.
    LaunchFailed(String),
}

impl Error {
    pub fn code(&self) -> Code {
        match self {
            Self::Refused(refusal) => refusal.code,
            Self::Store { .. } => Code::LeaseStoreError,
            Self::LockTimeout { .. } => Code::LeaseLockTimeout,
            Self::Canceled => Code::Canceled,
            Self::CannotTell(_) => Code::AdbQueryFailed,
            Self::LaunchFailed(_) => Code::EmulatorStartFailed,
        }
    }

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
            Self::Refused(refusal) => f.write_str(&refusal.message),
            Self::Store { path, message } => write!(f, "{}: {message}", path.display()),
            Self::LockTimeout { waited, .. } => {
                write!(
                    f,
                    "The lease lock was not free within {} s.",
                    waited.as_secs()
                )
            }
            Self::Canceled => f.write_str("Canceled."),
            Self::CannotTell(message) | Self::LaunchFailed(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}

/// For callers who only pass it on.
impl From<Error> for Refusal {
    fn from(error: Error) -> Self {
        let refusal = Self::new(error.code(), error.to_string());
        match error {
            Error::Refused(refusal) => refusal,
            Error::Store { path, .. } => refusal.with("path", path.to_string_lossy()),
            Error::LockTimeout { holders, .. } => refusal.with("holders", holders),
            Error::Canceled | Error::CannotTell(_) | Error::LaunchFailed(_) => refusal,
        }
    }
}
