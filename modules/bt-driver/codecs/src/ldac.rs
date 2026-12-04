// SPDX-License-Identifier: MIT OR Apache-2.0
//
//! LDAC encoder: safe wrapper around Sony's libldac (AOSP, Apache-2.0),
//! vendored in `vendor/libldac` and compiled by `build.rs`.

use std::ffi::c_int;
use std::ptr::NonNull;

/// PCM samples per channel the library takes on each call.
pub const SAMPLES_PER_CALL: usize = 128;
/// Largest encoded packet the library produces.
pub const MAX_PACKET: usize = 1024;

/// Encode quality: 990, 660 or 330 kbps (at 44.1 / 88.2 kHz; 909/606/303
/// at 48 / 96 kHz).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quality {
    High = 0,
    Standard = 1,
    Mobile = 2,
}

#[repr(C)]
struct LdacHandle {
    _private: [u8; 0],
}

const FMT_S16: c_int = 0x2;
const CHANNEL_MODE_STEREO: c_int = 0x01;

unsafe extern "C" {
    fn ldacBT_get_handle() -> *mut LdacHandle;
    fn ldacBT_free_handle(handle: *mut LdacHandle);
    fn ldacBT_close_handle(handle: *mut LdacHandle);
    fn ldacBT_init_handle_encode(
        handle: *mut LdacHandle,
        mtu: c_int,
        eqmid: c_int,
        cm: c_int,
        fmt: c_int,
        sf: c_int,
    ) -> c_int;
    fn ldacBT_set_eqmid(handle: *mut LdacHandle, eqmid: c_int) -> c_int;
    fn ldacBT_encode(
        handle: *mut LdacHandle,
        pcm: *mut std::ffi::c_void,
        pcm_used: *mut c_int,
        stream: *mut u8,
        stream_sz: *mut c_int,
        frame_num: *mut c_int,
    ) -> c_int;
    fn ldacBT_get_error_code(handle: *mut LdacHandle) -> c_int;
    fn ldacBT_get_bitrate(handle: *mut LdacHandle) -> c_int;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Error(pub i32);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "LDAC error {:#x}", self.0)
    }
}

impl std::error::Error for Error {}

/// One encoded packet: `frames` LDAC frames, ready to follow the RTP header
/// and the one-byte frame count.
pub struct Packet<'a> {
    pub data: &'a [u8],
    pub frames: u8,
}

pub struct Encoder {
    handle: NonNull<LdacHandle>,
    buffer: Box<[u8; MAX_PACKET]>,
}

// The handle is only touched through `&mut self`.
unsafe impl Send for Encoder {}

impl Encoder {
    /// `mtu`: MTU of the L2CAP media channel (at least 679 bytes). The
    /// library keeps room for the RTP header and the frame-count byte.
    pub fn new(sample_rate: u32, quality: Quality, mtu: usize) -> Result<Self, Error> {
        let handle = NonNull::new(unsafe { ldacBT_get_handle() }).ok_or(Error(-1))?;
        let encoder = Self { handle, buffer: Box::new([0; MAX_PACKET]) };
        let mtu = c_int::try_from(mtu.min(MAX_PACKET)).unwrap_or(MAX_PACKET as c_int);
        let rc = unsafe {
            ldacBT_init_handle_encode(
                handle.as_ptr(),
                mtu,
                quality as c_int,
                CHANNEL_MODE_STEREO,
                FMT_S16,
                sample_rate as c_int,
            )
        };
        if rc != 0 {
            return Err(Error(unsafe { ldacBT_get_error_code(handle.as_ptr()) }));
        }
        Ok(encoder)
    }

    pub fn set_quality(&mut self, quality: Quality) -> Result<(), Error> {
        let rc = unsafe { ldacBT_set_eqmid(self.handle.as_ptr(), quality as c_int) };
        if rc != 0 { Err(Error(unsafe { ldacBT_get_error_code(self.handle.as_ptr()) })) } else { Ok(()) }
    }

    /// Current bit rate in kbps.
    pub fn bitrate_kbps(&self) -> i32 {
        unsafe { ldacBT_get_bitrate(self.handle.as_ptr()) }
    }

    /// Feed 128 stereo samples (256 interleaved `i16`). Returns a packet
    /// when enough frames are ready to fill one.
    pub fn encode(&mut self, pcm: &[i16; 2 * SAMPLES_PER_CALL]) -> Result<Option<Packet<'_>>, Error> {
        let mut input = *pcm;
        let (mut used, mut size, mut frames) = (0, 0, 0);
        let rc = unsafe {
            ldacBT_encode(
                self.handle.as_ptr(),
                input.as_mut_ptr().cast(),
                &mut used,
                self.buffer.as_mut_ptr(),
                &mut size,
                &mut frames,
            )
        };
        if rc != 0 {
            return Err(Error(unsafe { ldacBT_get_error_code(self.handle.as_ptr()) }));
        }
        let size = usize::try_from(size).unwrap_or(0).min(MAX_PACKET);
        if size == 0 {
            return Ok(None);
        }
        Ok(Some(Packet { data: &self.buffer[..size], frames: frames as u8 }))
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            ldacBT_close_handle(self.handle.as_ptr());
            ldacBT_free_handle(self.handle.as_ptr());
        }
    }
}
