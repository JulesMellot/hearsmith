//! "Start with Windows": a value under
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` (no admin needed).

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW, RegOpenKeyExW,
    RegQueryValueExW, RegSetValueExW,
};
use windows::core::HSTRING;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE: &str = "Hearsmith";

fn open(access: windows::Win32::System::Registry::REG_SAM_FLAGS) -> Option<HKEY> {
    let mut key = HKEY::default();
    let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(RUN_KEY), None, access, &mut key) };
    (rc == ERROR_SUCCESS).then_some(key)
}

pub fn is_enabled() -> bool {
    let Some(key) = open(KEY_READ) else { return false };
    let rc = unsafe { RegQueryValueExW(key, &HSTRING::from(VALUE), None, None, None, None) };
    unsafe {
        let _ = RegCloseKey(key);
    }
    rc == ERROR_SUCCESS
}

pub fn set_enabled(enabled: bool) -> bool {
    let Some(key) = open(KEY_SET_VALUE) else { return false };
    let rc = unsafe {
        if enabled {
            let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
            let command = format!("\"{exe}\" --background");
            let bytes: Vec<u8> = command.encode_utf16().chain(Some(0)).flat_map(u16::to_le_bytes).collect();
            RegSetValueExW(key, &HSTRING::from(VALUE), None, REG_SZ, Some(&bytes))
        } else {
            RegDeleteValueW(key, &HSTRING::from(VALUE))
        }
    };
    unsafe {
        let _ = RegCloseKey(key);
    }
    rc == ERROR_SUCCESS
}
