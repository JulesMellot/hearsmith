//! Paired Bluetooth devices, through `Windows.Devices.Enumeration.DeviceWatcher`.
//!
//! The watcher keeps an up-to-date list of paired Bluetooth (classic)
//! devices and calls back when one is paired, removed, connected or
//! disconnected.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use windows::Devices::Enumeration::{DeviceInformation, DeviceInformationKind, DeviceInformationUpdate, DeviceWatcher};
use windows::Foundation::Collections::{IIterable, IMapView};
use windows::Foundation::{IPropertyValue, PropertyType, TypedEventHandler};
use windows::core::{HSTRING, IInspectable, Interface};

use super::Callback;
use super::audio::normalize_guid;

/// Paired Bluetooth classic devices (association endpoints).
const AQS_PAIRED_BLUETOOTH: &str = "System.Devices.Aep.ProtocolId:=\"{e0cbf06c-cd8b-4647-bb8a-263b43f0f974}\" \
     AND System.Devices.Aep.IsPaired:=System.StructuredQueryType.Boolean#True";

const PROP_ADDRESS: &str = "System.Devices.Aep.DeviceAddress";
const PROP_CONNECTED: &str = "System.Devices.Aep.IsConnected";
const PROP_MAJOR_CLASS: &str = "System.Devices.Aep.Bluetooth.Cod.Major";
const PROP_CONTAINER: &str = "System.Devices.Aep.ContainerId";

/// Class of Device, major class "Audio/Video".
pub const MAJOR_CLASS_AUDIO_VIDEO: u32 = 4;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BluetoothDevice {
    /// DeviceInformation id (association endpoint).
    pub id: String,
    pub name: String,
    /// `aa:bb:cc:dd:ee:ff`.
    pub address: String,
    pub connected: bool,
    pub major_class: Option<u32>,
    /// Lowercase GUID without braces.
    pub container_id: Option<String>,
}

impl BluetoothDevice {
    /// Headphones, speakers, soundbars... Devices that do not report a class
    /// are kept (some headsets omit it).
    pub fn is_audio(&self) -> bool {
        self.major_class.is_none_or(|c| c == MAJOR_CLASS_AUDIO_VIDEO)
    }
}

type Devices = Arc<Mutex<BTreeMap<String, BluetoothDevice>>>;

pub struct BluetoothWatcher {
    watcher: DeviceWatcher,
    devices: Devices,
}

fn value(props: &IMapView<HSTRING, IInspectable>, key: &str) -> Option<IPropertyValue> {
    let key = HSTRING::from(key);
    if !props.HasKey(&key).ok()? {
        return None;
    }
    props.Lookup(&key).ok()?.cast::<IPropertyValue>().ok()
}

fn read_string(v: &IPropertyValue) -> Option<String> {
    v.GetString().ok().map(|s| s.to_string_lossy())
}

fn read_number(v: &IPropertyValue) -> Option<u32> {
    match v.Type().ok()? {
        PropertyType::UInt8 => v.GetUInt8().ok().map(u32::from),
        PropertyType::UInt16 => v.GetUInt16().ok().map(u32::from),
        PropertyType::UInt32 => v.GetUInt32().ok(),
        PropertyType::Int32 => v.GetInt32().ok().map(|n| n as u32),
        _ => None,
    }
}

fn apply_props(dev: &mut BluetoothDevice, props: &IMapView<HSTRING, IInspectable>) {
    if let Some(addr) = value(props, PROP_ADDRESS).as_ref().and_then(read_string) {
        dev.address = addr.to_ascii_lowercase();
    }
    if let Some(connected) = value(props, PROP_CONNECTED).and_then(|v| v.GetBoolean().ok()) {
        dev.connected = connected;
    }
    if let Some(major) = value(props, PROP_MAJOR_CLASS).as_ref().and_then(read_number) {
        dev.major_class = Some(major);
    }
    if let Some(guid) = value(props, PROP_CONTAINER).and_then(|v| v.GetGuid().ok()) {
        dev.container_id = Some(normalize_guid(&format!("{guid:?}")));
    }
}

impl BluetoothWatcher {
    pub fn start(callback: Callback) -> windows::core::Result<Self> {
        let props: IIterable<HSTRING> = vec![
            HSTRING::from(PROP_ADDRESS),
            HSTRING::from(PROP_CONNECTED),
            HSTRING::from(PROP_MAJOR_CLASS),
            HSTRING::from(PROP_CONTAINER),
        ]
        .into();
        let watcher = DeviceInformation::CreateWatcherWithKindAqsFilterAndAdditionalProperties(
            &HSTRING::from(AQS_PAIRED_BLUETOOTH),
            &props,
            DeviceInformationKind::AssociationEndpoint,
        )?;
        let devices: Devices = Arc::default();

        {
            let devices = Arc::clone(&devices);
            let callback = Arc::clone(&callback);
            watcher.Added(&TypedEventHandler::<DeviceWatcher, DeviceInformation>::new(move |_, info| {
                if let Some(info) = info.as_ref() {
                    let mut dev = BluetoothDevice {
                        id: info.Id()?.to_string_lossy(),
                        name: info.Name()?.to_string_lossy(),
                        ..Default::default()
                    };
                    apply_props(&mut dev, &info.Properties()?);
                    devices.lock().unwrap().insert(dev.id.clone(), dev);
                    callback();
                }
                Ok(())
            }))?;
        }
        {
            let devices = Arc::clone(&devices);
            let callback = Arc::clone(&callback);
            watcher.Updated(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, update| {
                if let Some(update) = update.as_ref() {
                    let id = update.Id()?.to_string_lossy();
                    let props = update.Properties()?;
                    let changed = {
                        let mut map = devices.lock().unwrap();
                        match map.get_mut(&id) {
                            Some(dev) => {
                                let before = dev.clone();
                                apply_props(dev, &props);
                                *dev != before
                            }
                            None => false,
                        }
                    };
                    if changed {
                        callback();
                    }
                }
                Ok(())
            }))?;
        }
        {
            let devices = Arc::clone(&devices);
            let callback = Arc::clone(&callback);
            watcher.Removed(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, update| {
                if let Some(update) = update.as_ref() {
                    devices.lock().unwrap().remove(&update.Id()?.to_string_lossy());
                    callback();
                }
                Ok(())
            }))?;
        }
        watcher.Start()?;
        Ok(Self { watcher, devices })
    }

    /// Current list of paired audio devices.
    pub fn audio_devices(&self) -> Vec<BluetoothDevice> {
        self.devices.lock().unwrap().values().filter(|d| d.is_audio()).cloned().collect()
    }
}

impl Drop for BluetoothWatcher {
    fn drop(&mut self) {
        let _ = self.watcher.Stop();
    }
}
