use std::path::Path;

use serde::{Serialize, Serializer};
use serde_json::{Map, Value};

pub type Result<T> = std::result::Result<T, Error>;

/// Stable failure codes. Programs decide by these, so renaming one is a breaking change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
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
    DeviceNotReady,
    UnsupportedDevice,
    AvdHomeUnreadable,
    CaptureFailed,
    InvalidImage,
    OutputExists,
    OutputFailed,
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
