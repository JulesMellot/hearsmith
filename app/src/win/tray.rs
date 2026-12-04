//! Notification-area icon, its menu and its balloons.

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS, DeleteObject, HGDIOBJ,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO, NIIF_RESPECT_QUIET_TIME, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NIM_SETVERSION, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, NOTIFYICONDATAW_0, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos, GetSystemMetrics, HICON,
    ICONINFO, MF_CHECKED, MF_SEPARATOR, MF_STRING, PostMessageW, SM_CXICON, SM_CXSMICON, SetForegroundWindow,
    TPM_BOTTOMALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_NULL,
};
use windows::core::{BOOL, HSTRING};

use crate::icon::render_rgba;

pub const TRAY_ID: u32 = 1;

/// Creates an `HICON` from the icon drawn in code.
pub fn make_icon(size: i32, badge: bool) -> Option<HICON> {
    let size = size.max(16);
    let rgba = render_rgba(size as u32, badge);
    unsafe {
        let header = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let color = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let pixels = std::slice::from_raw_parts_mut(bits as *mut u8, rgba.len());
        for (dst, src) in pixels.as_chunks_mut::<4>().0.iter_mut().zip(rgba.as_chunks::<4>().0) {
            dst.copy_from_slice(&[src[2], src[1], src[0], src[3]]); // BGRA
        }
        let mask = CreateBitmap(size, size, 1, 1, None);
        let icon =
            CreateIconIndirect(&ICONINFO { fIcon: BOOL(1), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color })
                .ok();
        let _ = DeleteObject(HGDIOBJ(color.0));
        let _ = DeleteObject(HGDIOBJ(mask.0));
        icon
    }
}

pub fn small_icon_size() -> i32 {
    unsafe { GetSystemMetrics(SM_CXSMICON) }
}

pub fn large_icon_size() -> i32 {
    unsafe { GetSystemMetrics(SM_CXICON) }
}

fn copy_wide<const N: usize>(dst: &mut [u16; N], text: &str) {
    let mut it = text.encode_utf16().take(N - 1);
    for slot in dst.iter_mut() {
        *slot = it.next().unwrap_or(0);
    }
}

pub struct Tray {
    hwnd: HWND,
    callback_message: u32,
    normal: Option<HICON>,
    badge: Option<HICON>,
    has_badge: bool,
    tooltip: String,
}

impl Tray {
    pub fn new(hwnd: HWND, callback_message: u32) -> Self {
        let size = small_icon_size();
        Self {
            hwnd,
            callback_message,
            normal: make_icon(size, false),
            badge: make_icon(size, true),
            has_badge: false,
            tooltip: String::new(),
        }
    }

    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ID,
            ..Default::default()
        }
    }

    fn icon(&self) -> HICON {
        let icon = if self.has_badge { self.badge } else { self.normal };
        icon.unwrap_or_default()
    }

    /// Adds the icon (again, e.g. after Explorer restarted).
    pub fn add(&self) {
        let mut d = self.data();
        d.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE | NIF_SHOWTIP;
        d.uCallbackMessage = self.callback_message;
        d.hIcon = self.icon();
        copy_wide(&mut d.szTip, &self.tooltip);
        d.Anonymous = NOTIFYICONDATAW_0 { uVersion: NOTIFYICON_VERSION_4 };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &d);
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &d);
        }
    }

    /// Updates the badge and tooltip, only touching the shell if needed.
    pub fn set_state(&mut self, badge: bool, tooltip: &str) {
        if badge == self.has_badge && tooltip == self.tooltip {
            return;
        }
        self.has_badge = badge;
        tooltip.clone_into(&mut self.tooltip);
        let mut d = self.data();
        d.uFlags = NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        d.hIcon = self.icon();
        copy_wide(&mut d.szTip, &self.tooltip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
        }
    }

    /// Shows a notification (balloon / toast) attached to the icon.
    pub fn notify(&self, title: &str, text: &str) {
        let mut d = self.data();
        d.uFlags = NIF_INFO;
        copy_wide(&mut d.szInfoTitle, title);
        copy_wide(&mut d.szInfo, text);
        d.dwInfoFlags = NIIF_INFO | NIIF_RESPECT_QUIET_TIME;
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
        }
    }

    pub fn remove(&self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.remove();
        for icon in [self.normal, self.badge].into_iter().flatten() {
            unsafe {
                let _ = DestroyIcon(icon);
            }
        }
    }
}

pub enum MenuItem {
    Action(usize, String),
    Toggle(usize, String, bool),
    Separator,
}

/// Shows a context menu at the cursor and returns the chosen id (0 = none).
pub fn popup_menu(hwnd: HWND, items: &[MenuItem]) -> usize {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return 0 };
        for item in items {
            let _ = match item {
                MenuItem::Action(id, label) => AppendMenuW(menu, MF_STRING, *id, &HSTRING::from(label.as_str())),
                MenuItem::Toggle(id, label, on) => AppendMenuW(
                    menu,
                    if *on { MF_STRING | MF_CHECKED } else { MF_STRING },
                    *id,
                    &HSTRING::from(label.as_str()),
                ),
                MenuItem::Separator => AppendMenuW(menu, MF_SEPARATOR, 0, None),
            };
        }
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        // Required so the menu closes when clicking elsewhere.
        let _ = SetForegroundWindow(hwnd);
        let chosen =
            TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, pt.x, pt.y, None, hwnd, None);
        let _ = PostMessageW(Some(hwnd), WM_NULL, Default::default(), Default::default());
        let _ = DestroyMenu(menu);
        chosen.0 as usize
    }
}
