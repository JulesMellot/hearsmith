//! Native dialogs built on `TaskDialogIndirect`.
//!
//! A task dialog is exactly the shape Hearsmith needs: one sentence, one or
//! two big buttons (command links), an optional "Details" section folded by
//! default, an optional checkbox, and a progress bar when something runs.
//! It is localised, accessible and DPI-aware out of the box.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{HWND, LPARAM, S_FALSE, S_OK, WPARAM};
use windows::Win32::UI::Controls::{
    TASKDIALOG_BUTTON, TASKDIALOG_COMMON_BUTTON_FLAGS, TASKDIALOG_FLAGS, TASKDIALOGCONFIG, TASKDIALOGCONFIG_0,
    TD_ERROR_ICON, TD_INFORMATION_ICON, TD_WARNING_ICON, TDCBF_CANCEL_BUTTON, TDCBF_CLOSE_BUTTON,
    TDF_ALLOW_DIALOG_CANCELLATION, TDF_CALLBACK_TIMER, TDF_EXPAND_FOOTER_AREA, TDF_POSITION_RELATIVE_TO_WINDOW,
    TDF_SHOW_MARQUEE_PROGRESS_BAR, TDF_USE_COMMAND_LINKS, TDF_VERIFICATION_FLAG_CHECKED, TDM_CLICK_BUTTON,
    TDM_ENABLE_BUTTON, TDM_SET_PROGRESS_BAR_MARQUEE, TDN_BUTTON_CLICKED, TDN_CREATED, TDN_DESTROYED, TDN_TIMER,
    TaskDialogIndirect,
};
use windows::Win32::UI::WindowsAndMessaging::{
    HICON, ICON_BIG, ICON_SMALL, IDCANCEL, SendMessageW, SetForegroundWindow, WM_SETICON,
};
use windows::core::{BOOL, HRESULT, HSTRING, PCWSTR};

thread_local! {
    /// Handle of the task dialog currently on screen (UI thread only).
    static CURRENT: Cell<isize> = const { Cell::new(0) };
    /// Icon set on every dialog (taskbar + title bar).
    static WINDOW_ICON: Cell<isize> = const { Cell::new(0) };
}

pub fn set_window_icon(icon: HICON) {
    WINDOW_ICON.with(|c| c.set(icon.0 as isize));
}

/// Brings the open dialog to the front. Returns false if none is open.
pub fn focus_current() -> bool {
    let h = CURRENT.with(Cell::get);
    if h == 0 {
        return false;
    }
    unsafe {
        let _ = SetForegroundWindow(HWND(h as *mut _));
    }
    true
}

pub fn is_open() -> bool {
    CURRENT.with(Cell::get) != 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Icon {
    #[default]
    None,
    Info,
    Warning,
    Error,
}

/// Button id returned when the dialog could not be shown.
pub const CANCELLED: i32 = IDCANCEL.0;

#[derive(Debug, Default)]
pub struct Dialog {
    pub title: String,
    pub instruction: String,
    pub content: String,
    pub icon: Icon,
    /// Command links: `(id, "Label\nOptional note")`.
    pub buttons: Vec<(i32, String)>,
    pub radios: Vec<(i32, String)>,
    pub default_radio: i32,
    pub checkbox: Option<(String, bool)>,
    /// Folded technical details with the "show / hide" labels.
    pub details: Option<(String, String, String)>,
    /// Common buttons (Close, Cancel).
    pub close_label: CloseButton,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CloseButton {
    #[default]
    Close,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outcome {
    pub button: i32,
    pub radio: i32,
    pub checked: bool,
}

struct Wide(Vec<HSTRING>);

impl Wide {
    fn add(&mut self, s: &str) -> PCWSTR {
        self.0.push(HSTRING::from(s));
        PCWSTR(self.0.last().unwrap().as_ptr())
    }

    fn opt(&mut self, s: &str) -> PCWSTR {
        if s.is_empty() { PCWSTR::null() } else { self.add(s) }
    }
}

struct Callback<'a> {
    on_created: Option<&'a dyn Fn(HWND)>,
    on_timer: Option<&'a dyn Fn(HWND)>,
    may_close: Option<&'a dyn Fn() -> bool>,
}

unsafe extern "system" fn callback(hwnd: HWND, msg: u32, _w: WPARAM, _l: LPARAM, data: isize) -> HRESULT {
    let cb = unsafe { &*(data as *const Callback) };
    match msg {
        m if m == TDN_CREATED.0 as u32 => {
            CURRENT.with(|c| c.set(hwnd.0 as isize));
            let icon = WINDOW_ICON.with(Cell::get);
            if icon != 0 {
                unsafe {
                    SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(icon)));
                    SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_BIG as usize)), Some(LPARAM(icon)));
                    let _ = SetForegroundWindow(hwnd);
                }
            }
            if let Some(f) = cb.on_created {
                f(hwnd);
            }
        }
        m if m == TDN_TIMER.0 as u32 => {
            if let Some(f) = cb.on_timer {
                f(hwnd);
            }
        }
        m if m == TDN_BUTTON_CLICKED.0 as u32 => {
            if let Some(f) = cb.may_close
                && !f()
            {
                return S_FALSE; // keep the dialog open
            }
        }
        m if m == TDN_DESTROYED.0 as u32 => CURRENT.with(|c| c.set(0)),
        _ => {}
    }
    S_OK
}

fn run(d: &Dialog, extra_flags: TASKDIALOG_FLAGS, cb: &Callback) -> Outcome {
    let mut w = Wide(Vec::new());
    let buttons: Vec<TASKDIALOG_BUTTON> =
        d.buttons.iter().map(|(id, text)| TASKDIALOG_BUTTON { nButtonID: *id, pszButtonText: w.add(text) }).collect();
    let radios: Vec<TASKDIALOG_BUTTON> =
        d.radios.iter().map(|(id, text)| TASKDIALOG_BUTTON { nButtonID: *id, pszButtonText: w.add(text) }).collect();

    let mut flags = TDF_ALLOW_DIALOG_CANCELLATION | TDF_POSITION_RELATIVE_TO_WINDOW | extra_flags;
    if !buttons.is_empty() {
        flags |= TDF_USE_COMMAND_LINKS;
    }
    let (verification, checked) = match &d.checkbox {
        Some((text, checked)) => (w.add(text), *checked),
        None => (PCWSTR::null(), false),
    };
    if checked {
        flags |= TDF_VERIFICATION_FLAG_CHECKED;
    }
    let (expanded, expanded_label, collapsed_label) = match &d.details {
        Some((text, hide, show)) if !text.is_empty() => {
            flags |= TDF_EXPAND_FOOTER_AREA;
            (w.add(text), w.add(hide), w.add(show))
        }
        _ => (PCWSTR::null(), PCWSTR::null(), PCWSTR::null()),
    };
    let icon = match d.icon {
        Icon::None => PCWSTR::null(),
        Icon::Info => TD_INFORMATION_ICON,
        Icon::Warning => TD_WARNING_ICON,
        Icon::Error => TD_ERROR_ICON,
    };
    let common: TASKDIALOG_COMMON_BUTTON_FLAGS = match d.close_label {
        CloseButton::Close => TDCBF_CLOSE_BUTTON,
        CloseButton::Cancel => TDCBF_CANCEL_BUTTON,
    };

    let config = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        dwFlags: flags,
        dwCommonButtons: common,
        pszWindowTitle: w.opt(&d.title),
        Anonymous1: TASKDIALOGCONFIG_0 { pszMainIcon: icon },
        pszMainInstruction: w.opt(&d.instruction),
        pszContent: w.opt(&d.content),
        cButtons: buttons.len() as u32,
        pButtons: if buttons.is_empty() { std::ptr::null() } else { buttons.as_ptr() },
        cRadioButtons: radios.len() as u32,
        pRadioButtons: if radios.is_empty() { std::ptr::null() } else { radios.as_ptr() },
        nDefaultRadioButton: d.default_radio,
        pszVerificationText: verification,
        pszExpandedInformation: expanded,
        pszExpandedControlText: expanded_label,
        pszCollapsedControlText: collapsed_label,
        pfCallback: Some(callback),
        lpCallbackData: cb as *const Callback as isize,
        ..Default::default()
    };

    let mut button = 0i32;
    let mut radio = 0i32;
    let mut verified = BOOL(0);
    let result = unsafe { TaskDialogIndirect(&config, Some(&mut button), Some(&mut radio), Some(&mut verified)) };
    CURRENT.with(|c| c.set(0));
    if result.is_err() {
        button = CANCELLED;
    }
    Outcome { button, radio, checked: verified.as_bool() }
}

impl Dialog {
    /// Shows the dialog and waits for the user (modal, UI thread).
    pub fn show(&self) -> Outcome {
        run(self, TASKDIALOG_FLAGS(0), &Callback { on_created: None, on_timer: None, may_close: None })
    }
}

/// Runs `job` on a worker thread while a dialog with a moving progress bar
/// is shown. The dialog cannot be dismissed until the job is done.
pub fn with_progress<R: Send + 'static>(title: &str, instruction: &str, job: impl FnOnce() -> R + Send + 'static) -> R {
    let done = Arc::new(AtomicBool::new(false));
    let result: Arc<Mutex<Option<R>>> = Arc::new(Mutex::new(None));
    {
        let done = Arc::clone(&done);
        let result = Arc::clone(&result);
        std::thread::spawn(move || {
            // ShellExecuteEx (elevation prompt) and WinRT want COM here.
            unsafe {
                let _ = windows::Win32::System::Com::CoInitializeEx(
                    None,
                    windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
                );
            }
            let r = job();
            *result.lock().unwrap() = Some(r);
            done.store(true, Ordering::SeqCst);
        });
    }

    let dialog = Dialog {
        title: title.to_owned(),
        instruction: instruction.to_owned(),
        close_label: CloseButton::Cancel,
        ..Default::default()
    };
    let on_created = |hwnd: HWND| unsafe {
        SendMessageW(hwnd, TDM_SET_PROGRESS_BAR_MARQUEE.0 as u32, Some(WPARAM(1)), Some(LPARAM(0)));
        SendMessageW(hwnd, TDM_ENABLE_BUTTON.0 as u32, Some(WPARAM(IDCANCEL.0 as usize)), Some(LPARAM(0)));
    };
    let on_timer = |hwnd: HWND| {
        if done.load(Ordering::SeqCst) {
            unsafe {
                SendMessageW(hwnd, TDM_ENABLE_BUTTON.0 as u32, Some(WPARAM(IDCANCEL.0 as usize)), Some(LPARAM(1)));
                SendMessageW(hwnd, TDM_CLICK_BUTTON.0 as u32, Some(WPARAM(IDCANCEL.0 as usize)), Some(LPARAM(0)));
            }
        }
    };
    let may_close = || done.load(Ordering::SeqCst);
    let cb = Callback { on_created: Some(&on_created), on_timer: Some(&on_timer), may_close: Some(&may_close) };
    run(&dialog, TDF_SHOW_MARQUEE_PROGRESS_BAR | TDF_CALLBACK_TIMER, &cb);

    // The dialog only closes once the job is done, but be defensive if
    // TaskDialogIndirect itself failed.
    while !done.load(Ordering::SeqCst) {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let mut guard = result.lock().unwrap();
    guard.take().expect("job result")
}
