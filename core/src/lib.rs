//! Hearsmith core: detection, diagnosis, rules engine and action journal.
//!
//! Everything that can be expressed without touching the operating system
//! lives here as plain, unit-tested Rust. Windows-specific plumbing
//! (event subscriptions, HTTP, locale lookup) is under [`platform`].

pub mod actions;
pub mod config;
pub mod i18n;
pub mod locale;
pub mod model;
pub mod notify;
pub mod paths;
pub mod platform;
pub mod rules;
pub mod update;

/// Version of the running build, as written in `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Generic error type for the crate.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("could not read settings: {0}")]
    ConfigRead(#[from] toml::de::Error),
    #[error("could not write settings: {0}")]
    ConfigWrite(#[from] toml::ser::Error),
    #[error("invalid data: {0}")]
    Invalid(String),
    #[error("system call failed: {0}")]
    System(String),
    /// A tool Hearsmith relies on is not installed (e.g. `winget`).
    #[error("{0} is not available on this PC")]
    Missing(&'static str),
    /// The user said no (e.g. declined the Windows permission prompt).
    #[error("cancelled by the user")]
    Cancelled,
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
