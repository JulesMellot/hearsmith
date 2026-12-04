//! M2 — Bluetooth audio without a driver.
//!
//! * Lists Bluetooth audio devices (detection lives in `hearsmith-core`).
//! * Blocks the Hands-Free profile for a chosen device, the same switch as
//!   the "Handsfree Telephony" checkbox of the classic Control Panel, by
//!   calling `BluetoothSetServiceState` through the elevated helper.
//! * Detects which app opened the headset microphone (which is what makes
//!   Windows drop to phone quality) by watching audio sessions on the
//!   Hands-Free capture endpoint.

#[cfg(windows)]
pub mod a2dp_windows;
#[cfg(windows)]
pub mod windows;

/// Hands-Free profile service class (HFP), 0x111E.
pub const HANDSFREE_UUID16: u16 = 0x111E;

/// Expands a 16-bit Bluetooth SIG UUID to its 128-bit form.
pub fn bluetooth_uuid(short: u16) -> String {
    format!("0000{short:04x}-0000-1000-8000-00805f9b34fb")
}

/// Extracts the 16-bit value from a Bluetooth base UUID string.
pub fn uuid16_of(uuid: &str) -> Option<u16> {
    let uuid = uuid.trim().trim_matches(['{', '}']).to_ascii_lowercase();
    let rest = uuid.strip_prefix("0000")?;
    let (short, base) = rest.split_at_checked(4)?;
    (base == "-0000-1000-8000-00805f9b34fb").then(|| u16::from_str_radix(short, 16).ok())?
}

/// `aa:bb:cc:dd:ee:ff` (or with `-`, or bare hex) → 48-bit address.
pub fn parse_mac(text: &str) -> Option<u64> {
    let hex: String = text.chars().filter(|c| *c != ':' && *c != '-').collect();
    if hex.len() != 12 {
        return None;
    }
    u64::from_str_radix(&hex, 16).ok()
}

/// 48-bit address → `aa:bb:cc:dd:ee:ff`.
pub fn format_mac(addr: u64) -> String {
    (0..6).rev().map(|i| format!("{:02x}", (addr >> (i * 8)) & 0xFF)).collect::<Vec<_>>().join(":")
}

/// Settings key of a Bluetooth device.
pub fn device_id(addr: u64) -> String {
    format!("bt:{}", format_mac(addr))
}

/// Friendly name of an app from its executable path
/// (`C:\...\Discord.exe` → `Discord`).
pub fn app_display_name(exe_path: &str) -> String {
    let file = exe_path.rsplit(['\\', '/']).next().unwrap_or(exe_path);
    let stem = file.strip_suffix(".exe").or_else(|| file.strip_suffix(".EXE")).unwrap_or(file);
    const KNOWN: &[(&str, &str)] = &[
        ("ms-teams", "Teams"),
        ("teams", "Teams"),
        ("zoom", "Zoom"),
        ("discord", "Discord"),
        ("slack", "Slack"),
        ("skype", "Skype"),
        ("chrome", "Chrome"),
        ("msedge", "Edge"),
        ("firefox", "Firefox"),
        ("obs64", "OBS"),
        ("steam", "Steam"),
        ("steamwebhelper", "Steam"),
        ("whatsapp", "WhatsApp"),
        ("telegram", "Telegram"),
    ];
    let lower = stem.to_ascii_lowercase();
    KNOWN.iter().find(|(k, _)| *k == lower).map(|(_, v)| (*v).to_owned()).unwrap_or_else(|| stem.to_owned())
}

/// Device instance IDs of the A2DP (Audio Sink, 0x110B) node of a headset
/// start with this; the address follows near the end.
pub const A2DP_INSTANCE_PREFIX: &str = r"BTHENUM\{0000110B-0000-1000-8000-00805F9B34FB}";

/// Kernel service name of the experimental Hearsmith A2DP driver.
pub const A2DP_DRIVER_SERVICE: &str = "hearsmith_a2dp";

/// Is `instance_id` the A2DP node of the headset at `address`?
/// (`BTHENUM\{0000110b-…}_VID&…\8&2a1b&0&A0B1C2D3E4F5_C00000000`)
pub fn is_a2dp_instance(instance_id: &str, address: u64) -> bool {
    let id = instance_id.to_ascii_uppercase();
    id.starts_with(A2DP_INSTANCE_PREFIX) && id.contains(&format!("&{address:012X}_"))
}

/// The things the elevated helper can be asked to do, and how they are
/// passed on its command line. Shared by the app (caller) and the helper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelperCommand {
    /// Enable / disable a Bluetooth service on one paired device.
    SetService { address: u64, service: u16, enabled: bool },
    /// Use (or stop using) the experimental Hearsmith driver for the A2DP
    /// node of one headset.
    A2dpDriver { address: u64, enabled: bool },
    /// Windows test mode (test-signed drivers). Takes effect after a restart.
    TestSigning { enabled: bool },
}

/// Exit codes of the helper.
pub mod exit {
    pub const OK: i32 = 0;
    pub const BAD_ARGS: i32 = 2;
    pub const NOT_FOUND: i32 = 3;
    pub const FAILED: i32 = 4;
    /// Test mode is off (or not active until the next restart).
    pub const TEST_MODE_OFF: i32 = 5;
    /// Secure Boot forbids test mode.
    pub const SECURE_BOOT: i32 = 6;
    /// This build has no driver package (local build, or files missing).
    pub const NO_PACKAGE: i32 = 7;
    /// Done, but Windows wants a restart.
    pub const RESTART_NEEDED: i32 = 8;
}

fn on_off(enabled: bool) -> String {
    if enabled { "on" } else { "off" }.into()
}

fn parse_on_off(text: &str) -> Option<bool> {
    match text {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

/// Services the helper may touch. Anything else is refused.
pub const ALLOWED_SERVICES: &[u16] = &[HANDSFREE_UUID16];

impl HelperCommand {
    pub fn to_args(&self) -> Vec<String> {
        match self {
            Self::SetService { address, service, enabled } => {
                vec!["set-service".into(), format_mac(*address), format!("{service:04x}"), on_off(*enabled)]
            }
            Self::A2dpDriver { address, enabled } => vec!["a2dp-driver".into(), format_mac(*address), on_off(*enabled)],
            Self::TestSigning { enabled } => vec!["test-signing".into(), on_off(*enabled)],
        }
    }

    pub fn from_args<S: AsRef<str>>(args: &[S]) -> Option<Self> {
        match args {
            [cmd, addr, svc, state] if cmd.as_ref() == "set-service" => {
                let address = parse_mac(addr.as_ref())?;
                let service = u16::from_str_radix(svc.as_ref(), 16).ok()?;
                if !ALLOWED_SERVICES.contains(&service) {
                    return None;
                }
                let enabled = parse_on_off(state.as_ref())?;
                Some(Self::SetService { address, service, enabled })
            }
            [cmd, addr, state] if cmd.as_ref() == "a2dp-driver" => {
                Some(Self::A2dpDriver { address: parse_mac(addr.as_ref())?, enabled: parse_on_off(state.as_ref())? })
            }
            [cmd, state] if cmd.as_ref() == "test-signing" => {
                Some(Self::TestSigning { enabled: parse_on_off(state.as_ref())? })
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_round_trip() {
        let a = parse_mac("AA:bb:0c:dd:ee:0F").unwrap();
        assert_eq!(a, 0xAABB0CDDEE0F);
        assert_eq!(format_mac(a), "aa:bb:0c:dd:ee:0f");
        assert_eq!(parse_mac("aabb0cddee0f"), Some(a));
        assert_eq!(parse_mac("aa:bb"), None);
        assert_eq!(parse_mac("zz:bb:0c:dd:ee:0f"), None);
        assert_eq!(device_id(a), "bt:aa:bb:0c:dd:ee:0f");
    }

    #[test]
    fn new_commands_round_trip() {
        for cmd in [
            HelperCommand::A2dpDriver { address: 0xA0B1C2D3E4F5, enabled: true },
            HelperCommand::TestSigning { enabled: false },
        ] {
            assert_eq!(HelperCommand::from_args(&cmd.to_args()), Some(cmd));
        }
    }

    #[test]
    fn a2dp_instances() {
        let id =
            r"BTHENUM\{0000110b-0000-1000-8000-00805f9b34fb}_VID&0001054C_PID&0D58\8&2A1B&0&A0B1C2D3E4F5_C00000000";
        assert!(is_a2dp_instance(id, 0xA0B1C2D3E4F5));
        assert!(!is_a2dp_instance(id, 0xA0B1C2D3E4F6));
        let hfp = id.replace("110b", "111e");
        assert!(!is_a2dp_instance(&hfp, 0xA0B1C2D3E4F5));
    }

    #[test]
    fn uuids() {
        assert_eq!(bluetooth_uuid(HANDSFREE_UUID16), "0000111e-0000-1000-8000-00805f9b34fb");
        assert_eq!(uuid16_of("{0000111E-0000-1000-8000-00805F9B34FB}"), Some(0x111E));
        assert_eq!(uuid16_of("12345678-0000-1000-8000-00805f9b34fb"), None);
    }

    #[test]
    fn app_names() {
        assert_eq!(app_display_name(r"C:\Users\x\AppData\Local\Discord\app-1.0\Discord.exe"), "Discord");
        assert_eq!(app_display_name(r"C:\Program Files\WindowsApps\MSTeams\ms-teams.exe"), "Teams");
        assert_eq!(app_display_name("MyRecorder.exe"), "MyRecorder");
    }

    #[test]
    fn helper_args_round_trip() {
        let cmd = HelperCommand::SetService { address: 0x112233445566, service: HANDSFREE_UUID16, enabled: false };
        let args = cmd.to_args();
        assert_eq!(args, ["set-service", "11:22:33:44:55:66", "111e", "off"]);
        assert_eq!(HelperCommand::from_args(&args), Some(cmd));
    }

    #[test]
    fn helper_refuses_other_services_and_garbage() {
        assert_eq!(HelperCommand::from_args(&["set-service", "11:22:33:44:55:66", "110b", "off"]), None);
        assert_eq!(HelperCommand::from_args(&["set-service", "nope", "111e", "off"]), None);
        assert_eq!(HelperCommand::from_args(&["set-service", "11:22:33:44:55:66", "111e", "maybe"]), None);
        assert_eq!(HelperCommand::from_args(&["format", "c:"]), None);
        assert_eq!(HelperCommand::from_args(&["a2dp-driver", "11:22:33:44:55:66", "yes"]), None);
        assert_eq!(HelperCommand::from_args(&["test-signing", "on", "now"]), None);
        assert_eq!(HelperCommand::from_args::<&str>(&[]), None);
    }
}
