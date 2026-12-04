//! M3 (experimental) — user-mode side of the optional A2DP driver.
//!
//! This crate will host the AVDTP signalling and the encoders. For now it
//! contains the part needed by the first M3 milestone: decoding the codec
//! capabilities a headset advertises (AVDTP `GET_CAPABILITIES` /
//! `GET_ALL_CAPABILITIES` responses), so the driver prototype can log
//! "this headset offers SBC, aptX HD and LDAC".
//!
//! References: AVDTP 1.3 (§8.4, §8.21), A2DP 1.4 (§4.3 SBC, §4.7 vendor
//! codecs), and the PipeWire / BlueZ codec tables.

pub mod avdtp;
pub mod codecs;
