//! `CM_Register_Notification`: told when a display (and therefore an HDMI
//! sink and its EDID) arrives or leaves.

use std::ffi::c_void;

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_NOTIFY_ACTION, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER, CM_NOTIFY_FILTER_0, CM_NOTIFY_FILTER_0_0,
    CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE, CM_Register_Notification, CM_Unregister_Notification, CR_SUCCESS,
    HCMNOTIFICATION,
};
use windows::core::GUID;

use super::Callback;

/// `GUID_DEVINTERFACE_MONITOR`.
pub const GUID_DEVINTERFACE_MONITOR: GUID = GUID::from_u128(0xe6f07b5f_ee97_4a90_b076_33f57bf4eaa7);

pub struct DeviceInterfaceWatcher {
    handle: HCMNOTIFICATION,
    // Boxed twice so the pointer handed to Windows stays valid.
    _context: Box<Callback>,
}

unsafe extern "system" fn on_event(
    _notify: HCMNOTIFICATION,
    context: *const c_void,
    _action: CM_NOTIFY_ACTION,
    _data: *const CM_NOTIFY_EVENT_DATA,
    _size: u32,
) -> u32 {
    if !context.is_null() {
        let callback = unsafe { &*(context as *const Callback) };
        callback();
    }
    0 // ERROR_SUCCESS
}

impl DeviceInterfaceWatcher {
    /// Watches arrivals / removals of a device interface class.
    pub fn start(class: GUID, callback: Callback) -> Option<Self> {
        let context = Box::new(callback);
        let filter = CM_NOTIFY_FILTER {
            cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
            u: CM_NOTIFY_FILTER_0 { DeviceInterface: CM_NOTIFY_FILTER_0_0 { ClassGuid: class } },
            ..Default::default()
        };
        let mut handle = HCMNOTIFICATION::default();
        let ctx_ptr = &*context as *const Callback as *const c_void;
        let rc = unsafe { CM_Register_Notification(&filter, Some(ctx_ptr), Some(on_event), &mut handle) };
        (rc == CR_SUCCESS).then_some(Self { handle, _context: context })
    }

    pub fn monitors(callback: Callback) -> Option<Self> {
        Self::start(GUID_DEVINTERFACE_MONITOR, callback)
    }
}

impl Drop for DeviceInterfaceWatcher {
    fn drop(&mut self) {
        unsafe {
            let _ = CM_Unregister_Notification(self.handle);
        }
    }
}

// The handle is only used to unregister; the context is immutable.
unsafe impl Send for DeviceInterfaceWatcher {}
