//! M3 (experimental): audio encoders for the Hearsmith A2DP service.
//!
//! | Codec    | Source                                        | License            |
//! |----------|-----------------------------------------------|--------------------|
//! | SBC      | `sbc.rs`, written from the A2DP specification | MIT OR Apache-2.0  |
//! | aptX, HD | `aptx/`, port of FFmpeg's aptx encoder        | LGPL-2.1-or-later  |
//! | LDAC     | `vendor/libldac` (Sony, AOSP) + `ldac.rs`     | Apache-2.0         |
//!
//! All encoders run in user mode (the kernel driver never touches audio
//! samples beyond copying them). AAC and aptX Adaptive are not provided.

pub mod aptx;
pub mod ldac;
pub mod sbc;
