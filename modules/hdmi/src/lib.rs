//! M1 — HDMI audio formats.
//!
//! Reads what a TV / receiver announces (EDID, CTA-861 Audio Data Block),
//! cross-checks it with what Windows accepts (`IsFormatSupported` with
//! IEC 61937 formats), and knows how to install the Store apps that unlock
//! Dolby Atmos and DTS:X. Nothing proprietary is bundled: the apps come from
//! the official Microsoft Store through winget, after the user agrees.

pub mod edid;

#[cfg(windows)]
pub mod windows;

use hearsmith_core::model::AudioCaps;

pub use edid::{Edid, parse as parse_edid};

/// A Microsoft Store app Hearsmith may offer to install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoreApp {
    /// Store product id, used with `winget --source msstore`.
    pub store_id: &'static str,
    /// Package family name, used to detect the app and launch it.
    pub family_name: &'static str,
    /// Product name (brand name, not translated).
    pub name: &'static str,
}

/// Dolby Access. Ids checked against the winget `msstore` source
/// (`storeedgefd.dsx.mp.microsoft.com/v9.0/packageManifests/9N0866FS04W8`).
pub const DOLBY_ACCESS: StoreApp = StoreApp {
    store_id: "9N0866FS04W8",
    family_name: "DolbyLaboratories.DolbyAccess_rz1tebttyb220",
    name: "Dolby Access",
};

/// DTS Sound Unbound. Same verification as above (`9PJ0NKL8MCSJ`).
pub const DTS_SOUND_UNBOUND: StoreApp = StoreApp {
    store_id: "9PJ0NKL8MCSJ",
    family_name: "DTSInc.DTSSoundUnbound_t5j2fzbtdg37r",
    name: "DTS Sound Unbound",
};

/// Finds the EDID that belongs to an audio output.
///
/// Windows names HDMI outputs after the display (`LG TV (NVIDIA High
/// Definition Audio)`), and the display name comes from the EDID Monitor
/// Name descriptor. The longest matching name wins. When nothing matches
/// and `only_one_output` is true, the only EDID announcing audio is used.
pub fn match_edid<'a>(endpoint_name: &str, edids: &'a [Edid], only_one_output: bool) -> Option<&'a Edid> {
    let haystack = endpoint_name.to_lowercase();
    let by_name = edids
        .iter()
        .filter_map(|e| {
            let name = e.monitor_name.as_deref()?.trim().to_lowercase();
            (!name.is_empty() && haystack.contains(&name)).then_some((name.len(), e))
        })
        .max_by_key(|(len, _)| *len)
        .map(|(_, e)| e);
    if by_name.is_some() {
        return by_name;
    }
    if only_one_output {
        let mut with_audio = edids.iter().filter(|e| !e.audio.is_empty());
        if let (Some(e), None) = (with_audio.next(), with_audio.next()) {
            return Some(e);
        }
    }
    None
}

/// Names of the formats present in `caps`, for the "Details" section.
pub fn caps_names(caps: &AudioCaps) -> Vec<String> {
    let pairs = [
        (caps.ac3, "Dolby Digital"),
        (caps.eac3, "Dolby Digital Plus"),
        (caps.truehd, "Dolby TrueHD"),
        (caps.atmos, "Dolby Atmos"),
        (caps.dts, "DTS"),
        (caps.dts_hd, "DTS-HD"),
        (caps.dtsx, "DTS:X"),
    ];
    pairs.iter().filter(|(on, _)| *on).map(|(_, n)| (*n).to_owned()).collect()
}
