//! Operating-system plumbing. Only Windows is supported; the rest of the
//! crate builds everywhere so it can be unit-tested on any machine.

#[cfg(windows)]
pub mod windows;
