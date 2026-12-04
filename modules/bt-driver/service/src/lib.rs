//! M3 (experimental) — user-mode side of the optional A2DP driver.
//!
//! The driver (`modules/bt-driver/driver`) only moves bytes. Everything
//! else lives here, in safe Rust:
//!
//! - `avdtp` / `codecs`: AVDTP packets and codec capability parsing,
//! - `config`: which codec and settings to use,
//! - `session`: the AVDTP state machine (sans I/O),
//! - `media`: PCM → A2DP media packets (SBC, aptX, aptX HD, LDAC),
//! - `worker`: one headset, tying the above to the driver,
//! - `status`: the JSON files shared with the app,
//! - `windows`: the Windows service around it all.
//!
//! References: AVDTP 1.3, A2DP 1.4, and the PipeWire / BlueZ codec tables.

pub mod avdtp;
pub mod codecs;
pub mod config;
pub mod media;
pub mod session;
pub mod status;
pub mod worker;

#[cfg(windows)]
pub mod windows;
