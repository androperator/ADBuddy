//! Leases that keep people and agents off each other's Android devices.
//!
//! One folder per account holds a lock and one small file per device in use. Everything
//! that changes a lease, or a leased device, does so while holding the lock.
//!
//! Leases exist only on Macs, so elsewhere this crate is empty.
#![cfg(target_os = "macos")]

pub mod acquire;
pub mod avds;
pub mod boot;
pub mod change;
mod containment;
pub mod endpoint;
pub mod engine;
mod error;
mod fleet;
mod holder;
pub mod host;
pub mod launch;
mod mac;
pub mod marks;
pub mod ordinary;
pub mod phones;
pub mod records;
mod recover;
pub mod status;
pub mod store;
mod taken;
pub mod time;
mod view;
pub mod world;

pub use adbuddy_core::Code;
pub use error::{Error, Result};
pub use holder::{DeviceHolder, LeaseOn};
pub use mac::Mac;
pub use recover::{Action, Entry};
