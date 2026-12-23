//! Leases that keep people and agents off each other's Android devices.
//!
//! One folder per account holds a lock and one small file per device in use. Everything
//! that changes a lease, or a leased device, does so while holding the lock.
//!
//! The `adbuddy` command does not offer leases yet.

pub mod records;
pub mod time;

#[cfg(target_os = "macos")]
mod error;
#[cfg(target_os = "macos")]
pub mod host;
#[cfg(target_os = "macos")]
pub mod launch;
#[cfg(target_os = "macos")]
pub mod store;

#[cfg(target_os = "macos")]
pub use error::{Error, Result};
