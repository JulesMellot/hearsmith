//! Mirror of `driver/include/hsa2dp_ioctl.h`. Keep both in sync and bump
//! `INTERFACE_VERSION` on any change.

use std::io;
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::{CancelIoEx, DeviceIoControl};
use windows_core::w;

pub const INTERFACE_VERSION: u32 = 1;

/// `GUID_DEVINTERFACE_HEARSMITH_A2DP`
pub const INTERFACE_GUID: windows_core::GUID = windows_core::GUID::from_u128(0x5d3a1c2e_8e4b_4e0c_9f31_6a2b7c1d4e58);

const fn ctl(n: u32) -> u32 {
    // CTL_CODE(FILE_DEVICE_UNKNOWN, 0x900 + n, METHOD_BUFFERED, FILE_READ_DATA | FILE_WRITE_DATA)
    (0x22 << 16) | (3 << 14) | ((0x900 + n) << 2)
}

const IOCTL_LIST_DEVICES: u32 = ctl(0);
const IOCTL_WAIT_EVENT: u32 = ctl(1);
const IOCTL_CONNECT: u32 = ctl(2);
const IOCTL_DISCONNECT: u32 = ctl(3);
const IOCTL_SEND: u32 = ctl(4);
const IOCTL_RECEIVE: u32 = ctl(5);
const IOCTL_READ_PCM: u32 = ctl(6);
const IOCTL_SET_STATUS: u32 = ctl(7);

pub const CHANNEL_SIGNALLING: u32 = 0;
pub const CHANNEL_MEDIA: u32 = 1;
pub const MAX_DEVICES: usize = 8;
pub const MAX_SIGNAL_PACKET: usize = 1024;
pub const MAX_MEDIA_PACKET: usize = 2048;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct DeviceInfo {
    address: u64,
    flags: u32,
    reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct DeviceList {
    version: u32,
    count: u32,
    devices: [DeviceInfo; MAX_DEVICES],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Target {
    address: u64,
    channel: u32,
    length: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct RawEvent {
    kind: u32,
    value: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ChannelInfo {
    in_mtu: u32,
    out_mtu: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Status {
    address: u64,
    latency_ms: u32,
    reserved: u32,
}

fn bytes<T: Copy>(value: &T) -> &[u8] {
    // SAFETY: plain `repr(C)` structs without padding-sensitive invariants.
    unsafe { std::slice::from_raw_parts((value as *const T).cast::<u8>(), size_of::<T>()) }
}

fn bytes_mut<T: Copy>(value: &mut T) -> &mut [u8] {
    // SAFETY: as above; every bit pattern is valid for these structs.
    unsafe { std::slice::from_raw_parts_mut((value as *mut T).cast::<u8>(), size_of::<T>()) }
}

fn os_error(e: windows_core::Error) -> io::Error {
    let hr = e.code().0 as u32;
    if hr & 0xFFFF_0000 == 0x8007_0000 {
        io::Error::from_raw_os_error((hr & 0xFFFF) as i32)
    } else {
        io::Error::other(e)
    }
}

/// ERROR_OPERATION_ABORTED: the request was cancelled (shutdown).
pub fn is_cancelled(e: &io::Error) -> bool {
    e.raw_os_error() == Some(995)
}

/// One open handle to `\\.\HearsmithA2dp`. Synchronous I/O: use one handle
/// per thread (the I/O manager serialises requests on a handle).
pub struct Driver(HANDLE);

// SAFETY: a kernel handle; the operations used are thread-safe.
unsafe impl Send for Driver {}
unsafe impl Sync for Driver {}

impl Drop for Driver {
    fn drop(&mut self) {
        // SAFETY: we own the handle.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

impl Driver {
    pub fn open() -> io::Result<Self> {
        // SAFETY: constant path, no security attributes.
        unsafe {
            CreateFileW(
                w!(r"\\.\HearsmithA2dp"),
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }
        .map(Self)
        .map_err(os_error)
    }

    fn ioctl(&self, code: u32, input: &[u8], output: &mut [u8]) -> io::Result<usize> {
        let mut returned = 0u32;
        // SAFETY: buffers are valid for their lengths for the whole call.
        unsafe {
            DeviceIoControl(
                self.0,
                code,
                (!input.is_empty()).then_some(input.as_ptr().cast()),
                input.len() as u32,
                (!output.is_empty()).then_some(output.as_mut_ptr().cast()),
                output.len() as u32,
                Some(&mut returned),
                None,
            )
        }
        .map_err(os_error)?;
        Ok(returned as usize)
    }

    /// Cancels every request pending on this handle (from another thread).
    pub fn cancel(&self) {
        // SAFETY: valid handle.
        unsafe {
            let _ = CancelIoEx(self.0, None);
        }
    }

    pub fn list_devices(&self) -> io::Result<Vec<u64>> {
        let mut list = DeviceList::default();
        self.ioctl(IOCTL_LIST_DEVICES, &[], bytes_mut(&mut list))?;
        if list.version != INTERFACE_VERSION {
            return Err(io::Error::other(format!(
                "driver interface {} (service expects {INTERFACE_VERSION})",
                list.version
            )));
        }
        Ok(list.devices.iter().take(list.count as usize).map(|d| d.address).collect())
    }

    fn target(address: u64, channel: u32) -> Target {
        Target { address, channel, length: 0 }
    }

    /// Blocks until the driver has an event for this headset.
    pub fn wait_event(&self, address: u64) -> io::Result<(u32, u32)> {
        let mut event = RawEvent::default();
        self.ioctl(IOCTL_WAIT_EVENT, bytes(&Self::target(address, 0)), bytes_mut(&mut event))?;
        Ok((event.kind, event.value))
    }

    /// Blocks until the channel is open; returns the outgoing MTU.
    pub fn connect(&self, address: u64, channel: u32) -> io::Result<u32> {
        let mut info = ChannelInfo::default();
        self.ioctl(IOCTL_CONNECT, bytes(&Self::target(address, channel)), bytes_mut(&mut info))?;
        Ok(info.out_mtu)
    }

    pub fn disconnect(&self, address: u64, channel: u32) -> io::Result<()> {
        self.ioctl(IOCTL_DISCONNECT, bytes(&Self::target(address, channel)), &mut []).map(drop)
    }

    pub fn send(&self, address: u64, channel: u32, payload: &[u8]) -> io::Result<()> {
        let target = Target { address, channel, length: payload.len() as u32 };
        let mut input = Vec::with_capacity(size_of::<Target>() + payload.len());
        input.extend_from_slice(bytes(&target));
        input.extend_from_slice(payload);
        self.ioctl(IOCTL_SEND, &input, &mut []).map(drop)
    }

    /// Blocks until a signalling packet arrives.
    pub fn receive(&self, address: u64, buffer: &mut [u8]) -> io::Result<usize> {
        self.ioctl(IOCTL_RECEIVE, bytes(&Self::target(address, CHANNEL_SIGNALLING)), buffer)
    }

    /// Blocks until about 10 ms of PCM is buffered; 0 bytes = not playing.
    pub fn read_pcm(&self, address: u64, buffer: &mut [u8]) -> io::Result<usize> {
        self.ioctl(IOCTL_READ_PCM, bytes(&Self::target(address, 0)), buffer)
    }

    pub fn set_latency(&self, address: u64, latency_ms: u32) -> io::Result<()> {
        let status = Status { address, latency_ms, reserved: 0 };
        self.ioctl(IOCTL_SET_STATUS, bytes(&status), &mut []).map(drop)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn layouts_match_the_header() {
        assert_eq!(size_of::<super::DeviceList>(), 8 + 16 * super::MAX_DEVICES);
        assert_eq!(size_of::<super::Target>(), 16);
        assert_eq!(super::ctl(0), 0x0022_E400);
    }
}
