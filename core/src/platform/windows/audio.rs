//! Audio endpoints (Core Audio / MMDevice API) and their change events.
//!
//! [`EndpointWatcher`] registers an `IMMNotificationClient`: Windows calls
//! it when an output appears, disappears, changes state or becomes the
//! default. Nothing runs in between.

use std::sync::Arc;

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    DEVICE_STATE, DEVICE_STATE_ACTIVE, EDataFlow, ERole, IMMDevice, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, MMDeviceEnumerator, eCapture, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::core::{GUID, PCWSTR, implement};

use super::Callback;

pub const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY =
    PROPERTYKEY { fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0), pid: 14 };
pub const PKEY_DEVICE_ENUMERATOR_NAME: PROPERTYKEY =
    PROPERTYKEY { fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0), pid: 24 };
pub const PKEY_DEVICE_CONTAINER_ID: PROPERTYKEY =
    PROPERTYKEY { fmtid: GUID::from_u128(0x8c7ed206_3f8a_4827_b3ab_ae9e1faefc6c), pid: 2 };
pub const PKEY_AUDIO_ENDPOINT_FORM_FACTOR: PROPERTYKEY =
    PROPERTYKEY { fmtid: GUID::from_u128(0x1da5d803_d492_4edd_8c23_e0c0ffee7f0e), pid: 0 };

/// `EndpointFormFactor::DigitalAudioDisplayDevice`: HDMI / DisplayPort.
pub const FORM_FACTOR_DIGITAL_DISPLAY: u32 = 9;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Render,
    Capture,
}

impl Flow {
    fn raw(self) -> EDataFlow {
        match self {
            Flow::Render => eRender,
            Flow::Capture => eCapture,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    /// Endpoint id, stable across reboots.
    pub id: String,
    pub name: String,
    pub flow: Flow,
    pub form_factor: u32,
    /// Container id (`{guid}`, lowercase without braces), shared by every
    /// node of a physical device: links a Bluetooth headset to its audio
    /// endpoints.
    pub container_id: Option<String>,
    /// Bus enumerator: `HDAUDIO`, `USB`, `BTHENUM` (A2DP), `BTHHFENUM` (HFP)...
    pub enumerator: Option<String>,
}

impl Endpoint {
    pub fn is_digital_display(&self) -> bool {
        self.form_factor == FORM_FACTOR_DIGITAL_DISPLAY
    }

    pub fn is_bluetooth_handsfree(&self) -> bool {
        self.enumerator.as_deref().is_some_and(|e| e.eq_ignore_ascii_case("BTHHFENUM"))
    }
}

/// Normalises a GUID string for comparisons (`{ABC-...}` → `abc-...`).
pub fn normalize_guid(s: &str) -> String {
    s.trim().trim_matches(['{', '}']).to_ascii_lowercase()
}

pub fn device_enumerator() -> windows::core::Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

/// Active endpoints of one direction.
pub fn list(flow: Flow) -> windows::core::Result<Vec<Endpoint>> {
    let enumerator = device_enumerator()?;
    unsafe {
        let collection = enumerator.EnumAudioEndpoints(flow.raw(), DEVICE_STATE_ACTIVE)?;
        let mut out = Vec::new();
        for i in 0..collection.GetCount()? {
            let device = collection.Item(i)?;
            if let Ok(endpoint) = read_endpoint(&device, flow) {
                out.push(endpoint);
            }
        }
        Ok(out)
    }
}

pub fn device_id(device: &IMMDevice) -> windows::core::Result<String> {
    unsafe {
        let raw = device.GetId()?;
        let id = raw.to_string().unwrap_or_default();
        CoTaskMemFree(Some(raw.0 as *const _));
        Ok(id)
    }
}

fn read_endpoint(device: &IMMDevice, flow: Flow) -> windows::core::Result<Endpoint> {
    let id = device_id(device)?;
    let store: IPropertyStore = unsafe { device.OpenPropertyStore(STGM_READ)? };
    let text = |key: &PROPERTYKEY| -> Option<String> {
        let value = unsafe { store.GetValue(key) }.ok()?;
        (!value.is_empty()).then(|| value.to_string())
    };
    let form_factor = unsafe { store.GetValue(&PKEY_AUDIO_ENDPOINT_FORM_FACTOR) }
        .ok()
        .and_then(|v| u32::try_from(&v).ok())
        .unwrap_or(u32::MAX);
    Ok(Endpoint {
        name: text(&PKEY_DEVICE_FRIENDLY_NAME).unwrap_or_else(|| id.clone()),
        id,
        flow,
        form_factor,
        container_id: text(&PKEY_DEVICE_CONTAINER_ID).map(|g| normalize_guid(&g)),
        enumerator: text(&PKEY_DEVICE_ENUMERATOR_NAME),
    })
}

#[implement(IMMNotificationClient)]
struct Client {
    callback: Callback,
}

impl IMMNotificationClient_Impl for Client_Impl {
    fn OnDeviceStateChanged(&self, _id: &PCWSTR, _state: DEVICE_STATE) -> windows::core::Result<()> {
        (self.callback)();
        Ok(())
    }

    fn OnDeviceAdded(&self, _id: &PCWSTR) -> windows::core::Result<()> {
        (self.callback)();
        Ok(())
    }

    fn OnDeviceRemoved(&self, _id: &PCWSTR) -> windows::core::Result<()> {
        (self.callback)();
        Ok(())
    }

    fn OnDefaultDeviceChanged(&self, _flow: EDataFlow, _role: ERole, _id: &PCWSTR) -> windows::core::Result<()> {
        (self.callback)();
        Ok(())
    }

    fn OnPropertyValueChanged(&self, _id: &PCWSTR, _key: &PROPERTYKEY) -> windows::core::Result<()> {
        // Fired often and rarely meaningful for us: ignored on purpose.
        Ok(())
    }
}

/// Calls `callback` (from a Windows thread) whenever audio endpoints change.
/// Unregisters on drop.
pub struct EndpointWatcher {
    enumerator: IMMDeviceEnumerator,
    client: IMMNotificationClient,
}

impl EndpointWatcher {
    pub fn start(callback: Callback) -> windows::core::Result<Self> {
        let enumerator = device_enumerator()?;
        let client: IMMNotificationClient = Client { callback: Arc::clone(&callback) }.into();
        unsafe { enumerator.RegisterEndpointNotificationCallback(&client)? };
        Ok(Self { enumerator, client })
    }
}

impl Drop for EndpointWatcher {
    fn drop(&mut self) {
        unsafe {
            let _ = self.enumerator.UnregisterEndpointNotificationCallback(&self.client);
        }
    }
}
