//! Runs journal actions for real: winget for Store apps, the elevated
//! helper for Bluetooth services, the experimental driver and test mode.

use std::os::windows::ffi::OsStrExt;

use hearsmith_bt::{HelperCommand, a2dp_windows, exit, parse_mac, uuid16_of};
use hearsmith_core::actions::{Executor, SystemAction};
use hearsmith_core::{Error, Result};
use hearsmith_hdmi::{DOLBY_ACCESS, DTS_SOUND_UNBOUND, StoreApp};
use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
use windows::Win32::UI::Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{HSTRING, PCWSTR};

pub fn store_app(store_id: &str) -> Result<&'static StoreApp> {
    [&DOLBY_ACCESS, &DTS_SOUND_UNBOUND]
        .into_iter()
        .find(|a| a.store_id == store_id)
        .ok_or_else(|| Error::Invalid(format!("unknown store app {store_id}")))
}

fn bt_target(address: &str, service: &str) -> Result<(u64, u16)> {
    let addr = parse_mac(address).ok_or_else(|| Error::Invalid(format!("bad address {address}")))?;
    let svc = uuid16_of(service).ok_or_else(|| Error::Invalid(format!("bad service {service}")))?;
    Ok((addr, svc))
}

/// Runs the elevated helper for one command and waits for it.
pub fn run_helper(cmd: &HelperCommand) -> Result<()> {
    let exe = std::env::current_exe()?.with_file_name("hearsmith-helper.exe");
    if !exe.exists() {
        return Err(Error::Missing("hearsmith-helper.exe"));
    }
    let file: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
    let verb = HSTRING::from("runas");
    let params = HSTRING::from(cmd.to_args().join(" "));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        if let Err(e) = ShellExecuteExW(&mut info) {
            if e.code() == ERROR_CANCELLED.to_hresult() {
                return Err(Error::Cancelled);
            }
            return Err(Error::System(e.to_string()));
        }
        if info.hProcess.is_invalid() {
            return Err(Error::System("helper did not start".into()));
        }
        let waited = WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 1u32;
        let _ = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        if waited != WAIT_OBJECT_0 {
            return Err(Error::System("helper did not finish".into()));
        }
        match code as i32 {
            // Restarts are announced by the caller (test mode).
            exit::OK | exit::RESTART_NEEDED => Ok(()),
            exit::NOT_FOUND => Err(Error::System("Bluetooth device not found".into())),
            exit::NO_PACKAGE => Err(Error::Missing("a2dp-package")),
            exit::TEST_MODE_OFF => Err(Error::System("Windows test mode is off".into())),
            exit::SECURE_BOOT => Err(Error::System("Secure Boot forbids test mode".into())),
            other => Err(Error::System(format!("helper failed with code {other}"))),
        }
    }
}

pub struct SystemExecutor;

impl Executor for SystemExecutor {
    fn is_in_effect(&mut self, action: &SystemAction) -> Result<bool> {
        Ok(match action {
            SystemAction::InstallStoreApp { store_id, .. } => {
                hearsmith_hdmi::windows::is_installed(store_app(store_id)?)
            }
            SystemAction::UninstallStoreApp { store_id, .. } => {
                !hearsmith_hdmi::windows::is_installed(store_app(store_id)?)
            }
            SystemAction::SetBluetoothService { address, service, enabled } => {
                let (addr, svc) = bt_target(address, service)?;
                hearsmith_bt::windows::service_enabled(addr, svc) == Some(*enabled)
            }
            SystemAction::UseA2dpDriver { address, enabled } => {
                let addr = parse_mac(address).ok_or_else(|| Error::Invalid(format!("bad address {address}")))?;
                a2dp_windows::uses_hearsmith_driver(addr).unwrap_or(false) == *enabled
            }
            SystemAction::SetTestSigning { enabled } => a2dp_windows::test_signing_active() == *enabled,
        })
    }

    fn execute(&mut self, action: &SystemAction) -> Result<()> {
        match action {
            SystemAction::InstallStoreApp { store_id, .. } => hearsmith_hdmi::windows::install(store_app(store_id)?),
            SystemAction::UninstallStoreApp { store_id, .. } => {
                hearsmith_hdmi::windows::uninstall(store_app(store_id)?)
            }
            SystemAction::SetBluetoothService { address, service, enabled } => {
                let (address, service) = bt_target(address, service)?;
                run_helper(&HelperCommand::SetService { address, service, enabled: *enabled })
            }
            SystemAction::UseA2dpDriver { address, enabled } => {
                let address = parse_mac(address).ok_or_else(|| Error::Invalid(format!("bad address {address}")))?;
                run_helper(&HelperCommand::A2dpDriver { address, enabled: *enabled })
            }
            SystemAction::SetTestSigning { enabled } => run_helper(&HelperCommand::TestSigning { enabled: *enabled }),
        }
    }
}
