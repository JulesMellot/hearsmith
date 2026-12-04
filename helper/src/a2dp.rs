//! Experimental A2DP driver (M3): install it on one headset, remove it,
//! switch Windows test mode. Runs elevated, one command per launch.
//!
//! Safety rails:
//! - only the A2DP node of the headset the user picked is touched;
//! - the package next to the helper (`a2dp\`) must match the SHA-256
//!   hashes baked into this helper by the release build, so a modified
//!   portable folder cannot get a different driver, certificate or service
//!   installed with admin rights. Local builds carry no hashes and refuse;
//! - the service runs from `%ProgramFiles%\Hearsmith\A2DP` (admin-only),
//!   never from the user's folder;
//! - removing the driver from the last headset also removes the service,
//!   the driver package and the test certificate.

use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use hearsmith_bt::a2dp_windows::{BthDevices, secure_boot_enabled, test_signing_active};
use hearsmith_bt::exit;
use hearsmith_core::update::sha256_hex;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    DI_ENUMSINGLEINF, DIIDFLAG_NOFINISHINSTALLUI, DiInstallDevice, HDEVINFO, SP_COPY_NOOVERWRITE, SP_DEVINFO_DATA,
    SP_DEVINSTALL_PARAMS_W, SP_DRVINFO_DATA_V2_W, SPDIT_COMPATDRIVER, SPOST_PATH, SetupCopyOEMInfW,
    SetupDiBuildDriverInfoList, SetupDiEnumDriverInfoW, SetupDiGetDeviceInstallParamsW, SetupDiSetDeviceInstallParamsW,
    SetupUninstallOEMInfW,
};
use windows::Win32::Foundation::{ERROR_FILE_EXISTS, ERROR_SERVICE_ALREADY_RUNNING, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::Cryptography::{
    CERT_CONTEXT, CERT_FIND_EXISTING, CERT_OPEN_STORE_FLAGS, CERT_QUERY_ENCODING_TYPE, CERT_STORE_ADD_REPLACE_EXISTING,
    CERT_STORE_PROV_SYSTEM_W, CERT_SYSTEM_STORE_LOCAL_MACHINE, CertAddEncodedCertificateToStore, CertCloseStore,
    CertCreateCertificateContext, CertDeleteCertificateFromStore, CertFindCertificateInStore,
    CertFreeCertificateContext, CertOpenStore, HCERTSTORE, X509_ASN_ENCODING,
};
use windows::Win32::Security::{DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SetFileSecurityW};
use windows::Win32::System::Services::{
    CloseServiceHandle, ControlService, CreateServiceW, DeleteService, OpenSCManagerW, OpenServiceW,
    QueryServiceStatus, SC_HANDLE, SC_MANAGER_ALL_ACCESS, SERVICE_ALL_ACCESS, SERVICE_AUTO_START, SERVICE_CONTROL_STOP,
    SERVICE_ERROR_NORMAL, SERVICE_STATUS, SERVICE_STOPPED, SERVICE_WIN32_OWN_PROCESS, StartServiceW,
};
use windows::core::{BOOL, HSTRING, PCWSTR, w};

const SERVICE_NAME: PCWSTR = w!("HearsmithA2dp");
const SERVICE_EXE: &str = "hearsmith-a2dp-service.exe";
const CERT_FILE: &str = "hearsmith_a2dp.cer";
const INF_FILE: &str = "hearsmith_a2dp.inf";
const CAT_FILE: &str = "hearsmith_a2dp.cat";
const STAGED_INF_RECORD: &str = "driver-inf.txt";

/// Hashes of the release package, set by the release workflow.
const CERT_SHA256: Option<&str> = option_env!("HEARSMITH_A2DP_CERT_SHA256");
const CAT_SHA256: Option<&str> = option_env!("HEARSMITH_A2DP_CAT_SHA256");
const SERVICE_SHA256: Option<&str> = option_env!("HEARSMITH_A2DP_SERVICE_SHA256");

/// `%ProgramFiles%\Hearsmith\A2DP`
fn install_dir() -> PathBuf {
    let base = std::env::var_os("ProgramFiles").map_or_else(|| PathBuf::from(r"C:\Program Files"), PathBuf::from);
    base.join("Hearsmith").join("A2DP")
}

/// `%ProgramData%\Hearsmith\A2DP` (status / settings shared with the app).
fn data_dir() -> PathBuf {
    let base = std::env::var_os("ProgramData").map_or_else(|| PathBuf::from(r"C:\ProgramData"), PathBuf::from);
    base.join("Hearsmith").join("A2DP")
}

struct Package {
    dir: PathBuf,
    cert: Vec<u8>,
}

/// The driver package shipped next to the helper, verified.
fn package() -> Result<Package, i32> {
    let (Some(cert_hash), Some(cat_hash), Some(service_hash)) = (CERT_SHA256, CAT_SHA256, SERVICE_SHA256) else {
        return Err(exit::NO_PACKAGE);
    };
    let dir = std::env::current_exe().map_err(|_| exit::NO_PACKAGE)?.with_file_name("a2dp");
    let read = |name: &str| fs::read(dir.join(name)).map_err(|_| exit::NO_PACKAGE);
    let cert = read(CERT_FILE)?;
    let checks = [(cert.clone(), cert_hash), (read(CAT_FILE)?, cat_hash), (read(SERVICE_EXE)?, service_hash)];
    if checks.iter().any(|(bytes, expected)| !sha256_hex(bytes).eq_ignore_ascii_case(expected.trim())) {
        return Err(exit::NO_PACKAGE);
    }
    for name in [INF_FILE, "hearsmith_a2dp.sys"] {
        if !dir.join(name).is_file() {
            return Err(exit::NO_PACKAGE);
        }
    }
    Ok(Package { dir, cert })
}

fn wide(path: &Path) -> HSTRING {
    HSTRING::from(path.as_os_str())
}

// ---------------------------------------------------------------------------
// Certificates

struct Store(HCERTSTORE);

impl Store {
    fn open(name: PCWSTR) -> Option<Self> {
        // SAFETY: system store provider with a constant store name.
        unsafe {
            CertOpenStore(
                CERT_STORE_PROV_SYSTEM_W,
                CERT_QUERY_ENCODING_TYPE(0),
                None,
                CERT_OPEN_STORE_FLAGS(CERT_SYSTEM_STORE_LOCAL_MACHINE),
                Some(name.as_ptr().cast()),
            )
        }
        .ok()
        .map(Self)
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        // SAFETY: store from CertOpenStore.
        unsafe {
            let _ = CertCloseStore(Some(self.0), 0);
        }
    }
}

/// Root: trust the per-release test certificate. TrustedPublisher: no
/// "Would you like to install this device software?" prompt.
const STORES: [PCWSTR; 2] = [w!("Root"), w!("TrustedPublisher")];

fn add_certificate(der: &[u8]) -> bool {
    STORES.iter().all(|name| {
        Store::open(*name).is_some_and(|store| {
            // SAFETY: DER bytes of one X.509 certificate.
            unsafe {
                CertAddEncodedCertificateToStore(
                    Some(store.0),
                    X509_ASN_ENCODING,
                    der,
                    CERT_STORE_ADD_REPLACE_EXISTING,
                    None,
                )
            }
            .is_ok()
        })
    })
}

fn remove_certificate(der: &[u8]) {
    // SAFETY: DER bytes; the context is freed below.
    let wanted = unsafe { CertCreateCertificateContext(X509_ASN_ENCODING, der) };
    if wanted.is_null() {
        return;
    }
    for name in STORES {
        let Some(store) = Store::open(name) else { continue };
        // SAFETY: valid store and context.
        let found: *mut CERT_CONTEXT = unsafe {
            CertFindCertificateInStore(store.0, X509_ASN_ENCODING, 0, CERT_FIND_EXISTING, Some(wanted.cast()), None)
        };
        if !found.is_null() {
            // SAFETY: frees `found`.
            unsafe {
                let _ = CertDeleteCertificateFromStore(found);
            }
        }
    }
    // SAFETY: context from CertCreateCertificateContext.
    unsafe {
        let _ = CertFreeCertificateContext(Some(wanted));
    }
}

// ---------------------------------------------------------------------------
// Service

struct Sc(SC_HANDLE);

impl Drop for Sc {
    fn drop(&mut self) {
        // SAFETY: handle from the service control manager.
        unsafe {
            let _ = CloseServiceHandle(self.0);
        }
    }
}

fn scm() -> Option<Sc> {
    // SAFETY: local machine, default database.
    unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ALL_ACCESS) }.ok().map(Sc)
}

fn open_service(scm: &Sc) -> Option<Sc> {
    // SAFETY: valid SCM handle, constant name.
    unsafe { OpenServiceW(scm.0, SERVICE_NAME, SERVICE_ALL_ACCESS) }.ok().map(Sc)
}

/// Stops the service and waits (up to 10 s) until it has exited.
fn stop_service(service: &Sc) {
    let mut status = SERVICE_STATUS::default();
    // SAFETY: valid service handle.
    unsafe {
        let _ = ControlService(service.0, SERVICE_CONTROL_STOP, &mut status);
    }
    for _ in 0..100 {
        // SAFETY: valid service handle.
        if unsafe { QueryServiceStatus(service.0, &mut status) }.is_err() || status.dwCurrentState == SERVICE_STOPPED {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

fn install_service(package: &Package) -> bool {
    let Some(scm) = scm() else { return false };
    let existing = open_service(&scm);
    if let Some(service) = &existing {
        stop_service(service);
    }
    let dir = install_dir();
    let exe = dir.join(SERVICE_EXE);
    if fs::create_dir_all(&dir).is_err()
        || fs::copy(package.dir.join(SERVICE_EXE), &exe).is_err()
        || fs::write(dir.join(CERT_FILE), &package.cert).is_err()
    {
        return false;
    }
    let service = match existing {
        Some(service) => service,
        None => {
            let command = HSTRING::from(format!("\"{}\"", exe.display()));
            // SAFETY: valid SCM handle and strings.
            let created = unsafe {
                CreateServiceW(
                    scm.0,
                    SERVICE_NAME,
                    w!("Hearsmith Bluetooth audio"),
                    SERVICE_ALL_ACCESS,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    &command,
                    PCWSTR::null(),
                    None,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    PCWSTR::null(),
                )
            };
            match created {
                Ok(handle) => Sc(handle),
                Err(_) => return false,
            }
        }
    };
    // SAFETY: valid service handle, no arguments.
    match unsafe { StartServiceW(service.0, None) } {
        Ok(()) => true,
        Err(e) => e.code() == ERROR_SERVICE_ALREADY_RUNNING.to_hresult(),
    }
}

fn remove_service() {
    if let Some(scm) = scm()
        && let Some(service) = open_service(&scm)
    {
        stop_service(&service);
        // SAFETY: valid service handle.
        unsafe {
            let _ = DeleteService(service.0);
        }
    }
    let dir = install_dir();
    let _ = fs::remove_file(dir.join(SERVICE_EXE));
}

/// `%ProgramData%\Hearsmith\A2DP`: SYSTEM and admins full control, users
/// may write (the app saves settings.json there).
fn prepare_data_dir() {
    let dir = data_dir();
    let _ = fs::create_dir_all(&dir);
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: constant SDDL, out pointer freed with LocalFree.
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            w!("D:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1301bf;;;BU)"),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
    }
    .is_ok();
    if ok {
        // SAFETY: valid descriptor.
        unsafe {
            let _ = SetFileSecurityW(&wide(&dir), DACL_SECURITY_INFORMATION, descriptor);
            let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        }
    }
}

// ---------------------------------------------------------------------------
// Driver

/// Copies the package to the driver store; returns the `oemNN.inf` path.
fn stage_driver(package: &Package) -> Option<PathBuf> {
    let mut name = [0u16; 260];
    let mut size = 0u32;
    // SAFETY: valid paths and output buffer.
    let result = unsafe {
        SetupCopyOEMInfW(
            &wide(&package.dir.join(INF_FILE)),
            PCWSTR::null(),
            SPOST_PATH,
            SP_COPY_NOOVERWRITE,
            Some(&mut name),
            Some(&mut size),
            None,
        )
    };
    // Already staged (same package): the name is returned all the same.
    if let Err(e) = result
        && e.code() != ERROR_FILE_EXISTS.to_hresult()
    {
        return None;
    }
    let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    let path = PathBuf::from(String::from_utf16_lossy(&name[..end]));
    let _ = fs::write(install_dir().join(STAGED_INF_RECORD), path.to_string_lossy().as_bytes());
    (!path.as_os_str().is_empty()).then_some(path)
}

/// Installs the driver from `inf` on exactly this one device node.
/// Returns whether Windows wants a restart.
fn install_on(set: HDEVINFO, data: &SP_DEVINFO_DATA, inf: &Path) -> Option<bool> {
    let mut params =
        SP_DEVINSTALL_PARAMS_W { cbSize: size_of::<SP_DEVINSTALL_PARAMS_W>() as u32, ..Default::default() };
    let mut data = *data;
    // SAFETY: valid set, node and structures throughout.
    unsafe {
        SetupDiGetDeviceInstallParamsW(set, Some(&data), &mut params).ok()?;
        params.Flags |= DI_ENUMSINGLEINF;
        let path: Vec<u16> = inf.as_os_str().to_string_lossy().encode_utf16().collect();
        if path.len() >= params.DriverPath.len() {
            return None;
        }
        params.DriverPath = [0; 260];
        params.DriverPath[..path.len()].copy_from_slice(&path);
        SetupDiSetDeviceInstallParamsW(set, Some(&data), &params).ok()?;
        SetupDiBuildDriverInfoList(set, Some(&mut data), SPDIT_COMPATDRIVER).ok()?;
        let mut driver =
            SP_DRVINFO_DATA_V2_W { cbSize: size_of::<SP_DRVINFO_DATA_V2_W>() as u32, ..Default::default() };
        SetupDiEnumDriverInfoW(set, Some(&data), SPDIT_COMPATDRIVER, 0, &mut driver).ok()?;
        let mut restart = BOOL(0);
        DiInstallDevice(None, set, &data, Some(&driver), DIIDFLAG_NOFINISHINSTALLUI, Some(&mut restart)).ok()?;
        Some(restart.as_bool())
    }
}

fn inbox_a2dp_inf() -> PathBuf {
    let windir = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    windir.join("INF").join("btha2dp.inf")
}

pub fn enable(address: u64) -> i32 {
    if !test_signing_active() {
        return exit::TEST_MODE_OFF;
    }
    let package = match package() {
        Ok(p) => p,
        Err(code) => return code,
    };
    // The headset must be on: its A2DP node is only present then.
    let Some(devices) = BthDevices::open(true) else { return exit::FAILED };
    let Some(node) = devices.find_a2dp(address) else { return exit::NOT_FOUND };
    if devices.uses_hearsmith(&node) {
        return exit::OK;
    }
    if !add_certificate(&package.cert) {
        return exit::FAILED;
    }
    prepare_data_dir();
    // Service first, so it sees the driver arrive.
    if !install_service(&package) {
        return exit::FAILED;
    }
    let Some(inf) = stage_driver(&package) else { return exit::FAILED };
    match install_on(devices.0, &node, &inf) {
        Some(false) => exit::OK,
        Some(true) => exit::RESTART_NEEDED,
        None => exit::FAILED,
    }
}

pub fn disable(address: u64) -> i32 {
    let Some(devices) = BthDevices::open(false) else { return exit::FAILED };
    let Some(node) = devices.find_a2dp(address) else { return exit::NOT_FOUND };
    let mut code = exit::OK;
    if devices.uses_hearsmith(&node) {
        code = match install_on(devices.0, &node, &inbox_a2dp_inf()) {
            Some(false) => exit::OK,
            Some(true) => exit::RESTART_NEEDED,
            None => return exit::FAILED,
        };
    }
    drop(devices);
    if BthDevices::open(false).is_some_and(|d| d.using_hearsmith() == 0) {
        cleanup();
    }
    code
}

/// Last headset gone: remove everything M3 installed.
fn cleanup() {
    remove_service();
    let dir = install_dir();
    if let Ok(inf) = fs::read_to_string(dir.join(STAGED_INF_RECORD)) {
        let name = Path::new(inf.trim()).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if name.to_ascii_lowercase().starts_with("oem") {
            // SAFETY: file name of our staged INF. SUOI_FORCEDELETE = 1.
            unsafe {
                let _ = SetupUninstallOEMInfW(&HSTRING::from(name), 1, None);
            }
        }
        let _ = fs::remove_file(dir.join(STAGED_INF_RECORD));
    }
    if let Ok(der) = fs::read(dir.join(CERT_FILE)) {
        remove_certificate(&der);
        let _ = fs::remove_file(dir.join(CERT_FILE));
    }
    let _ = fs::remove_dir(&dir);
}

/// `bcdedit /set testsigning on|off`; takes effect after a restart.
pub fn set_test_signing(enabled: bool) -> i32 {
    if enabled && secure_boot_enabled() {
        return exit::SECURE_BOOT;
    }
    let windir = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let status = Command::new(windir.join("System32").join("bcdedit.exe"))
        .args(["/set", "testsigning", if enabled { "on" } else { "off" }])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    match status {
        Ok(s) if s.success() => exit::RESTART_NEEDED,
        _ => exit::FAILED,
    }
}
