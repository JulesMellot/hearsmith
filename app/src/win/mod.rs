//! The Windows application: a hidden window that owns the tray icon,
//! receives Windows events and opens dialogs on demand.
//!
//! Threading: everything below runs on the UI thread, except the watcher
//! callbacks (which only post a message) and the workers behind progress
//! dialogs. Nothing wakes up unless Windows tells us something changed.

mod autostart;
mod dialog;
mod executor;
mod tray;
mod updater;

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use hearsmith_bt::{HANDSFREE_UUID16, bluetooth_uuid, format_mac, parse_mac};
use hearsmith_core::actions::{Journal, SystemAction};
use hearsmith_core::config::Config;
use hearsmith_core::i18n::{self, Localizer};
use hearsmith_core::model::{BluetoothFacts, Device, DeviceKind, HdmiFacts};
use hearsmith_core::notify::Notifier;
use hearsmith_core::platform::windows::Callback;
use hearsmith_core::platform::windows::audio::{self, EndpointWatcher, Flow};
use hearsmith_core::platform::windows::bluetooth::BluetoothWatcher;
use hearsmith_core::platform::windows::devnotify::DeviceInterfaceWatcher;
use hearsmith_core::rules::{self, Finding, ProposalKind, Severity};
use hearsmith_core::update::{self, Release};
use hearsmith_core::{Error, locale, paths};
use hearsmith_hdmi::{DOLBY_ACCESS, DTS_SOUND_UNBOUND, StoreApp};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW, GetMessageW, KillTimer, MSG,
    PostMessageW, PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SetTimer, TranslateMessage,
    WINDOW_EX_STYLE, WM_APP, WM_CONTEXTMENU, WM_DESTROY, WM_TIMER, WNDCLASSEXW, WS_OVERLAPPED,
};
use windows::core::{HSTRING, PCWSTR};

use crate::text;
use dialog::{CloseButton, Dialog, Icon};
use executor::SystemExecutor;
use tray::{MenuItem, Tray};
use updater::CheckResult;

const WM_APP_TRAY: u32 = WM_APP + 1;
const WM_APP_TOPOLOGY: u32 = WM_APP + 2;
const WM_APP_SESSIONS: u32 = WM_APP + 3;
const WM_APP_SHOW: u32 = WM_APP + 4;
const WM_APP_UPDATE: u32 = WM_APP + 5;

// Tray events with NOTIFYICON_VERSION_4 (WM_USER + n).
const NIN_SELECT: u32 = 0x400;
const NIN_KEYSELECT: u32 = 0x401;
const NIN_BALLOONHIDE: u32 = 0x403;
const NIN_BALLOONTIMEOUT: u32 = 0x404;
const NIN_BALLOONUSERCLICK: u32 = 0x405;

const TIMER_REFRESH: usize = 1;
const TIMER_UPDATE: usize = 2;
/// Events often come in bursts (a TV wakes up = several endpoints): wait
/// for things to settle before looking.
const REFRESH_DELAY_MS: u32 = 400;

const CLASS_NAME: &str = "Hearsmith.Tray";
const MUTEX_NAME: &str = "Local\\Hearsmith.SingleInstance";

const MENU_OPEN: usize = 1;
const MENU_CHECK_UPDATES: usize = 2;
const MENU_AUTO_UPDATES: usize = 3;
const MENU_AUTOSTART: usize = 4;
const MENU_LANGUAGE: usize = 5;
const MENU_QUIT: usize = 6;

const BTN_DEVICE_BASE: i32 = 1000;
const BTN_FIX: i32 = 101;
const BTN_NO_THANKS: i32 = 102;
const BTN_UNDO: i32 = 103;
const BTN_CONTINUE: i32 = 104;
const BTN_OPEN_APP: i32 = 105;
const BTN_OPEN_SETTINGS: i32 = 106;
const BTN_UPDATE_INSTALL: i32 = 107;
const BTN_UPDATE_LATER: i32 = 108;
const BTN_UPDATE_SKIP: i32 = 109;
const BTN_A2DP: i32 = 110;
const BTN_OK: i32 = 1; // IDOK

enum Balloon {
    Finding,
    Update,
}

/// Event subscriptions. Kept alive for as long as the app runs; dropping
/// them unregisters from Windows.
struct Watchers {
    _endpoints: Option<EndpointWatcher>,
    bluetooth: Option<BluetoothWatcher>,
    _monitors: Option<DeviceInterfaceWatcher>,
    sessions: Option<hearsmith_bt::windows::SessionWatcher>,
}

struct App {
    hwnd: HWND,
    loc: Localizer,
    config: Config,
    journal: Journal,
    hdmi: Vec<Device>,
    devices: Vec<Device>,
    findings: Vec<Finding>,
    notifier: Notifier,
    tray: Tray,
    watchers: Watchers,
    topology_dirty: bool,
    show_overview_after_refresh: bool,
    balloon: Option<Balloon>,
    update_available: Option<Release>,
    update_notified: bool,
    update_check_running: bool,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}

/// Short, non-reentrant access to the application state. Dialogs are
/// always shown *outside* of this, since they run a nested message loop.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| cell.try_borrow_mut().ok().and_then(|mut guard| guard.as_mut().map(f)))
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn localizer_for(config: &Config) -> Localizer {
    match &config.language {
        Some(tag) => Localizer::for_language(tag),
        None => Localizer::new(&locale::preferred_languages()),
    }
}

/// Loads a settings file; a corrupted one is kept aside as `.bak` and the
/// defaults are used, so the app always starts.
fn load_or_backup<T: Default>(
    path: &std::path::Path,
    load: impl Fn(&std::path::Path) -> hearsmith_core::Result<T>,
) -> T {
    match load(path) {
        Ok(v) => v,
        Err(_) => {
            let _ = std::fs::rename(path, path.with_extension("toml.bak"));
            T::default()
        }
    }
}

fn post(hwnd: HWND, msg: u32) {
    unsafe {
        let _ = PostMessageW(Some(hwnd), msg, WPARAM(0), LPARAM(0));
    }
}

fn poster(hwnd: HWND, msg: u32) -> Callback {
    let raw = hwnd.0 as isize;
    Arc::new(move || post(HWND(raw as *mut _), msg))
}

pub fn run() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let background = args.iter().any(|a| a == "--background");
    let after_update = args.iter().any(|a| a == "--after-update");

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    // One instance only. A second launch shows the first one's window.
    let mutex = unsafe { CreateMutexW(None, true, &HSTRING::from(MUTEX_NAME)) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        if after_update {
            // The previous version is closing: wait for it.
            if let Ok(m) = &mutex {
                unsafe { WaitForSingleObject(*m, 15_000) };
            }
        } else {
            if let Ok(h) = unsafe { FindWindowW(&HSTRING::from(CLASS_NAME), PCWSTR::null()) } {
                post(h, WM_APP_SHOW);
            }
            return;
        }
    }

    updater::cleanup_old_files();
    let config = load_or_backup(&paths::config_file(), Config::load);
    let journal = load_or_backup(&paths::journal_file(), Journal::load);
    let loc = localizer_for(&config);

    let Some(hwnd) = create_window() else { return };
    TASKBAR_CREATED.with(|c| c.set(unsafe { RegisterWindowMessageW(&HSTRING::from("TaskbarCreated")) }));
    if let Some(icon) = tray::make_icon(tray::large_icon_size(), false) {
        dialog::set_window_icon(icon);
    }

    let app = App {
        hwnd,
        loc,
        config,
        journal,
        hdmi: Vec::new(),
        devices: Vec::new(),
        findings: Vec::new(),
        notifier: Notifier::new(),
        tray: Tray::new(hwnd, WM_APP_TRAY),
        watchers: Watchers { _endpoints: None, bluetooth: None, _monitors: None, sessions: None },
        topology_dirty: true,
        show_overview_after_refresh: !background && !after_update,
        balloon: None,
        update_available: None,
        update_notified: false,
        update_check_running: false,
    };
    APP.with(|cell| *cell.borrow_mut() = Some(app));

    with_app(|a| {
        a.update_tray();
        a.tray.add();
        a.watchers = Watchers {
            _endpoints: EndpointWatcher::start(poster(hwnd, WM_APP_TOPOLOGY)).ok(),
            bluetooth: BluetoothWatcher::start(poster(hwnd, WM_APP_TOPOLOGY)).ok(),
            _monitors: DeviceInterfaceWatcher::monitors(poster(hwnd, WM_APP_TOPOLOGY)),
            sessions: Some(hearsmith_bt::windows::SessionWatcher::spawn(poster(hwnd, WM_APP_SESSIONS))),
        };
    });
    schedule_refresh(hwnd);
    startup_update_check();

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    APP.with(|cell| cell.borrow_mut().take());
    unsafe { CoUninitialize() };
}

fn create_window() -> Option<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None).ok()?;
        let class = HSTRING::from(CLASS_NAME);
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return None;
        }
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            &class,
            &HSTRING::from("Hearsmith"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .ok()
    }
}

fn schedule_refresh(hwnd: HWND) {
    unsafe {
        SetTimer(Some(hwnd), TIMER_REFRESH, REFRESH_DELAY_MS, None);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_APP_TRAY => {
            match (lparam.0 & 0xFFFF) as u32 {
                NIN_SELECT | NIN_KEYSELECT => open_overview(),
                WM_CONTEXTMENU => show_menu(),
                NIN_BALLOONUSERCLICK => on_balloon_click(),
                NIN_BALLOONTIMEOUT | NIN_BALLOONHIDE => on_balloon_closed(),
                _ => {}
            }
            LRESULT(0)
        }
        WM_APP_TOPOLOGY => {
            with_app(|a| a.topology_dirty = true);
            schedule_refresh(hwnd);
            LRESULT(0)
        }
        WM_APP_SESSIONS => {
            schedule_refresh(hwnd);
            LRESULT(0)
        }
        WM_APP_SHOW => {
            open_overview();
            LRESULT(0)
        }
        WM_APP_UPDATE => {
            // Ownership of the box comes back from the checking thread.
            let result = unsafe { Box::from_raw(lparam.0 as *mut (CheckResult, bool)) };
            on_update_result(result.0, result.1);
            LRESULT(0)
        }
        WM_TIMER => {
            unsafe {
                let _ = KillTimer(Some(hwnd), wparam.0);
            }
            match wparam.0 {
                TIMER_REFRESH => on_refresh(),
                TIMER_UPDATE => on_update_timer(),
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        m if m != 0 && m == TASKBAR_CREATED.with(Cell::get) => {
            // Explorer restarted: put the icon back.
            with_app(|a| a.tray.add());
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

// ---------------------------------------------------------------------------
// Detection → diagnosis

fn gather_hdmi() -> Vec<Device> {
    let outputs: Vec<_> =
        audio::list(Flow::Render).unwrap_or_default().into_iter().filter(|e| e.is_digital_display()).collect();
    if outputs.is_empty() {
        return Vec::new();
    }
    let edids = hearsmith_hdmi::windows::present_edids();
    let dolby = hearsmith_hdmi::windows::is_installed(&DOLBY_ACCESS);
    let dts = hearsmith_hdmi::windows::is_installed(&DTS_SOUND_UNBOUND);
    let only_one = outputs.len() == 1;
    outputs
        .iter()
        .map(|ep| Device {
            id: ep.id.clone(),
            name: text::short_name(&ep.name),
            kind: DeviceKind::HdmiOutput(HdmiFacts {
                announced: hearsmith_hdmi::match_edid(&ep.name, &edids, only_one).map(|e| e.caps()),
                accepted: hearsmith_hdmi::windows::probe_accepted(&ep.id),
                dolby_access_installed: dolby,
                dts_app_installed: dts,
            }),
        })
        .collect()
}

/// Experimental driver: codec in use per headset (`aa:bb:…` → "LDAC
/// 660 kbps"), from the status file its service writes.
fn a2dp_codecs() -> std::collections::HashMap<String, String> {
    let base = std::env::var_os("ProgramData").map_or_else(|| "C:\\ProgramData".into(), std::path::PathBuf::from);
    let path = base.join("Hearsmith").join("A2DP").join("status.json");
    let Some(json) = std::fs::read(path).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()) else {
        return Default::default();
    };
    let Some(devices) = json.get("devices").and_then(|d| d.as_object()) else { return Default::default() };
    devices
        .iter()
        .filter_map(|(address, status)| {
            let codec = status.get("codec")?.as_str()?;
            Some((address.to_ascii_lowercase(), codec.to_owned()))
        })
        .collect()
}

/// Release builds ship the experimental driver in `a2dp\` next to the app.
fn a2dp_package_available() -> bool {
    std::env::current_exe().map(|exe| exe.with_file_name("a2dp").join("hearsmith_a2dp.inf").is_file()).unwrap_or(false)
}

impl App {
    fn gather_bluetooth(&self) -> Vec<Device> {
        let Some(watcher) = &self.watchers.bluetooth else { return Vec::new() };
        let a2dp_codecs = a2dp_codecs();
        watcher
            .audio_devices()
            .into_iter()
            .filter_map(|d| {
                let addr = parse_mac(&d.address)?;
                let mic_users = match (&d.container_id, d.connected) {
                    (Some(c), true) => hearsmith_bt::windows::mic_users(c),
                    _ => Vec::new(),
                };
                Some(Device {
                    id: hearsmith_bt::device_id(addr),
                    name: d.name,
                    kind: DeviceKind::Bluetooth(BluetoothFacts {
                        address: format_mac(addr),
                        connected: d.connected,
                        handsfree: hearsmith_bt::windows::handsfree_state(addr),
                        mic_users,
                        codec: a2dp_codecs.get(&format_mac(addr)).cloned(),
                    }),
                })
            })
            .collect()
    }

    fn refresh(&mut self) {
        if std::mem::take(&mut self.topology_dirty) {
            self.hdmi = gather_hdmi();
            if let Some(s) = &self.watchers.sessions {
                s.rescan();
            }
        }
        let mut devices = self.hdmi.clone();
        devices.extend(self.gather_bluetooth());
        self.findings = rules::evaluate(&devices);
        self.devices = devices;
        self.update_tray();
    }

    fn update_tray(&mut self) {
        let pending = self.findings.iter().filter(|f| f.is_actionable(&self.config)).count();
        let tip = if pending == 0 {
            self.loc.text("tray-tooltip-ok")
        } else {
            self.loc.count("tray-tooltip-pending", pending)
        };
        self.tray.set_state(pending > 0, &tip);
    }

    fn save_config(&self) {
        let _ = self.config.save(&paths::config_file());
    }

    fn save_journal(&self) {
        let _ = self.journal.save(&paths::journal_file());
    }

    fn device(&self, id: &str) -> Option<&Device> {
        self.devices.iter().find(|d| d.id == id)
    }
}

fn on_refresh() {
    let show = with_app(|a| {
        a.refresh();
        std::mem::take(&mut a.show_overview_after_refresh)
    })
    .unwrap_or(false);
    if show {
        open_overview();
    } else {
        maybe_notify();
    }
}

// ---------------------------------------------------------------------------
// Notifications: one at a time

fn maybe_notify() {
    if dialog::is_open() {
        return;
    }
    with_app(|a| {
        if a.balloon.is_some() {
            return;
        }
        let title = a.loc.text("app-name");
        if let Some(f) = a.notifier.next(&a.findings, &a.config) {
            let body = format!("{}\n{}", text::sentence(&a.loc, f), a.loc.text("notify-click"));
            a.tray.notify(&title, &body);
            a.balloon = Some(Balloon::Finding);
        } else if let Some(release) = &a.update_available
            && !a.update_notified
        {
            let body = a.loc.format1("update-notification", "version", release.version.to_string());
            a.tray.notify(&title, &body);
            a.balloon = Some(Balloon::Update);
            a.update_notified = true;
        }
    });
}

fn on_balloon_click() {
    let target = with_app(|a| {
        let showing = a.notifier.showing().map(|(id, _)| id.clone());
        a.notifier.dismissed();
        match a.balloon.take() {
            Some(Balloon::Finding) => showing.map(Some),
            Some(Balloon::Update) => Some(None),
            None => None,
        }
    })
    .flatten();
    match target {
        Some(Some(device_id)) => open_device(&device_id),
        Some(None) => show_update_prompt(),
        None => open_overview(),
    }
}

fn on_balloon_closed() {
    with_app(|a| {
        if matches!(a.balloon, Some(Balloon::Finding)) {
            a.notifier.dismissed();
        }
        a.balloon = None;
    });
    maybe_notify();
}

// ---------------------------------------------------------------------------
// Overview and device screens

fn finding_note(loc: &Localizer, findings: &[&Finding]) -> String {
    match findings.first() {
        Some(f) => format!("{} — {}", text::status_label(loc, f.severity), text::sentence(loc, f)),
        None => String::new(),
    }
}

impl App {
    fn overview_dialog(&self) -> (Dialog, Vec<String>) {
        let loc = &self.loc;
        let open_issues = self.findings.iter().filter(|f| f.severity > Severity::Ok).count();
        let instruction = if self.devices.is_empty() {
            loc.text("overview-no-devices")
        } else if open_issues == 0 {
            loc.text("overview-all-good")
        } else {
            loc.count("overview-pending", open_issues)
        };
        let mut ids = Vec::new();
        let mut buttons = Vec::new();
        for (i, device) in self.devices.iter().enumerate() {
            let findings: Vec<&Finding> = self.findings.iter().filter(|f| f.device_id == device.id).collect();
            buttons.push((BTN_DEVICE_BASE + i as i32, format!("{}\n{}", device.name, finding_note(loc, &findings))));
            ids.push(device.id.clone());
        }
        let dialog = Dialog {
            title: loc.text("app-name"),
            instruction,
            content: if self.devices.is_empty() { String::new() } else { loc.text("overview-instruction") },
            buttons,
            ..Default::default()
        };
        (dialog, ids)
    }

    fn device_dialog(&self, id: &str) -> Option<DeviceScreen> {
        let loc = &self.loc;
        let device = self.device(id)?;
        let findings: Vec<&Finding> = self.findings.iter().filter(|f| f.device_id == id).collect();
        let managed = self.config.is_managed(id);
        let proposal = if managed { findings.iter().find_map(|f| f.proposal) } else { None };

        let mut buttons = Vec::new();
        if let Some(p) = proposal {
            buttons.push((BTN_FIX, format!("{}\n{}", text::proposal_label(loc, p), text::proposal_note(loc, p))));
            if !self.config.is_declined(id, p) {
                buttons.push((
                    BTN_NO_THANKS,
                    format!("{}\n{}", loc.text("button-no-thanks"), loc.text("button-no-thanks-note")),
                ));
            }
        }
        let address = match &device.kind {
            DeviceKind::Bluetooth(f) => Some(f.address.clone()),
            DeviceKind::HdmiOutput(_) => None,
        };
        // Experimental driver (M3): only for headsets the user manages, and
        // only in builds that carry the driver.
        let a2dp = match &address {
            Some(a) if managed && a2dp_package_available() => {
                parse_mac(a).and_then(hearsmith_bt::a2dp_windows::uses_hearsmith_driver).map(|using| (a.clone(), using))
            }
            _ => None,
        };
        if let Some((_, using)) = &a2dp {
            let (label, note) = if *using { ("a2dp-stop", "a2dp-stop-note") } else { ("a2dp-use", "a2dp-use-note") };
            buttons.push((BTN_A2DP, format!("{}\n{}", loc.text(label), loc.text(note))));
        }
        if self.journal.can_undo(id) {
            buttons.push((BTN_UNDO, format!("{}\n{}", loc.text("button-undo"), loc.text("button-undo-note"))));
        }
        let worst = findings.iter().map(|f| f.severity).max().unwrap_or(Severity::Ok);
        Some(DeviceScreen {
            dialog: Dialog {
                title: loc.text("app-name"),
                instruction: device.name.clone(),
                content: findings.iter().map(|f| text::sentence(loc, f)).collect::<Vec<_>>().join("\n\n"),
                icon: match worst {
                    Severity::Problem => Icon::Warning,
                    Severity::Improvement => Icon::Info,
                    Severity::Ok => Icon::None,
                },
                buttons,
                checkbox: Some((loc.text("device-manage"), managed)),
                details: Some((text::details(loc, device), loc.text("details-hide"), loc.text("details-show"))),
                ..Default::default()
            },
            name: device.name.clone(),
            proposal,
            address,
            a2dp,
        })
    }
}

struct DeviceScreen {
    dialog: Dialog,
    name: String,
    proposal: Option<ProposalKind>,
    address: Option<String>,
    /// Address and whether the experimental driver is in use.
    a2dp: Option<(String, bool)>,
}

fn open_overview() {
    if dialog::focus_current() {
        return;
    }
    with_app(|a| {
        a.topology_dirty = true; // catch apps installed by hand meanwhile
        a.refresh();
    });
    loop {
        let Some((dialog, ids)) = with_app(|a| a.overview_dialog()) else { return };
        let out = dialog.show();
        let index = out.button - BTN_DEVICE_BASE;
        match usize::try_from(index).ok().and_then(|i| ids.get(i)) {
            Some(id) => open_device(id),
            None => break,
        }
    }
    maybe_notify();
}

fn open_device(id: &str) {
    if dialog::is_open() && !dialog::focus_current() {
        return;
    }
    loop {
        let Some(screen) = with_app(|a| a.device_dialog(id)).flatten() else { return };
        let out = screen.dialog.show();
        with_app(|a| {
            if out.checked != a.config.is_managed(id) {
                a.config.set_managed(id, &screen.name, out.checked);
                a.save_config();
                a.update_tray();
            }
        });
        match (out.button, screen.proposal) {
            (BTN_FIX, Some(p)) => fix(id, &screen.name, screen.address.as_deref(), p),
            (BTN_NO_THANKS, Some(p)) => {
                with_app(|a| {
                    a.config.decline(id, &screen.name, p);
                    a.save_config();
                    a.update_tray();
                });
                return;
            }
            (BTN_UNDO, _) => undo(id),
            (BTN_A2DP, _) => {
                if let Some((address, using)) = &screen.a2dp {
                    experimental_driver(id, &screen.name, address, *using);
                }
            }
            _ => return,
        }
    }
}

// ---------------------------------------------------------------------------
// Fixing and undoing

fn texts<const N: usize>(ids: [&str; N]) -> [String; N] {
    with_app(|a| ids.map(|id| a.loc.text(id))).unwrap_or_else(|| ids.map(str::to_owned))
}

fn show_error(error: &Error, fallback_id: &str) {
    let Some(dialog) = with_app(|a| {
        let id = match error {
            Error::Cancelled => "error-elevation-declined",
            Error::Missing("winget") => "error-winget-missing",
            Error::Missing("a2dp-package") => "error-a2dp-package",
            _ => fallback_id,
        };
        Dialog {
            title: a.loc.text("app-name"),
            instruction: a.loc.text(id),
            icon: Icon::Error,
            details: Some((error.to_string(), a.loc.text("details-hide"), a.loc.text("details-show"))),
            ..Default::default()
        }
    }) else {
        return;
    };
    dialog.show();
}

/// Runs one journal action behind a progress dialog.
fn perform(device_id: &str, action: SystemAction, progress: String) -> hearsmith_core::Result<()> {
    let Some((journal, title)) = with_app(|a| (a.journal.clone(), a.loc.text("app-name"))) else {
        return Err(Error::Invalid("application state unavailable".into()));
    };
    let device = device_id.to_owned();
    let (journal, result) = dialog::with_progress(&title, &progress, move || {
        let mut journal = journal;
        let result = journal.perform(&mut SystemExecutor, &device, action, now());
        (journal, result)
    });
    with_app(|a| {
        a.journal = journal;
        a.save_journal();
    });
    result.map(|_| ())
}

fn store_app_for(p: ProposalKind) -> Option<&'static StoreApp> {
    match p {
        ProposalKind::InstallDolbyAccess => Some(&DOLBY_ACCESS),
        ProposalKind::InstallDtsSoundUnbound => Some(&DTS_SOUND_UNBOUND),
        ProposalKind::BlockHandsFree => None,
    }
}

fn fix(device_id: &str, name: &str, address: Option<&str>, proposal: ProposalKind) {
    match (proposal, store_app_for(proposal)) {
        (_, Some(app)) => {
            let progress = with_app(|a| a.loc.format1("progress-installing", "app", app.name)).unwrap_or_default();
            let action = SystemAction::InstallStoreApp { store_id: app.store_id.into(), name: app.name.into() };
            match perform(device_id, action, progress) {
                Ok(()) => {
                    with_app(|a| {
                        a.config.clear_decline(device_id, proposal);
                        a.save_config();
                    });
                    guide(app, proposal, name);
                }
                Err(e) => show_error(&e, "result-failed"),
            }
        }
        (ProposalKind::BlockHandsFree, None) => {
            let Some(address) = address else { return };
            let Some(confirm) = with_app(|a| Dialog {
                title: a.loc.text("app-name"),
                instruction: a.loc.format1("confirm-handsfree-title", "device", name),
                content: a.loc.text("confirm-handsfree-body"),
                icon: Icon::Warning,
                buttons: vec![(BTN_CONTINUE, a.loc.text("confirm-continue"))],
                close_label: CloseButton::Cancel,
                ..Default::default()
            }) else {
                return;
            };
            if confirm.show().button != BTN_CONTINUE {
                return;
            }
            let [progress] = texts(["progress-applying"]);
            let action = SystemAction::SetBluetoothService {
                address: address.to_owned(),
                service: bluetooth_uuid(HANDSFREE_UUID16),
                enabled: false,
            };
            if let Err(e) = perform(device_id, action, progress) {
                show_error(&e, "result-failed");
            }
        }
        _ => {}
    }
    with_app(|a| {
        a.topology_dirty = true;
        a.refresh();
    });
}

/// A plain message box with one sentence.
fn inform(instruction: String, content: String, icon: Icon) {
    if let Some(d) =
        with_app(|a| Dialog { title: a.loc.text("app-name"), instruction, content, icon, ..Default::default() })
    {
        d.show();
    }
}

/// Asks before doing something; `true` when the user chose Continue.
fn confirm(instruction: String, content: String) -> bool {
    let Some(dialog) = with_app(|a| Dialog {
        title: a.loc.text("app-name"),
        instruction,
        content,
        icon: Icon::Warning,
        buttons: vec![(BTN_CONTINUE, a.loc.text("confirm-continue"))],
        close_label: CloseButton::Cancel,
        ..Default::default()
    }) else {
        return false;
    };
    dialog.show().button == BTN_CONTINUE
}

/// Experimental (M3): switch one headset to (or back from) the Hearsmith
/// driver. Test mode first if needed; every step goes through the journal,
/// so "Put it back" undoes all of it.
fn experimental_driver(device_id: &str, name: &str, address: &str, using: bool) {
    use hearsmith_bt::a2dp_windows::{secure_boot_enabled, test_signing_active};
    let t = |id: &str| with_app(|a| a.loc.text(id)).unwrap_or_default();
    let t1 = |id: &str| with_app(|a| a.loc.format1(id, "device", name)).unwrap_or_default();

    let enabled = !using;
    if enabled {
        if !confirm(t1("a2dp-confirm-title"), t("a2dp-confirm-body")) {
            return;
        }
        if !test_signing_active() {
            if secure_boot_enabled() {
                inform(t("a2dp-secure-boot-title"), t("a2dp-secure-boot"), Icon::Error);
                return;
            }
            if !confirm(t("a2dp-testmode-title"), t("a2dp-testmode-body")) {
                return;
            }
            match perform(device_id, SystemAction::SetTestSigning { enabled: true }, t("progress-applying")) {
                Ok(()) => inform(t("a2dp-testmode-restart-title"), t("a2dp-testmode-restart"), Icon::Info),
                Err(e) => show_error(&e, "result-failed"),
            }
            return;
        }
    }
    let action = SystemAction::UseA2dpDriver { address: address.to_owned(), enabled };
    match perform(device_id, action, t("progress-applying")) {
        Ok(()) if enabled => inform(t1("a2dp-enabled"), t("a2dp-enabled-note"), Icon::Info),
        Ok(()) => inform(t1("a2dp-disabled"), String::new(), Icon::Info),
        Err(e) => show_error(&e, "error-a2dp-failed"),
    }
    with_app(|a| {
        a.topology_dirty = true;
        a.refresh();
    });
}

/// The steps Hearsmith cannot do itself: first launch of the app, then the
/// "Spatial sound" choice in Windows settings.
fn guide(app: &'static StoreApp, proposal: ProposalKind, device_name: &str) {
    let Some(dialog) = with_app(|a| {
        let step =
            if proposal == ProposalKind::InstallDolbyAccess { "guide-dolby-access" } else { "guide-dts-sound-unbound" };
        let mut args = i18n::FluentArgs::new();
        args.set("device", device_name.to_owned());
        args.set("format", text::spatial_format(proposal));
        Dialog {
            title: a.loc.text("app-name"),
            instruction: a.loc.text("guide-title"),
            content: format!("{}\n\n{}", a.loc.text(step), a.loc.format("guide-spatial", Some(&args))),
            icon: Icon::Info,
            buttons: vec![
                (BTN_OPEN_APP, a.loc.format1("guide-open-app", "app", app.name)),
                (BTN_OPEN_SETTINGS, a.loc.text("guide-open-sound-settings")),
            ],
            ..Default::default()
        }
    }) else {
        return;
    };
    loop {
        match dialog.show().button {
            BTN_OPEN_APP => {
                if let Err(e) = hearsmith_hdmi::windows::launch(app) {
                    show_error(&e, "result-failed");
                }
            }
            BTN_OPEN_SETTINGS => hearsmith_hdmi::windows::open_sound_settings(),
            _ => return,
        }
    }
}

fn undo(device_id: &str) {
    let Some((journal, title, progress)) =
        with_app(|a| (a.journal.clone(), a.loc.text("app-name"), a.loc.text("progress-undoing")))
    else {
        return;
    };
    let device = device_id.to_owned();
    let (journal, result) = dialog::with_progress(&title, &progress, move || {
        let mut journal = journal;
        let result = journal.undo_device(&mut SystemExecutor, &device);
        (journal, result)
    });
    with_app(|a| {
        a.journal = journal;
        a.save_journal();
        a.topology_dirty = true;
        a.refresh();
    });
    match result {
        Ok(_) => {
            if let Some(d) = with_app(|a| Dialog {
                title: a.loc.text("app-name"),
                instruction: a.loc.text("result-undone"),
                icon: Icon::Info,
                ..Default::default()
            }) {
                d.show();
            }
        }
        Err(e) => show_error(&e, "result-failed"),
    }
}

// ---------------------------------------------------------------------------
// Menu, language, autostart

fn show_menu() {
    let Some((hwnd, items)) = with_app(|a| {
        let t = |id: &str| a.loc.text(id);
        (
            a.hwnd,
            vec![
                MenuItem::Action(MENU_OPEN, t("menu-open")),
                MenuItem::Separator,
                MenuItem::Action(MENU_CHECK_UPDATES, t("menu-check-updates")),
                MenuItem::Toggle(MENU_AUTO_UPDATES, t("menu-auto-updates"), a.config.updates.automatic_check),
                MenuItem::Toggle(MENU_AUTOSTART, t("menu-start-with-windows"), autostart::is_enabled()),
                MenuItem::Action(MENU_LANGUAGE, t("menu-language")),
                MenuItem::Separator,
                MenuItem::Action(MENU_QUIT, t("menu-quit")),
            ],
        )
    }) else {
        return;
    };
    match tray::popup_menu(hwnd, &items) {
        MENU_OPEN => open_overview(),
        MENU_CHECK_UPDATES => start_update_check(true),
        MENU_AUTO_UPDATES => {
            with_app(|a| {
                a.config.updates.automatic_check = !a.config.updates.automatic_check;
                a.save_config();
            });
            schedule_update_timer();
        }
        MENU_AUTOSTART => {
            autostart::set_enabled(!autostart::is_enabled());
        }
        MENU_LANGUAGE => choose_language(),
        MENU_QUIT => unsafe {
            let _ = DestroyWindow(hwnd);
        },
        _ => {}
    }
}

fn choose_language() {
    if dialog::focus_current() {
        return;
    }
    let langs = i18n::available_languages();
    let Some(d) = with_app(|a| {
        let mut radios = vec![(0, a.loc.text("language-follow-system"))];
        for (i, tag) in langs.iter().enumerate() {
            radios.push((i as i32 + 1, Localizer::for_language(tag).text("language-name")));
        }
        let current = a.config.language.as_deref().and_then(|l| langs.iter().position(|t| *t == l));
        Dialog {
            title: a.loc.text("app-name"),
            instruction: a.loc.text("language-title"),
            content: a.loc.text("language-instruction"),
            radios,
            default_radio: current.map_or(0, |i| i as i32 + 1),
            buttons: vec![(BTN_OK, "OK".into())],
            close_label: CloseButton::Cancel,
            ..Default::default()
        }
    }) else {
        return;
    };
    let out = d.show();
    if out.button != BTN_OK {
        return;
    }
    with_app(|a| {
        a.config.language = usize::try_from(out.radio - 1).ok().and_then(|i| langs.get(i)).map(|s| (*s).to_owned());
        a.save_config();
        a.loc = localizer_for(&a.config);
        a.update_tray();
    });
}

// ---------------------------------------------------------------------------
// Updates

fn startup_update_check() {
    let due = with_app(|a| a.config.updates.automatic_check && update::check_due(a.config.updates.last_check, now()))
        .unwrap_or(false);
    if due {
        start_update_check(false);
    } else {
        schedule_update_timer();
    }
}

/// One timer, set for exactly when the next daily check is due.
fn schedule_update_timer() {
    with_app(|a| unsafe {
        if a.config.updates.automatic_check {
            let elapsed = now().saturating_sub(a.config.updates.last_check.unwrap_or(0));
            let wait = update::CHECK_INTERVAL_SECS.saturating_sub(elapsed).clamp(60, update::CHECK_INTERVAL_SECS);
            SetTimer(Some(a.hwnd), TIMER_UPDATE, (wait * 1000) as u32, None);
        } else {
            let _ = KillTimer(Some(a.hwnd), TIMER_UPDATE);
        }
    });
}

fn on_update_timer() {
    let due = with_app(|a| a.config.updates.automatic_check && update::check_due(a.config.updates.last_check, now()))
        .unwrap_or(false);
    if due {
        start_update_check(false);
    } else {
        schedule_update_timer();
    }
}

fn start_update_check(manual: bool) {
    let Some((hwnd, skipped)) = with_app(|a| {
        if a.update_check_running {
            return None;
        }
        a.update_check_running = true;
        Some((a.hwnd.0 as isize, if manual { None } else { a.config.updates.skipped_version.clone() }))
    })
    .flatten() else {
        return;
    };
    std::thread::spawn(move || {
        let result = updater::check(skipped.as_deref());
        let boxed = Box::into_raw(Box::new((result, manual)));
        let posted =
            unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), WM_APP_UPDATE, WPARAM(0), LPARAM(boxed as isize)) };
        if posted.is_err() {
            drop(unsafe { Box::from_raw(boxed) });
        }
    });
}

fn on_update_result(result: CheckResult, manual: bool) {
    with_app(|a| {
        a.update_check_running = false;
        if !matches!(result, CheckResult::Failed(_)) {
            a.config.updates.last_check = Some(now());
            a.save_config();
        }
    });
    schedule_update_timer();
    match result {
        CheckResult::Available(release) => {
            with_app(|a| {
                let newer = a.update_available.as_ref().is_none_or(|r| r.version < release.version);
                if newer {
                    a.update_notified = false;
                }
                a.update_available = Some(*release);
            });
            if manual { show_update_prompt() } else { maybe_notify() }
        }
        CheckResult::UpToDate if manual => {
            if let Some(d) = with_app(|a| Dialog {
                title: a.loc.text("update-title"),
                instruction: a.loc.format1("update-up-to-date", "version", hearsmith_core::VERSION),
                icon: Icon::Info,
                ..Default::default()
            }) {
                d.show();
            }
        }
        CheckResult::Failed(e) if manual => show_error(&Error::System(e), "update-check-failed"),
        _ => {}
    }
}

/// Release notes trimmed for the "What's new" section.
fn short_notes(notes: &str) -> String {
    const MAX: usize = 1500;
    let notes = notes.trim();
    if notes.chars().count() <= MAX {
        return notes.to_owned();
    }
    let cut: String = notes.chars().take(MAX).collect();
    format!("{}…", cut.trim_end())
}

fn show_update_prompt() {
    if dialog::focus_current() {
        return;
    }
    let Some((d, release)) = with_app(|a| {
        let release = a.update_available.clone()?;
        let d = Dialog {
            title: a.loc.text("update-title"),
            instruction: a.loc.format1("update-available", "version", release.version.to_string()),
            content: a.loc.text("update-available-note"),
            icon: Icon::Info,
            buttons: vec![
                (BTN_UPDATE_INSTALL, a.loc.text("update-install")),
                (BTN_UPDATE_LATER, a.loc.text("update-later")),
                (BTN_UPDATE_SKIP, a.loc.text("update-skip")),
            ],
            details: Some((short_notes(&release.notes), a.loc.text("update-notes"), a.loc.text("update-notes"))),
            ..Default::default()
        };
        Some((d, release))
    })
    .flatten() else {
        return;
    };
    match d.show().button {
        BTN_UPDATE_INSTALL => install_update(release),
        BTN_UPDATE_SKIP => {
            with_app(|a| {
                a.config.updates.skipped_version = Some(release.version.to_string());
                a.update_available = None;
                a.save_config();
            });
        }
        _ => {}
    }
}

fn install_update(release: Release) {
    let [title, progress] = texts(["update-title", "update-downloading"]);
    match dialog::with_progress(&title, &progress, move || updater::download_and_apply(&release)) {
        Ok(()) => {
            // The installer / new executable takes over from here.
            if let Some(hwnd) = with_app(|a| a.hwnd) {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
        }
        Err(e) => show_error(&e, "update-failed"),
    }
}
