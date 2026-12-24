use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Map, Value};

pub type Result<T> = std::result::Result<T, Error>;

/// What went wrong, by the names every version of the lease tools uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    /// This Mac could not answer a question that the decision depends on.
    AdbQueryFailed,
    AndroidSdkToolMissing,
    Canceled,
    EmulatorBootTimeout,
    EmulatorStartFailed,
    LeaseBootUnconfirmed,
    LeaseConflictingRecords,
    LeaseCorruptRecord,
    LeaseEndpointMismatch,
    LeaseExpired,
    LeaseHeld,
    LeaseLockTimeout,
    LeaseMaintenance,
    LeaseMarkerFailed,
    LeaseMarkerMismatch,
    LeaseNoMatchingAvd,
    LeaseNoneAvailable,
    LeaseNotFound,
    LeaseNotGone,
    LeaseNotReady,
    LeaseOptionRefused,
    LeasePortBusy,
    LeaseRebooted,
    LeaseRemoteEndpoint,
    LeaseReserved,
    LeaseRunningUnleased,
    LeaseStoreError,
    LeaseWrongDevice,
}

impl Code {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AdbQueryFailed => "ADB_QUERY_FAILED",
            Self::AndroidSdkToolMissing => "ANDROID_SDK_TOOL_MISSING",
            Self::Canceled => "CANCELED",
            Self::EmulatorBootTimeout => "EMULATOR_BOOT_TIMEOUT",
            Self::EmulatorStartFailed => "EMULATOR_START_FAILED",
            Self::LeaseBootUnconfirmed => "LEASE_BOOT_UNCONFIRMED",
            Self::LeaseConflictingRecords => "LEASE_CONFLICTING_RECORDS",
            Self::LeaseCorruptRecord => "LEASE_CORRUPT_RECORD",
            Self::LeaseEndpointMismatch => "LEASE_ENDPOINT_MISMATCH",
            Self::LeaseExpired => "LEASE_EXPIRED",
            Self::LeaseHeld => "LEASE_HELD",
            Self::LeaseLockTimeout => "LEASE_LOCK_TIMEOUT",
            Self::LeaseMaintenance => "LEASE_MAINTENANCE",
            Self::LeaseMarkerFailed => "LEASE_MARKER_FAILED",
            Self::LeaseMarkerMismatch => "LEASE_MARKER_MISMATCH",
            Self::LeaseNoMatchingAvd => "LEASE_NO_MATCHING_AVD",
            Self::LeaseNoneAvailable => "LEASE_NONE_AVAILABLE",
            Self::LeaseNotFound => "LEASE_NOT_FOUND",
            Self::LeaseNotGone => "LEASE_NOT_GONE",
            Self::LeaseNotReady => "LEASE_NOT_READY",
            Self::LeaseOptionRefused => "LEASE_OPTION_REFUSED",
            Self::LeasePortBusy => "LEASE_PORT_BUSY",
            Self::LeaseRebooted => "LEASE_REBOOTED",
            Self::LeaseRemoteEndpoint => "LEASE_REMOTE_ENDPOINT",
            Self::LeaseReserved => "LEASE_RESERVED",
            Self::LeaseRunningUnleased => "LEASE_RUNNING_UNLEASED",
            Self::LeaseStoreError => "LEASE_STORE_ERROR",
            Self::LeaseWrongDevice => "LEASE_WRONG_DEVICE",
        }
    }
}

/// An operation that would not go ahead, and what its caller needs to act on that.
#[derive(Clone, Debug, PartialEq)]
pub struct Refusal {
    pub code: Code,
    pub message: String,
    pub details: Map<String, Value>,
}

impl Refusal {
    pub(crate) fn new(code: Code, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            details: Map::new(),
        }
    }

    pub(crate) fn with(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.details.insert(key.into(), value.into());
        self
    }
}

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
    /// Another phone's serial differs from this one only in letter case.
    PhoneNameTaken {
        phone: String,
        taken_by: String,
    },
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
            Self::Store { .. } | Self::PhoneNameTaken { .. } => Code::LeaseStoreError,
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
            Self::PhoneNameTaken { phone, taken_by } => write!(
                f,
                "{phone} differs only in letter case from the recorded phone {taken_by}."
            ),
            Self::CannotTell(message) | Self::LaunchFailed(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}

/// For callers who add to it.
impl From<Error> for Refusal {
    fn from(error: Error) -> Self {
        let refusal = Self::new(error.code(), error.to_string());
        match error {
            Error::Refused(refusal) => refusal,
            Error::Store { path, .. } => refusal.with("path", path.to_string_lossy()),
            Error::LockTimeout { holders, .. } => refusal.with("holders", holders),
            Error::PhoneNameTaken { phone, taken_by } => {
                refusal.with("phone", phone).with("takenBy", taken_by)
            }
            Error::Canceled | Error::CannotTell(_) | Error::LaunchFailed(_) => refusal,
        }
    }
}
