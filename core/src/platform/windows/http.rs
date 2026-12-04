//! Minimal HTTPS GET over WinHTTP (no extra TLS stack in the binary).
//! Used by the updater only.

use std::ffi::c_void;

use windows::Win32::Networking::WinHttp::{
    URL_COMPONENTS, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_FLAG_SECURE,
    WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3, WINHTTP_OPTION_SECURE_PROTOCOLS,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect,
    WinHttpCrackUrl, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData,
    WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
};
use windows::core::{HSTRING, PCWSTR};

use crate::{Error, Result};

/// Hard cap on what we accept to download (the app is a few MB).
pub const MAX_DOWNLOAD: usize = 64 * 1024 * 1024;

struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn sys(what: &str) -> Error {
    Error::System(format!("{what}: {}", windows::core::Error::from_thread()))
}

/// GET `url` and return the body. Only HTTPS to GitHub is allowed
/// (see [`crate::update::is_trusted_url`]).
pub fn get(url: &str, accept: &str) -> Result<Vec<u8>> {
    if !crate::update::is_trusted_url(url) {
        return Err(Error::Invalid(format!("refusing to download from {url}")));
    }
    let wide: Vec<u16> = url.encode_utf16().collect();
    let mut host = vec![0u16; 256];
    let mut path = vec![0u16; 2048];
    let mut parts = URL_COMPONENTS {
        dwStructSize: size_of::<URL_COMPONENTS>() as u32,
        lpszHostName: windows::core::PWSTR(host.as_mut_ptr()),
        dwHostNameLength: host.len() as u32,
        lpszUrlPath: windows::core::PWSTR(path.as_mut_ptr()),
        dwUrlPathLength: path.len() as u32,
        ..Default::default()
    };
    unsafe { WinHttpCrackUrl(&wide, 0, &mut parts) }.map_err(|e| Error::Invalid(format!("bad url: {e}")))?;
    let host = HSTRING::from_wide(&host[..parts.dwHostNameLength as usize]);
    let path = HSTRING::from_wide(&path[..parts.dwUrlPathLength as usize]);

    unsafe {
        let session = Handle(WinHttpOpen(
            &HSTRING::from(crate::update::user_agent()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ));
        if session.0.is_null() {
            return Err(sys("WinHttpOpen"));
        }
        let protocols = (WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3).to_le_bytes();
        // TLS 1.3 is unknown to older Windows 10 builds: fall back to 1.2 only.
        if WinHttpSetOption(Some(session.0), WINHTTP_OPTION_SECURE_PROTOCOLS, Some(&protocols)).is_err() {
            let tls12 = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2.to_le_bytes();
            let _ = WinHttpSetOption(Some(session.0), WINHTTP_OPTION_SECURE_PROTOCOLS, Some(&tls12));
        }

        let connect = Handle(WinHttpConnect(session.0, &host, parts.nPort, 0));
        if connect.0.is_null() {
            return Err(sys("WinHttpConnect"));
        }
        let request = Handle(WinHttpOpenRequest(
            connect.0,
            &HSTRING::from("GET"),
            &path,
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ));
        if request.0.is_null() {
            return Err(sys("WinHttpOpenRequest"));
        }
        let headers: Vec<u16> = format!("Accept: {accept}\r\n").encode_utf16().collect();
        WinHttpAddRequestHeaders(request.0, &headers, WINHTTP_ADDREQ_FLAG_ADD).map_err(|_| sys("headers"))?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0).map_err(|_| sys("WinHttpSendRequest"))?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(|_| sys("WinHttpReceiveResponse"))?;

        let mut status = 0u32;
        let mut len = size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut c_void),
            &mut len,
            std::ptr::null_mut(),
        )
        .map_err(|_| sys("status"))?;
        if status != 200 {
            return Err(Error::System(format!("HTTP {status} for {url}")));
        }

        let mut body = Vec::new();
        loop {
            let mut available = 0u32;
            WinHttpQueryDataAvailable(request.0, &mut available).map_err(|_| sys("read"))?;
            if available == 0 {
                break;
            }
            let start = body.len();
            if start + available as usize > MAX_DOWNLOAD {
                return Err(Error::Invalid("download too large".into()));
            }
            body.resize(start + available as usize, 0);
            let mut read = 0u32;
            WinHttpReadData(request.0, body[start..].as_mut_ptr() as *mut c_void, available, &mut read)
                .map_err(|_| sys("read"))?;
            body.truncate(start + read as usize);
        }
        Ok(body)
    }
}
