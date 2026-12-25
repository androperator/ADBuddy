use std::path::Path;

use serde::{Serialize, Serializer};
use serde_json::{Map, Value};

pub type Result<T> = std::result::Result<T, Error>;

/// Stable failure codes. Programs decide by these, so renaming one is a breaking change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Code {
    Usage,
    /// No adb in any of the places searched.
    AdbNotFound,
    /// The adb or SDK the caller named cannot be used.
    AdbInvalid,
    AdbFailed,
    Timeout,
    Canceled,
    NoDevice,
    DeviceNotFound,
    DeviceAmbiguous,
    DeviceReplaced,
    DeviceNotReady,
    UnsupportedDevice,
    AvdHomeUnreadable,
    /// It is no APK that can be read.
    ApkInvalid,
    /// Only inside the answer of an installation that worked.
    ApkNotLaunchable,
    InstallFailed,
    AppNotInstalled,
    NoForegroundApp,
    /// `details.step` did not work, and those in `details.done` did.
    AppActionFailed,
    /// Android opened nothing.
    OpenFailed,
    /// `details.step` of the change did not work, and `details.changed` says what is left.
    DeviceSettingFailed,
    CaptureFailed,
    InvalidImage,
    OutputExists,
    OutputFailed,
    /// A frame, a label or a smaller copy could not be made.
    ImageProcessingFailed,
    /// The program that draws frames and labels is not beside this one.
    MediaHelperMissing,
    /// The program that shows and records screens is not a part of this app.
    RecorderMissing,
    MirrorFailed,
    LogcatFailed,
    DroidsimNotSetUp,
    /// The same app is open with the same profile.
    DroidsimAlreadyOpen,
    /// `details.step` did not work, or the app in the window ended with an error.
    DroidsimFailed,
    /// The Desktop Head Unit ended with an error, or `details.step` did not work.
    HeadUnitFailed,
    HeadUnitNotInstalled,
    /// It would be able to watch the keyboard and the mouse.
    HeadUnitProtectionMissing,
    RecordingFailed,
    /// The file is damaged. It is never replaced, because it is the user's.
    SettingsUnreadable,
    SettingsNotSaved,

    // Emulators and leases. Older tools use the same names.
    /// This Mac could not answer a question that a decision depends on.
    AdbQueryFailed,
    AndroidAvdAlreadyExists,
    AndroidAvdCreateFailed,
    /// The SDK's lists of system images or device profiles cannot be had.
    AndroidCatalogQueryFailed,
    AndroidSdkToolMissing,
    AndroidSystemImageInstallFailed,
    /// Deleting the AVD would delete something else too.
    AvdFolderShared,
    EmulatorAlreadyRunning,
    EmulatorBootTimeout,
    EmulatorDeleteFailed,
    EmulatorNotFound,
    EmulatorNotRunning,
    /// The emulator runs, but its settings could not be changed.
    EmulatorSetupFailed,
    EmulatorStartFailed,
    EmulatorStopFailed,
    /// It runs no AVD of this computer.
    EmulatorUnknownAvd,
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
    LeaseUnsupportedPlatform,
    LeaseWrongDevice,
    /// A debug build, or one that was told to use a folder for tests which it cannot use.
    LeasesNotReady,
    PhoneNotConnected,
    PhoneOnHold,
    /// It cannot be told which phone this is.
    PhoneUnidentified,
    SystemImageNotInstalled,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Error {
    pub code: Code,
    pub message: String,
    pub details: Map<String, Value>,
}

impl Error {
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            details: Map::new(),
        }
    }

    pub fn with(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.details.insert(key.into(), value.into());
        self
    }
}

/// Writes a path as text. File names need not be text, and serde refuses those.
pub(crate) fn path_text<S: Serializer>(
    path: &Path,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    serializer.serialize_str(&path.to_string_lossy())
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}
