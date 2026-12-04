//! Hearsmith elevated helper.
//!
//! Started on demand by the app (through the Windows permission prompt) to
//! perform **one** admin-only action, then exits. It accepts a tiny, fixed
//! command language (see `hearsmith_bt::HelperCommand`) and refuses
//! everything else, so it cannot be used to run arbitrary actions.
//!
//! Exit codes: see `hearsmith_bt::exit`.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod a2dp;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(run(&args));
}

#[cfg(windows)]
fn run(args: &[String]) -> i32 {
    use hearsmith_bt::{HelperCommand, exit};

    match HelperCommand::from_args(args) {
        None => exit::BAD_ARGS,
        Some(HelperCommand::SetService { address, service, enabled }) => {
            match hearsmith_bt::windows::set_service(address, service, enabled) {
                Ok(()) => exit::OK,
                Err(code) if code == windows_error_not_found() => exit::NOT_FOUND,
                Err(_) => exit::FAILED,
            }
        }
        Some(HelperCommand::A2dpDriver { address, enabled: true }) => a2dp::enable(address),
        Some(HelperCommand::A2dpDriver { address, enabled: false }) => a2dp::disable(address),
        Some(HelperCommand::TestSigning { enabled }) => a2dp::set_test_signing(enabled),
    }
}

#[cfg(windows)]
const fn windows_error_not_found() -> u32 {
    1168 // ERROR_NOT_FOUND
}

#[cfg(not(windows))]
fn run(_args: &[String]) -> i32 {
    eprintln!("hearsmith-helper only runs on Windows");
    1
}
