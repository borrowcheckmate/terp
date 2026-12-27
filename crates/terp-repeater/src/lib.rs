//! Platform-independent repeater firmware. A board crate implements
//! [`Platform`] and runs a [`Repeater`] on it.
#![no_std]
extern crate alloc;

pub mod app;
pub mod failed_starts;
pub mod memory;
pub mod platform;
pub mod watchdog;

mod repeater;

pub use platform::Platform;
pub use repeater::{Repeater, SleepRequest};

pub const VERSION: &str = env!("MESHCORE_FIRMWARE_VERSION");
/// The name and version, as `ver` answers.
pub const TERP_VERSION: &str = concat!("Terp ", env!("MESHCORE_FIRMWARE_VERSION"));
