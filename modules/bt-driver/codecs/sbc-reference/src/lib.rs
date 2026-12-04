//! Test-only wrapper around the reference libsbc decoder (BlueZ).
//! `available()` is false where libsbc could not be built (MSVC).

#[cfg(has_libsbc)]
mod ffi {
    use std::ffi::{c_int, c_ulong, c_void};

    #[repr(C)]
    pub struct Sbc {
        pub flags: c_ulong,
        pub frequency: u8,
        pub blocks: u8,
        pub subbands: u8,
        pub mode: u8,
        pub allocation: u8,
        pub bitpool: u8,
        pub endian: u8,
        pub priv_: *mut c_void,
        pub priv_alloc_base: *mut c_void,
    }

    unsafe extern "C" {
        pub fn sbc_init(sbc: *mut Sbc, flags: c_ulong) -> c_int;
        pub fn sbc_decode(
            sbc: *mut Sbc,
            input: *const c_void,
            input_len: usize,
            output: *mut c_void,
            output_len: usize,
            written: *mut usize,
        ) -> isize;
        pub fn sbc_finish(sbc: *mut Sbc);
    }
}

pub fn available() -> bool {
    cfg!(has_libsbc)
}

/// Decode a stream of SBC frames to interleaved 16-bit PCM.
/// Panics if a frame is rejected.
#[cfg(has_libsbc)]
pub fn decode(mut frames: &[u8]) -> Vec<i16> {
    let mut sbc: ffi::Sbc = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { ffi::sbc_init(&mut sbc, 0) }, 0);
    let mut pcm = Vec::new();
    let mut buf = vec![0i16; 16 * 8 * 2];
    while !frames.is_empty() {
        let mut written = 0usize;
        let used = unsafe {
            ffi::sbc_decode(
                &mut sbc,
                frames.as_ptr().cast(),
                frames.len(),
                buf.as_mut_ptr().cast(),
                buf.len() * 2,
                &mut written,
            )
        };
        assert!(used > 0, "libsbc rejected a frame ({used})");
        pcm.extend_from_slice(&buf[..written / 2]);
        frames = &frames[used as usize..];
    }
    unsafe { ffi::sbc_finish(&mut sbc) };
    pcm
}

#[cfg(not(has_libsbc))]
pub fn decode(_frames: &[u8]) -> Vec<i16> {
    unreachable!("libsbc is not available on this platform")
}
