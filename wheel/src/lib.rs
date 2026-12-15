//! Host-embedded HID++ recovery engine. See docs/SOURCES.md for provenance and modifications.
pub mod config;
pub mod logging;
pub mod monitor;
pub mod protocol;

#[cfg(windows)]
pub mod device;
#[cfg(windows)]
mod device_notification;
#[cfg(windows)]
mod hid_dispatcher;
#[cfg(windows)]
pub mod instance;
#[cfg(windows)]
mod metrics;
#[cfg(windows)]
mod scheduler;
#[cfg(windows)]
pub mod worker;
