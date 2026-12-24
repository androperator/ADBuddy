//! Device work shared by the `adbuddy` command and later crates.
//!
//! This library does not print, parse arguments or install signal handlers.

pub mod adb;
pub mod avd_files;
pub mod avds;
pub mod catalog;
pub mod devices;
pub mod emulator;
pub mod error;
pub mod host;
pub mod process;
pub mod screenshot;
pub mod sdk;
pub mod watch;
pub mod wire;

pub use error::{Code, Error, Result};
