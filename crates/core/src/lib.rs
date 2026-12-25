//! Device work shared by the `adbuddy` command and later crates.
//!
//! This library does not print, parse arguments or install signal handlers.

pub mod adb;
pub mod apps;
pub mod avd_files;
pub mod avds;
pub mod catalog;
pub mod device_details;
pub mod device_settings;
pub mod devices;
pub mod droidsim;
pub mod emulator;
pub mod error;
#[cfg(target_os = "macos")]
pub mod head_unit;
pub mod host;
pub mod install;
pub mod logcat;
pub mod media;
pub mod mirror;
pub mod process;
pub mod recording;
mod recording_files;
pub mod screenshot;
pub mod screenshot_files;
pub mod sdk;
pub mod settings;
pub mod time;
pub mod watch;
pub mod wire;

pub use error::{Code, Error, Result};
