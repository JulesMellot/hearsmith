//! The `HearsmithA2dp` Windows service (LocalSystem, installed by
//! hearsmith-helper only when the user enables the experimental driver).
//!
//! Event-driven: device-interface arrivals and Bluetooth link events come
//! from `CM_Register_Notification`; everything else from the driver.
//!
//! `hearsmith-a2dp-service --console` runs it in a terminal for debugging.

use super::device::{self, Device};
use super::ioctl::{self, Driver};
use crate::status::{DeviceStatus, FORMAT_VERSION, SETTINGS_FILE, STATUS_FILE, SettingsFile, StatusFile};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::Devices::Bluetooth::{
    BLUETOOTH_FIND_RADIO_PARAMS, BTH_HCI_EVENT_INFO, BluetoothFindFirstRadio, BluetoothFindNextRadio,
    BluetoothFindRadioClose, GUID_BLUETOOTH_HCI_EVENT,
};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_NOTIFY_ACTION, CM_NOTIFY_ACTION_DEVICECUSTOMEVENT, CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL,
    CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER, CM_NOTIFY_FILTER_TYPE_DEVICEHANDLE, CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
    CM_Register_Notification, CR_SUCCESS, HCMNOTIFICATION,
};
use windows::Win32::Foundation::{ERROR_CALL_NOT_IMPLEMENTED, HANDLE, NO_ERROR};
use windows::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_CONTROL_INTERROGATE,
    SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS,
    SERVICE_STATUS_CURRENT_STATE, SERVICE_STATUS_HANDLE, SERVICE_STOP_PENDING, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW,
    SERVICE_WIN32_OWN_PROCESS, SetServiceStatus, StartServiceCtrlDispatcherW,
};
use windows_core::{PWSTR, w};

pub const SERVICE_NAME: &str = "HearsmithA2dp";
const HCI_CONNECTION_TYPE_ACL: u8 = 1;
const LOG_LIMIT: u64 = 1024 * 1024;

pub enum Msg {
    /// A driver instance appeared: look for new headsets.
    Rescan,
    /// Bluetooth link up / down (from the radio).
    Link {
        address: u64,
        connected: bool,
    },
    Exited(u64),
    Stop,
}

/// `%ProgramData%\Hearsmith\A2DP`
pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("ProgramData").map_or_else(|| PathBuf::from(r"C:\ProgramData"), PathBuf::from);
    base.join("Hearsmith").join("A2DP")
}

static LOG: Mutex<()> = Mutex::new(());

/// Appends one line to `service.log` (kept under 1 MiB, one backup).
pub fn log(line: &str) {
    let _guard = LOG.lock();
    let path = data_dir().join("service.log");
    if fs::metadata(&path).is_ok_and(|m| m.len() > LOG_LIMIT) {
        let _ = fs::rename(&path, path.with_extension("log.1"));
    }
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{secs} {line}");
    }
    if CONSOLE.get().is_some() {
        eprintln!("{line}");
    }
}

static CONSOLE: OnceLock<()> = OnceLock::new();

/// status.json writer and settings.json reader.
pub struct Board {
    status: Mutex<StatusFile>,
}

impl Board {
    fn new() -> Self {
        let board = Self { status: Mutex::new(StatusFile { version: FORMAT_VERSION, ..Default::default() }) };
        board.write(&board.status.lock().unwrap_or_else(|e| e.into_inner()));
        board
    }

    pub fn settings(&self) -> SettingsFile {
        fs::read(data_dir().join(SETTINGS_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn set(&self, key: &str, status: DeviceStatus) {
        let mut file = self.status.lock().unwrap_or_else(|e| e.into_inner());
        file.devices.insert(key.to_owned(), status);
        self.write(&file);
    }

    pub fn remove(&self, key: &str) {
        let mut file = self.status.lock().unwrap_or_else(|e| e.into_inner());
        file.devices.remove(key);
        self.write(&file);
    }

    /// Atomic replace, so the app never reads half a file.
    fn write(&self, file: &StatusFile) {
        let dir = data_dir();
        let tmp = dir.join("status.json.tmp");
        if let Ok(json) = serde_json::to_vec_pretty(file)
            && fs::write(&tmp, json).is_ok()
        {
            let _ = fs::rename(&tmp, dir.join(STATUS_FILE));
        }
    }
}

/// Keeps a CM notification registration (and its radio handle) alive.
struct Registration {
    _handle: HCMNOTIFICATION,
    _radio: Option<RadioHandle>,
}

/// A radio handle kept open while registered for its events.
struct RadioHandle(HANDLE);

impl Drop for RadioHandle {
    fn drop(&mut self) {
        // SAFETY: handle from BluetoothFindFirstRadio / NextRadio.
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

unsafe extern "system" fn on_notify(
    _handle: HCMNOTIFICATION,
    context: *const core::ffi::c_void,
    action: CM_NOTIFY_ACTION,
    data: *const CM_NOTIFY_EVENT_DATA,
    size: u32,
) -> u32 {
    // SAFETY: context is the leaked `Sender<Msg>` from `register`.
    let tx = unsafe { &*context.cast::<Sender<Msg>>() };
    if action == CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL {
        let _ = tx.send(Msg::Rescan);
    } else if action == CM_NOTIFY_ACTION_DEVICECUSTOMEVENT && !data.is_null() {
        // SAFETY: the system passes `size` valid bytes at `data`.
        let event = unsafe { &(*data).u.DeviceHandle };
        let header = std::mem::offset_of!(CM_NOTIFY_EVENT_DATA, u)
            + std::mem::offset_of!(
                windows::Win32::Devices::DeviceAndDriverInstallation::CM_NOTIFY_EVENT_DATA_0_1,
                Data
            );
        if event.EventGuid == GUID_BLUETOOTH_HCI_EVENT
            && event.DataSize as usize >= size_of::<BTH_HCI_EVENT_INFO>()
            && size as usize >= header + size_of::<BTH_HCI_EVENT_INFO>()
        {
            // SAFETY: bounds checked above; the payload may be unaligned.
            let info = unsafe { event.Data.as_ptr().cast::<BTH_HCI_EVENT_INFO>().read_unaligned() };
            if info.connectionType == HCI_CONNECTION_TYPE_ACL {
                let _ = tx.send(Msg::Link { address: info.bthAddress, connected: info.connected != 0 });
            }
        }
    }
    NO_ERROR.0
}

fn register(filter: &CM_NOTIFY_FILTER, tx: &'static Sender<Msg>) -> Option<HCMNOTIFICATION> {
    let mut handle = HCMNOTIFICATION::default();
    // SAFETY: filter and context outlive the registration (static sender).
    let result = unsafe {
        CM_Register_Notification(filter, Some((tx as *const Sender<Msg>).cast()), Some(on_notify), &mut handle)
    };
    (result == CR_SUCCESS).then_some(handle)
}

fn register_all(tx: &'static Sender<Msg>) -> Vec<Registration> {
    let mut out = Vec::new();

    let mut filter = CM_NOTIFY_FILTER {
        cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
        FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
        ..Default::default()
    };
    filter.u.DeviceInterface.ClassGuid = ioctl::INTERFACE_GUID;
    match register(&filter, tx) {
        Some(handle) => out.push(Registration { _handle: handle, _radio: None }),
        None => log("could not watch for driver arrivals"),
    }

    // Link events from every Bluetooth radio.
    let params = BLUETOOTH_FIND_RADIO_PARAMS { dwSize: size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32 };
    let mut radio = HANDLE::default();
    // SAFETY: valid params and out pointer.
    let Ok(find) = (unsafe { BluetoothFindFirstRadio(&params, &mut radio) }) else {
        log("no Bluetooth radio found");
        return out;
    };
    loop {
        let mut filter = CM_NOTIFY_FILTER {
            cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEHANDLE,
            ..Default::default()
        };
        filter.u.DeviceHandle.hTarget = radio;
        match register(&filter, tx) {
            Some(handle) => out.push(Registration { _handle: handle, _radio: Some(RadioHandle(radio)) }),
            None => log("could not watch a Bluetooth radio"),
        }
        let mut next = HANDLE::default();
        // SAFETY: valid find handle and out pointer.
        if unsafe { BluetoothFindNextRadio(find, &mut next) }.is_err() {
            break;
        }
        radio = next;
    }
    // SAFETY: handle from BluetoothFindFirstRadio.
    unsafe {
        let _ = BluetoothFindRadioClose(find);
    }
    out
}

/// The service body; returns when `Msg::Stop` arrives.
fn run(tx: &'static Sender<Msg>, rx: mpsc::Receiver<Msg>) {
    let _ = fs::create_dir_all(data_dir());
    log(&format!("service {} started", env!("CARGO_PKG_VERSION")));
    let board = Arc::new(Board::new());
    let _registrations = register_all(tx);
    let mut devices: HashMap<u64, Device> = HashMap::new();
    let _ = tx.send(Msg::Rescan);

    while let Ok(msg) = rx.recv() {
        match msg {
            Msg::Rescan => match Driver::open().and_then(|d| d.list_devices()) {
                Ok(addresses) => {
                    for address in addresses {
                        if devices.contains_key(&address) {
                            continue;
                        }
                        match device::spawn(address, board.clone(), tx.clone()) {
                            Ok(device) => {
                                devices.insert(address, device);
                            }
                            Err(e) => log(&format!("cannot start headset worker: {e}")),
                        }
                    }
                }
                // No headset uses the driver right now: wait for an arrival.
                Err(e) => log(&format!("driver not available: {e}")),
            },
            Msg::Link { address, connected } => {
                if connected && let Some(device) = devices.get(&address) {
                    let _ = device.input.send(crate::worker::Input::AclConnected);
                }
            }
            Msg::Exited(address) => {
                if let Some(device) = devices.remove(&address) {
                    let _ = device.join.join();
                }
            }
            Msg::Stop => break,
        }
    }

    for device in devices.values() {
        let _ = device.input.send(crate::worker::Input::Shutdown);
    }
    for (_, device) in devices.drain() {
        let _ = device.join.join();
    }
    log("service stopped");
}

fn channel() -> (&'static Sender<Msg>, mpsc::Receiver<Msg>) {
    static TX: OnceLock<Sender<Msg>> = OnceLock::new();
    let (tx, rx) = mpsc::channel();
    let tx = TX.get_or_init(|| tx);
    (tx, rx)
}

static STATUS_HANDLE: OnceLock<usize> = OnceLock::new();
static STOP: OnceLock<&'static Sender<Msg>> = OnceLock::new();

fn report(state: SERVICE_STATUS_CURRENT_STATE) {
    let Some(&handle) = STATUS_HANDLE.get() else { return };
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING { SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN } else { 0 },
        dwWaitHint: 5000,
        ..Default::default()
    };
    // SAFETY: handle from RegisterServiceCtrlHandlerExW.
    unsafe {
        let _ = SetServiceStatus(SERVICE_STATUS_HANDLE(handle as *mut _), &status);
    }
}

unsafe extern "system" fn on_control(
    control: u32,
    _event: u32,
    _data: *mut core::ffi::c_void,
    _context: *mut core::ffi::c_void,
) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            report(SERVICE_STOP_PENDING);
            if let Some(tx) = STOP.get() {
                let _ = tx.send(Msg::Stop);
            }
            NO_ERROR.0
        }
        SERVICE_CONTROL_INTERROGATE => NO_ERROR.0,
        _ => ERROR_CALL_NOT_IMPLEMENTED.0,
    }
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
    // SAFETY: constant name, static handler.
    let Ok(handle) = (unsafe { RegisterServiceCtrlHandlerExW(w!("HearsmithA2dp"), Some(on_control), None) }) else {
        return;
    };
    let _ = STATUS_HANDLE.set(handle.0 as usize);
    report(SERVICE_START_PENDING);
    let (tx, rx) = channel();
    let _ = STOP.set(tx);
    report(SERVICE_RUNNING);
    run(tx, rx);
    report(SERVICE_STOPPED);
}

/// Entry point of `hearsmith-a2dp-service`. Returns the exit code.
pub fn main() -> i32 {
    if std::env::args().any(|a| a == "--console") {
        let _ = CONSOLE.set(());
        let (tx, rx) = channel();
        let stop = tx.clone();
        // Ends with Enter (Ctrl+C kills the process, which is fine too).
        std::thread::spawn(move || {
            let _ = std::io::stdin().read_line(&mut String::new());
            let _ = stop.send(Msg::Stop);
        });
        run(tx, rx);
        return 0;
    }
    let mut name: Vec<u16> = SERVICE_NAME.encode_utf16().chain([0]).collect();
    let table = [
        SERVICE_TABLE_ENTRYW { lpServiceName: PWSTR(name.as_mut_ptr()), lpServiceProc: Some(service_main) },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    // SAFETY: the table and name live until the dispatcher returns.
    match unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } {
        Ok(()) => 0,
        Err(_) => {
            eprintln!("Run by the Windows service manager, or with --console.");
            1
        }
    }
}
