//! Files shared between the service (LocalSystem) and the app (the user),
//! in `%ProgramData%\Hearsmith\A2DP`:
//!
//! - `status.json`, written by the service: what each headset is doing.
//! - `settings.json`, written by the app: the per-headset quality choice,
//!   read by the service at each connection.
//!
//! Both are keyed by Bluetooth address, `AA:BB:CC:DD:EE:FF`.

use crate::config::Preferences;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const STATUS_FILE: &str = "status.json";
pub const SETTINGS_FILE: &str = "settings.json";
pub const FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LinkState {
    /// Headset off or out of range.
    #[default]
    Disconnected,
    /// Signalling up, negotiating.
    Connecting,
    /// Stream configured, nothing playing.
    Ready,
    Streaming,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceStatus {
    pub state: LinkState,
    /// Codec in use, e.g. "LDAC 660 kbps".
    pub codec: Option<String>,
    /// What the headset offers, e.g. "SBC, aptX HD, LDAC".
    pub headset_codecs: Option<String>,
    /// Headset-reported latency.
    pub latency_ms: Option<u32>,
    /// Last problem, in English, for the log / bug reports.
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StatusFile {
    pub version: u32,
    pub devices: BTreeMap<String, DeviceStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SettingsFile {
    pub devices: BTreeMap<String, Preferences>,
}

impl SettingsFile {
    pub fn preferences(&self, address: u64) -> Preferences {
        self.devices.get(&format_address(address)).copied().unwrap_or_default()
    }
}

pub fn format_address(address: u64) -> String {
    let b = address.to_be_bytes();
    format!("{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}", b[2], b[3], b[4], b[5], b[6], b[7])
}

/// Accepts `AA:BB:CC:DD:EE:FF`, `aa-bb-…` or the 12 hex digits alone.
pub fn parse_address(text: &str) -> Option<u64> {
    let hex: String = text.chars().filter(|c| !matches!(c, ':' | '-')).collect();
    if hex.len() != 12 {
        return None;
    }
    u64::from_str_radix(&hex, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::QualityPreference;

    #[test]
    fn addresses_round_trip() {
        assert_eq!(format_address(0x1234_5678_9ABC), "12:34:56:78:9A:BC");
        let a = 0x0000_A0B1_C2D3_E4F5;
        assert_eq!(format_address(a), "A0:B1:C2:D3:E4:F5");
        assert_eq!(parse_address("A0:B1:C2:D3:E4:F5"), Some(a));
        assert_eq!(parse_address("a0b1c2d3e4f5"), Some(a));
        assert_eq!(parse_address("A0:B1"), None);
    }

    #[test]
    fn settings_default_per_device() {
        let s: SettingsFile = serde_json::from_str(r#"{"devices":{"A0:B1:C2:D3:E4:F5":{"quality":"best"}}}"#).unwrap();
        assert_eq!(s.preferences(0xA0B1_C2D3_E4F5).quality, QualityPreference::Best);
        assert_eq!(s.preferences(0x1).quality, QualityPreference::Balanced);
    }

    #[test]
    fn status_serialises_kebab_case() {
        let mut f = StatusFile { version: FORMAT_VERSION, ..Default::default() };
        f.devices
            .insert("A0:B1:C2:D3:E4:F5".into(), DeviceStatus { state: LinkState::Streaming, ..Default::default() });
        let json = serde_json::to_string(&f).unwrap();
        assert!(json.contains(r#""state":"streaming""#));
    }
}
