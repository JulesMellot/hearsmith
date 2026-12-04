//! What Hearsmith knows about the devices plugged into the machine.
//!
//! These types are filled by the detection layer (and the modules) and read
//! by the rules engine. They hold facts only, never decisions.

use serde::{Deserialize, Serialize};

/// Stable identifier of a device, used as the key in the settings file.
///
/// * HDMI outputs: the audio endpoint id (`{0.0.0.00000000}.{guid}`).
/// * Bluetooth devices: `bt:` followed by the lowercase MAC address.
pub type DeviceId = String;

#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub id: DeviceId,
    /// Name as Windows shows it ("LG TV", "Sonos Ace").
    pub name: String,
    pub kind: DeviceKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DeviceKind {
    HdmiOutput(HdmiFacts),
    Bluetooth(BluetoothFacts),
}

/// Compressed / object-based audio formats that matter to users.
///
/// The same struct describes both what the TV or receiver *announces* (EDID)
/// and what Windows *accepts* (format probe).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioCaps {
    /// Dolby Digital (AC-3).
    pub ac3: bool,
    /// Dolby Digital Plus (E-AC-3).
    pub eac3: bool,
    /// Dolby TrueHD / MAT.
    pub truehd: bool,
    /// Dolby Atmos, through DD+ (JOC) or MAT (object audio).
    pub atmos: bool,
    /// DTS core.
    pub dts: bool,
    /// DTS-HD (High Resolution / Master Audio).
    pub dts_hd: bool,
    /// DTS:X. From EDID this bit is reverse-engineered, see `docs/research.md`.
    pub dtsx: bool,
    /// Highest number of LPCM channels (2 = stereo, 8 = 7.1).
    pub max_pcm_channels: u8,
}

impl AudioCaps {
    pub fn has_any_bitstream(&self) -> bool {
        self.ac3 || self.eac3 || self.truehd || self.dts || self.dts_hd
    }
}

/// Facts gathered for one HDMI / DisplayPort audio output.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HdmiFacts {
    /// Formats the TV / receiver announces in its EDID. `None` when no
    /// matching EDID could be found.
    pub announced: Option<AudioCaps>,
    /// Formats Windows accepts on this output (`IsFormatSupported`).
    /// `None` when the probe could not run (device busy, unplugged...).
    pub accepted: Option<AudioCaps>,
    pub dolby_access_installed: bool,
    pub dts_app_installed: bool,
}

impl HdmiFacts {
    /// Best knowledge of what the sink supports: EDID first, otherwise what
    /// Windows accepts.
    pub fn sink_caps(&self) -> Option<AudioCaps> {
        self.announced.or(self.accepted)
    }
}

/// State of the Hands-Free (HFP) Bluetooth service on a device.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HandsFreeState {
    Enabled,
    Disabled,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BluetoothFacts {
    /// MAC address, `aa:bb:cc:dd:ee:ff`.
    pub address: String,
    pub connected: bool,
    pub handsfree: HandsFreeState,
    /// Applications currently holding the device microphone open, which is
    /// what forces Windows into the phone-quality Hands-Free profile.
    pub mic_users: Vec<String>,
    /// Active codec, when it can be known (M3 only for now).
    pub codec: Option<String>,
}
