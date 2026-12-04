//! Windows side of M2.
//!
//! * Hands-Free service state: `BluetoothEnumerateInstalledServices` (read,
//!   standard user) and `BluetoothSetServiceState` (write, needs admin: only
//!   the helper calls it).
//! * Which apps hold the headset microphone: audio sessions on the
//!   Hands-Free capture endpoint (enumerator `BTHHFENUM`) of the device.
//! * [`SessionWatcher`]: session notifications for those endpoints. Windows
//!   only delivers them to an MTA thread, so the watcher owns one, which
//!   sleeps on a channel between rescans.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;

use hearsmith_core::model::HandsFreeState;
use hearsmith_core::platform::windows::Callback;
use hearsmith_core::platform::windows::audio::{self, Flow};
use windows::Win32::Devices::Bluetooth::{
    BLUETOOTH_ADDRESS, BLUETOOTH_ADDRESS_0, BLUETOOTH_DEVICE_INFO, BLUETOOTH_FIND_RADIO_PARAMS,
    BLUETOOTH_SERVICE_DISABLE, BLUETOOTH_SERVICE_ENABLE, BluetoothEnumerateInstalledServices, BluetoothFindFirstRadio,
    BluetoothFindNextRadio, BluetoothFindRadioClose, BluetoothGetDeviceInfo, BluetoothSetServiceState,
};
use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, S_OK};
use windows::Win32::Media::Audio::{
    AudioSessionDisconnectReason, AudioSessionState, AudioSessionStateActive, IAudioSessionControl,
    IAudioSessionControl2, IAudioSessionEvents, IAudioSessionEvents_Impl, IAudioSessionManager2,
    IAudioSessionNotification, IAudioSessionNotification_Impl,
};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::core::{BOOL, GUID, HSTRING, Interface, PCWSTR, PWSTR, Ref, implement};

use crate::{HANDSFREE_UUID16, app_display_name};

// ---------------------------------------------------------------------------
// Bluetooth services

fn service_guid(uuid16: u16) -> GUID {
    GUID::from_u128(0x0000_0000_0000_1000_8000_0080_5f9b_34fb | (u128::from(uuid16) << 96))
}

/// Calls `f` with each radio until it returns `Some`.
fn with_radios<T>(mut f: impl FnMut(HANDLE) -> Option<T>) -> Option<T> {
    let params = BLUETOOTH_FIND_RADIO_PARAMS { dwSize: size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32 };
    let mut radio = HANDLE::default();
    let find = unsafe { BluetoothFindFirstRadio(&params, &mut radio) }.ok()?;
    let mut result;
    loop {
        result = f(radio);
        unsafe {
            let _ = CloseHandle(radio);
        }
        if result.is_some() || unsafe { BluetoothFindNextRadio(find, &mut radio) }.is_err() {
            break;
        }
    }
    unsafe {
        let _ = BluetoothFindRadioClose(find);
    }
    result
}

fn device_info(radio: HANDLE, address: u64) -> Option<BLUETOOTH_DEVICE_INFO> {
    let mut info = BLUETOOTH_DEVICE_INFO {
        dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
        Address: BLUETOOTH_ADDRESS { Anonymous: BLUETOOTH_ADDRESS_0 { ullLong: address } },
        ..Default::default()
    };
    (unsafe { BluetoothGetDeviceInfo(Some(radio), &mut info) } == ERROR_SUCCESS.0).then_some(info)
}

/// Is a service (e.g. Hands-Free) enabled for this paired device?
pub fn service_enabled(address: u64, uuid16: u16) -> Option<bool> {
    let wanted = service_guid(uuid16);
    with_radios(|radio| {
        let info = device_info(radio, address)?;
        let mut guids = [GUID::zeroed(); 64];
        let mut count = guids.len() as u32;
        let rc =
            unsafe { BluetoothEnumerateInstalledServices(Some(radio), &info, &mut count, Some(guids.as_mut_ptr())) };
        (rc == ERROR_SUCCESS.0).then(|| guids[..count as usize].contains(&wanted))
    })
}

pub fn handsfree_state(address: u64) -> HandsFreeState {
    match service_enabled(address, HANDSFREE_UUID16) {
        Some(true) => HandsFreeState::Enabled,
        Some(false) => HandsFreeState::Disabled,
        None => HandsFreeState::Unknown,
    }
}

/// Enables or disables a service. **Requires administrator rights**: only
/// called from the helper. Returns the Win32 error code on failure.
pub fn set_service(address: u64, uuid16: u16, enabled: bool) -> Result<(), u32> {
    let guid = service_guid(uuid16);
    let flags = if enabled { BLUETOOTH_SERVICE_ENABLE } else { BLUETOOTH_SERVICE_DISABLE };
    with_radios(|radio| {
        let info = device_info(radio, address)?;
        let rc = unsafe { BluetoothSetServiceState(Some(radio), &info, &guid, flags) };
        Some(if rc == ERROR_SUCCESS.0 { Ok(()) } else { Err(rc) })
    })
    .unwrap_or(Err(windows::Win32::Foundation::ERROR_NOT_FOUND.0))
}

// ---------------------------------------------------------------------------
// Microphone users

fn process_name(pid: u32) -> Option<String> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(process);
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}

fn session_manager(endpoint_id: &str) -> Option<IAudioSessionManager2> {
    let enumerator = audio::device_enumerator().ok()?;
    unsafe {
        let device = enumerator.GetDevice(&HSTRING::from(endpoint_id)).ok()?;
        device.Activate(CLSCTX_ALL, None).ok()
    }
}

fn handsfree_capture_endpoints(container_id: Option<&str>) -> Vec<audio::Endpoint> {
    audio::list(Flow::Capture)
        .unwrap_or_default()
        .into_iter()
        .filter(|e| e.is_bluetooth_handsfree())
        .filter(|e| container_id.is_none_or(|c| e.container_id.as_deref() == Some(c)))
        .collect()
}

/// Apps currently recording from the Hands-Free microphone of the device
/// with this container id. These are what force phone-quality audio.
pub fn mic_users(container_id: &str) -> Vec<String> {
    let mut names = Vec::new();
    for endpoint in handsfree_capture_endpoints(Some(container_id)) {
        let Some(manager) = session_manager(&endpoint.id) else { continue };
        let Ok(sessions) = (unsafe { manager.GetSessionEnumerator() }) else { continue };
        let count = unsafe { sessions.GetCount() }.unwrap_or(0);
        for i in 0..count {
            let Ok(control) = (unsafe { sessions.GetSession(i) }) else { continue };
            let Ok(control2) = control.cast::<IAudioSessionControl2>() else { continue };
            unsafe {
                if control2.IsSystemSoundsSession() == S_OK {
                    continue;
                }
                if control2.GetState().ok() != Some(AudioSessionStateActive) {
                    continue;
                }
                let name = control2
                    .GetProcessId()
                    .ok()
                    .filter(|pid| *pid != 0)
                    .and_then(process_name)
                    .map(|p| app_display_name(&p));
                if let Some(name) = name
                    && !names.contains(&name)
                {
                    names.push(name);
                }
            }
        }
    }
    names
}

// ---------------------------------------------------------------------------
// Session watcher

#[implement(IAudioSessionNotification)]
struct NewSession {
    callback: Callback,
    sender: Sender<Msg>,
}

impl IAudioSessionNotification_Impl for NewSession_Impl {
    fn OnSessionCreated(&self, session: Ref<IAudioSessionControl>) -> windows::core::Result<()> {
        if let Some(session) = session.as_ref() {
            let _ = self.sender.send(Msg::Watch(session.clone()));
        }
        (self.callback)();
        Ok(())
    }
}

#[implement(IAudioSessionEvents)]
struct SessionEvents {
    callback: Callback,
}

impl IAudioSessionEvents_Impl for SessionEvents_Impl {
    fn OnDisplayNameChanged(&self, _: &PCWSTR, _: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnIconPathChanged(&self, _: &PCWSTR, _: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnSimpleVolumeChanged(&self, _: f32, _: BOOL, _: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnChannelVolumeChanged(&self, _: u32, _: *const f32, _: u32, _: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnGroupingParamChanged(&self, _: *const GUID, _: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnStateChanged(&self, _: AudioSessionState) -> windows::core::Result<()> {
        (self.callback)();
        Ok(())
    }
    fn OnSessionDisconnected(&self, _: AudioSessionDisconnectReason) -> windows::core::Result<()> {
        (self.callback)();
        Ok(())
    }
}

enum Msg {
    Rescan,
    Watch(IAudioSessionControl),
    Stop,
}

// `IAudioSessionControl` is agile; the enum only moves it to the MTA thread.
unsafe impl Send for Msg {}

/// Watches microphone sessions on every Bluetooth Hands-Free endpoint and
/// calls back when one starts or stops.
pub struct SessionWatcher {
    sender: Sender<Msg>,
    thread: Option<JoinHandle<()>>,
}

impl SessionWatcher {
    pub fn spawn(callback: Callback) -> Self {
        let (sender, receiver) = channel();
        let thread_sender = sender.clone();
        let thread = std::thread::Builder::new()
            .name("hearsmith-sessions".into())
            .spawn(move || run(callback, thread_sender, receiver))
            .ok();
        let _ = sender.send(Msg::Rescan);
        Self { sender, thread }
    }

    /// Re-attaches to the current Hands-Free endpoints (call after audio
    /// endpoints changed).
    pub fn rescan(&self) {
        let _ = self.sender.send(Msg::Rescan);
    }
}

impl Drop for SessionWatcher {
    fn drop(&mut self) {
        let _ = self.sender.send(Msg::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Registrations {
    managers: Vec<(IAudioSessionManager2, IAudioSessionNotification)>,
    sessions: Vec<(IAudioSessionControl, IAudioSessionEvents)>,
}

impl Registrations {
    fn clear(&mut self) {
        unsafe {
            for (manager, notification) in self.managers.drain(..) {
                let _ = manager.UnregisterSessionNotification(&notification);
            }
            for (session, events) in self.sessions.drain(..) {
                let _ = session.UnregisterAudioSessionNotification(&events);
            }
        }
    }

    fn watch_session(&mut self, session: IAudioSessionControl, callback: &Callback) {
        let events: IAudioSessionEvents = SessionEvents { callback: Arc::clone(callback) }.into();
        if unsafe { session.RegisterAudioSessionNotification(&events) }.is_ok() {
            self.sessions.push((session, events));
        }
    }
}

fn run(callback: Callback, sender: Sender<Msg>, receiver: Receiver<Msg>) {
    // Session notifications are only delivered to MTA threads.
    if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
        return;
    }
    let mut regs = Registrations { managers: Vec::new(), sessions: Vec::new() };
    while let Ok(msg) = receiver.recv() {
        match msg {
            Msg::Stop => break,
            Msg::Watch(session) => regs.watch_session(session, &callback),
            Msg::Rescan => {
                regs.clear();
                for endpoint in handsfree_capture_endpoints(None) {
                    let Some(manager) = session_manager(&endpoint.id) else { continue };
                    // The enumerator must be created once before
                    // notifications start flowing (documented quirk).
                    if let Ok(sessions) = unsafe { manager.GetSessionEnumerator() } {
                        let count = unsafe { sessions.GetCount() }.unwrap_or(0);
                        for i in 0..count {
                            if let Ok(s) = unsafe { sessions.GetSession(i) } {
                                regs.watch_session(s, &callback);
                            }
                        }
                    }
                    let notification: IAudioSessionNotification =
                        NewSession { callback: Arc::clone(&callback), sender: sender.clone() }.into();
                    if unsafe { manager.RegisterSessionNotification(&notification) }.is_ok() {
                        regs.managers.push((manager, notification));
                    }
                }
            }
        }
    }
    regs.clear();
    drop(regs);
    unsafe { CoUninitialize() };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handsfree_guid() {
        assert_eq!(service_guid(0x111E), GUID::from_u128(0x0000111e_0000_1000_8000_00805f9b34fb));
    }
}
