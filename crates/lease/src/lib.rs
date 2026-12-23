//! Leases that keep people and agents off each other's Android devices.
//!
//! One folder per account holds a lock and one small file per device in use. Everything
//! that changes a lease, or a leased device, does so while holding the lock.
//!
//! The `adbuddy` command does not offer leases yet.

pub mod records;
pub mod time;

#[cfg(target_os = "macos")]
pub mod avds;
#[cfg(target_os = "macos")]
mod containment;
#[cfg(target_os = "macos")]
pub mod endpoint;
#[cfg(target_os = "macos")]
pub mod engine;
#[cfg(target_os = "macos")]
mod error;
#[cfg(target_os = "macos")]
mod fleet;
#[cfg(target_os = "macos")]
pub mod host;
#[cfg(target_os = "macos")]
pub mod launch;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
mod recover;
#[cfg(target_os = "macos")]
pub mod store;
#[cfg(target_os = "macos")]
mod view;
#[cfg(target_os = "macos")]
pub mod world;

#[cfg(target_os = "macos")]
pub use error::{Code, Error, Refusal, Result};
#[cfg(target_os = "macos")]
pub use mac::Mac;
#[cfg(target_os = "macos")]
pub use recover::{Action, Entry};
