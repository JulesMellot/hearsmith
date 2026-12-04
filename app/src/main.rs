//! Hearsmith – Fix Bluetooth & HDMI audio on Windows.
//!
//! Tray application (standard user). See `docs/architecture.md`.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg_attr(not(windows), allow(dead_code))]
mod icon;
#[cfg_attr(not(windows), allow(dead_code))]
mod text;
#[cfg(windows)]
mod win;

fn main() {
    #[cfg(windows)]
    win::run();

    #[cfg(not(windows))]
    {
        eprintln!("Hearsmith runs on Windows only.");
        std::process::exit(1);
    }
}
