//! Windows side of M1: EDIDs from the registry, IEC 61937 format probing,
//! Store app detection / installation (winget) / launch.

use std::os::windows::process::CommandExt;
use std::process::Command;

use hearsmith_core::model::AudioCaps;
use hearsmith_core::{Error, Result};
use windows::ApplicationModel::Package;
use windows::Management::Deployment::PackageManager;
use windows::Win32::Devices::DeviceAndDriverInstallation::{CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_SUCCESS};
use windows::Win32::Foundation::{ERROR_SUCCESS, S_OK};
use windows::Win32::Media::Audio::{
    AUDCLNT_E_UNSUPPORTED_FORMAT, AUDCLNT_SHAREMODE_EXCLUSIVE, IAudioClient, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
    WAVEFORMATEXTENSIBLE_0,
};
use windows::Win32::System::Com::CLSCTX_ALL;
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{GUID, HSTRING, PCWSTR, PWSTR};

use crate::StoreApp;
use crate::edid::{self, Edid};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// ---------------------------------------------------------------------------
// EDID from the registry

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn open(parent: HKEY, path: &str) -> Option<Key> {
    let mut key = HKEY::default();
    let rc = unsafe { RegOpenKeyExW(parent, &HSTRING::from(path), None, KEY_READ, &mut key) };
    (rc == ERROR_SUCCESS).then_some(Key(key))
}

fn subkeys(key: &Key) -> Vec<String> {
    let mut out = Vec::new();
    for index in 0.. {
        let mut buf = [0u16; 256];
        let mut len = buf.len() as u32;
        let rc =
            unsafe { RegEnumKeyExW(key.0, index, Some(PWSTR(buf.as_mut_ptr())), &mut len, None, None, None, None) };
        if rc != ERROR_SUCCESS {
            break;
        }
        out.push(String::from_utf16_lossy(&buf[..len as usize]));
    }
    out
}

fn binary_value(key: &Key, name: &str) -> Option<Vec<u8>> {
    let name = HSTRING::from(name);
    let mut size = 0u32;
    unsafe {
        if RegQueryValueExW(key.0, &name, None, None, None, Some(&mut size)) != ERROR_SUCCESS || size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        if RegQueryValueExW(key.0, &name, None, None, Some(data.as_mut_ptr()), Some(&mut size)) != ERROR_SUCCESS {
            return None;
        }
        data.truncate(size as usize);
        Some(data)
    }
}

fn is_present(instance_id: &str) -> bool {
    let mut devinst = 0u32;
    unsafe { CM_Locate_DevNodeW(&mut devinst, &HSTRING::from(instance_id), CM_LOCATE_DEVNODE_NORMAL) == CR_SUCCESS }
}

/// EDIDs of the displays currently connected.
///
/// `HKLM\SYSTEM\CurrentControlSet\Enum\DISPLAY\<model>\<instance>\Device
/// Parameters\EDID` is readable by standard users. Windows keeps entries
/// for displays seen in the past, so only present devnodes are returned.
pub fn present_edids() -> Vec<Edid> {
    let Some(root) = open(HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Enum\DISPLAY") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for model in subkeys(&root) {
        let Some(model_key) = open(root.0, &model) else { continue };
        for instance in subkeys(&model_key) {
            if !is_present(&format!(r"DISPLAY\{model}\{instance}")) {
                continue;
            }
            let Some(params) = open(model_key.0, &format!(r"{instance}\Device Parameters")) else { continue };
            if let Some(parsed) = binary_value(&params, "EDID").and_then(|raw| edid::parse(&raw).ok()) {
                out.push(parsed);
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// What Windows accepts: IsFormatSupported with IEC 61937 formats

/// `WAVEFORMATEXTENSIBLE_IEC61937` (mmreg.h).
#[repr(C, packed(1))]
#[derive(Clone, Copy)]
struct WaveFormatIec61937 {
    format_ext: WAVEFORMATEXTENSIBLE,
    encoded_samples_per_sec: u32,
    encoded_channel_count: u32,
    average_bytes_per_sec: u32,
}

const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
const SPEAKER_STEREO: u32 = 0x3;
const SPEAKER_7POINT1_SURROUND: u32 = 0x63F;

/// KSDATAFORMAT_SUBTYPE_IEC61937_* (ksmedia.h).
const SUBTYPE_AC3: GUID = GUID::from_u128(0x00000092_0000_0010_8000_00aa00389b71);
const SUBTYPE_DTS: GUID = GUID::from_u128(0x00000008_0000_0010_8000_00aa00389b71);
const SUBTYPE_EAC3: GUID = GUID::from_u128(0x0000000a_0cea_0010_8000_00aa00389b71);
const SUBTYPE_DTS_HD: GUID = GUID::from_u128(0x0000000b_0cea_0010_8000_00aa00389b71);
const SUBTYPE_MLP: GUID = GUID::from_u128(0x0000000c_0cea_0010_8000_00aa00389b71);

fn iec61937(subtype: GUID, transport_rate: u32, transport_channels: u16, encoded_channels: u32) -> WaveFormatIec61937 {
    let block_align = transport_channels * 2;
    WaveFormatIec61937 {
        format_ext: WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_EXTENSIBLE,
                nChannels: transport_channels,
                nSamplesPerSec: transport_rate,
                nAvgBytesPerSec: transport_rate * u32::from(block_align),
                nBlockAlign: block_align,
                wBitsPerSample: 16,
                cbSize: (size_of::<WaveFormatIec61937>() - size_of::<WAVEFORMATEX>()) as u16,
            },
            Samples: WAVEFORMATEXTENSIBLE_0 { wValidBitsPerSample: 16 },
            dwChannelMask: if transport_channels == 2 { SPEAKER_STEREO } else { SPEAKER_7POINT1_SURROUND },
            SubFormat: subtype,
        },
        encoded_samples_per_sec: 48_000,
        encoded_channel_count: encoded_channels,
        average_bytes_per_sec: 0,
    }
}

/// Asks Windows which bitstream formats it would send to this output.
/// Returns `None` if the question could not be asked (output busy, asleep).
pub fn probe_accepted(endpoint_id: &str) -> Option<AudioCaps> {
    let enumerator = hearsmith_core::platform::windows::audio::device_enumerator().ok()?;
    let client: IAudioClient = unsafe {
        let device = enumerator.GetDevice(&HSTRING::from(endpoint_id)).ok()?;
        device.Activate(CLSCTX_ALL, None).ok()?
    };
    let mut any_answer = false;
    let mut test = |fmt: WaveFormatIec61937| -> bool {
        let hr = unsafe {
            client.IsFormatSupported(AUDCLNT_SHAREMODE_EXCLUSIVE, &fmt as *const _ as *const WAVEFORMATEX, None)
        };
        if hr == S_OK {
            any_answer = true;
            true
        } else {
            any_answer |= hr == AUDCLNT_E_UNSUPPORTED_FORMAT;
            false
        }
    };
    let caps = AudioCaps {
        ac3: test(iec61937(SUBTYPE_AC3, 48_000, 2, 6)),
        dts: test(iec61937(SUBTYPE_DTS, 48_000, 2, 6)),
        eac3: test(iec61937(SUBTYPE_EAC3, 192_000, 2, 8)),
        dts_hd: test(iec61937(SUBTYPE_DTS_HD, 192_000, 8, 8)),
        truehd: test(iec61937(SUBTYPE_MLP, 192_000, 8, 8)),
        ..Default::default()
    };
    any_answer.then_some(caps)
}

// ---------------------------------------------------------------------------
// Store apps

fn find_package(app: &StoreApp) -> Option<Package> {
    let manager = PackageManager::new().ok()?;
    // Empty SID = current user: works without admin rights.
    let packages =
        manager.FindPackagesByUserSecurityIdPackageFamilyName(&HSTRING::new(), &HSTRING::from(app.family_name)).ok()?;
    let iter = packages.First().ok()?;
    if iter.HasCurrent().ok()? { iter.Current().ok() } else { None }
}

pub fn is_installed(app: &StoreApp) -> bool {
    find_package(app).is_some()
}

fn winget(args: &[&str]) -> Result<()> {
    let output =
        Command::new("winget").args(args).creation_flags(CREATE_NO_WINDOW).output().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound { Error::Missing("winget") } else { Error::Io(e) }
        })?;
    if output.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let tail: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).rev().take(3).collect();
    Err(Error::System(format!(
        "winget exited with {}: {}",
        output.status.code().unwrap_or(-1),
        tail.into_iter().rev().collect::<Vec<_>>().join(" / ")
    )))
}

/// Installs a Store app through winget, from the official `msstore`
/// source. Only ever called after the user clicked "Install".
pub fn install(app: &StoreApp) -> Result<()> {
    winget(&[
        "install",
        "--id",
        app.store_id,
        "--source",
        "msstore",
        "--exact",
        "--accept-package-agreements",
        "--accept-source-agreements",
        "--disable-interactivity",
    ])
}

/// Removes a Store app (used by "Put it back as it was").
pub fn uninstall(app: &StoreApp) -> Result<()> {
    winget(&["uninstall", "--id", app.store_id, "--source", "msstore", "--exact", "--disable-interactivity"])
}

/// Opens the app (first launch is where Dolby Access / DTS Sound Unbound
/// ask the user to pick "Home theater").
pub fn launch(app: &StoreApp) -> Result<()> {
    let package = find_package(app).ok_or(Error::Missing(app.name))?;
    let entries = package.GetAppListEntries().map_err(|e| Error::System(e.to_string()))?;
    let entry = entries.GetAt(0).map_err(|e| Error::System(e.to_string()))?;
    entry.LaunchAsync().and_then(|op| op.join()).map_err(|e| Error::System(e.to_string()))?;
    Ok(())
}

/// Opens Settings › System › Sound.
pub fn open_sound_settings() {
    unsafe {
        ShellExecuteW(
            None,
            &HSTRING::from("open"),
            &HSTRING::from("ms-settings:sound"),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}
