//! Windows queries around the experimental A2DP driver (M3), shared by the
//! app (read-only checks) and the helper (installation).

use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SYSTEM_INFORMATION_CLASS};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_ALLCLASSES, DIGCF_PRESENT, HDEVINFO, SP_DEVINFO_DATA, SPDRP_SERVICE, SetupDiDestroyDeviceInfoList,
    SetupDiEnumDeviceInfo, SetupDiGetClassDevsW, SetupDiGetDeviceInstanceIdW, SetupDiGetDeviceRegistryPropertyW,
};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW};
use windows::core::w;

use crate::{A2DP_DRIVER_SERVICE, is_a2dp_instance};

/// The Bluetooth (`BTHENUM`) device nodes. Freed on drop.
pub struct BthDevices(pub HDEVINFO);

impl BthDevices {
    /// `present_only`: skip headsets that are off / out of range.
    pub fn open(present_only: bool) -> Option<Self> {
        let flags = if present_only { DIGCF_ALLCLASSES | DIGCF_PRESENT } else { DIGCF_ALLCLASSES };
        // SAFETY: constant enumerator name.
        unsafe { SetupDiGetClassDevsW(None, w!("BTHENUM"), None, flags) }.ok().map(Self)
    }

    /// Every node with its instance ID.
    pub fn iter(&self) -> impl Iterator<Item = (SP_DEVINFO_DATA, String)> + '_ {
        (0u32..).map_while(move |index| {
            let mut data = SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
            // SAFETY: valid set and out struct.
            unsafe { SetupDiEnumDeviceInfo(self.0, index, &mut data) }.ok()?;
            let mut id = [0u16; 512];
            let mut len = 0u32;
            // SAFETY: buffer of the given size.
            let ok = unsafe { SetupDiGetDeviceInstanceIdW(self.0, &data, Some(&mut id), Some(&mut len)) }.is_ok();
            let end = id.iter().position(|&c| c == 0).unwrap_or(id.len());
            Some((data, if ok { String::from_utf16_lossy(&id[..end]) } else { String::new() }))
        })
    }

    /// The A2DP node of the headset at `address`.
    pub fn find_a2dp(&self, address: u64) -> Option<SP_DEVINFO_DATA> {
        self.iter().find(|(_, id)| is_a2dp_instance(id, address)).map(|(data, _)| data)
    }

    /// Kernel service (driver) of a node, e.g. `BthA2dp`.
    pub fn service(&self, data: &SP_DEVINFO_DATA) -> Option<String> {
        let mut buffer = [0u8; 256];
        // SAFETY: buffer of the given size.
        unsafe { SetupDiGetDeviceRegistryPropertyW(self.0, data, SPDRP_SERVICE, None, Some(&mut buffer), None) }
            .ok()?;
        let wide: Vec<u16> = buffer.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
        let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
        Some(String::from_utf16_lossy(&wide[..end]))
    }

    /// Nodes currently driven by the Hearsmith driver.
    pub fn using_hearsmith(&self) -> usize {
        self.iter().filter(|(data, _)| self.uses_hearsmith(data)).count()
    }

    pub fn uses_hearsmith(&self, data: &SP_DEVINFO_DATA) -> bool {
        self.service(data).is_some_and(|s| s.eq_ignore_ascii_case(A2DP_DRIVER_SERVICE))
    }
}

impl Drop for BthDevices {
    fn drop(&mut self) {
        // SAFETY: set from SetupDiGetClassDevsW.
        unsafe {
            let _ = SetupDiDestroyDeviceInfoList(self.0);
        }
    }
}

/// Does the headset's A2DP node use the Hearsmith driver? `None` when the
/// node does not exist (not paired, or no A2DP).
pub fn uses_hearsmith_driver(address: u64) -> Option<bool> {
    let devices = BthDevices::open(false)?;
    let data = devices.find_a2dp(address)?;
    Some(devices.uses_hearsmith(&data))
}

/// Is Windows running in test mode right now (test-signed drivers load)?
pub fn test_signing_active() -> bool {
    #[repr(C)]
    struct CodeIntegrity {
        length: u32,
        options: u32,
    }
    const SYSTEM_CODE_INTEGRITY_INFORMATION: SYSTEM_INFORMATION_CLASS = SYSTEM_INFORMATION_CLASS(103);
    const CODEINTEGRITY_OPTION_TESTSIGN: u32 = 0x2;
    let mut info = CodeIntegrity { length: size_of::<CodeIntegrity>() as u32, options: 0 };
    let mut returned = 0u32;
    // SAFETY: buffer of the declared size.
    let status = unsafe {
        NtQuerySystemInformation(
            SYSTEM_CODE_INTEGRITY_INFORMATION,
            (&mut info as *mut CodeIntegrity).cast(),
            size_of::<CodeIntegrity>() as u32,
            &mut returned,
        )
    };
    status.is_ok() && info.options & CODEINTEGRITY_OPTION_TESTSIGN != 0
}

/// Secure Boot on: Windows refuses test mode.
pub fn secure_boot_enabled() -> bool {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: DWORD out buffer.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SYSTEM\CurrentControlSet\Control\SecureBoot\State"),
            w!("UEFISecureBootEnabled"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    result.is_ok() && value != 0
}
