//! Codec choice and stream configuration.
//!
//! The driver's Windows audio output runs at 48 kHz, 16-bit stereo, so a
//! codec is only chosen if the headset accepts 48 kHz stereo (every A2DP
//! sink must accept 48 kHz SBC). Preference order: LDAC, aptX HD, aptX, SBC,
//! unless the user picked a codec.

use crate::avdtp::{Capability, StreamEndpoint, category};
use crate::codecs::{APTX, APTX_HD, CODEC_SBC, CODEC_VENDOR, Codec, LDAC, MEDIA_TYPE_AUDIO, MediaCodec};
use hearsmith_codecs::{ldac, sbc};
use serde::{Deserialize, Serialize};

pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;

/// Local stream endpoints (one per codec, like BlueZ).
pub const SEID_SBC: u8 = 1;
pub const SEID_APTX: u8 = 2;
pub const SEID_APTX_HD: u8 = 3;
pub const SEID_LDAC: u8 = 4;
pub const LOCAL_SEIDS: [u8; 4] = [SEID_SBC, SEID_APTX, SEID_APTX_HD, SEID_LDAC];

/// Highest SBC bitpool Hearsmith asks for in joint stereo (about 345 kbps at
/// 48 kHz, the "high quality" setting of A2DP §4.3).
pub const SBC_MAX_BITPOOL: u8 = 53;

/// What the user can choose per device ("Quality" in Details).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum QualityPreference {
    /// Best codec, highest bit rate.
    Best,
    /// Best codec, LDAC at 660 kbps: fewer drop-outs.
    #[default]
    Balanced,
    /// Most robust: LDAC 330 kbps, smaller SBC bitpool.
    Stable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub quality: QualityPreference,
    /// Force one codec (falls back to the automatic order if unavailable).
    pub codec: Option<PreferredCodec>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PreferredCodec {
    Sbc,
    Aptx,
    AptxHd,
    Ldac,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodecConfig {
    Sbc(sbc::Config),
    AptX,
    AptXHd,
    Ldac(ldac::Quality),
}

impl CodecConfig {
    pub fn local_seid(&self) -> u8 {
        match self {
            Self::Sbc(_) => SEID_SBC,
            Self::AptX => SEID_APTX,
            Self::AptXHd => SEID_APTX_HD,
            Self::Ldac(_) => SEID_LDAC,
        }
    }

    pub fn codec(&self) -> Codec {
        match self {
            Self::Sbc(_) => Codec::Sbc,
            Self::AptX => Codec::AptX,
            Self::AptXHd => Codec::AptXHd,
            Self::Ldac(_) => Codec::Ldac,
        }
    }

    /// Body of the Media Codec capability for SET_CONFIGURATION /
    /// GET_CONFIGURATION.
    pub fn media_codec(&self) -> Vec<u8> {
        match self {
            Self::Sbc(c) => {
                let mode = match c.channel_mode {
                    sbc::ChannelMode::Mono => 0x08,
                    sbc::ChannelMode::DualChannel => 0x04,
                    sbc::ChannelMode::Stereo => 0x02,
                    sbc::ChannelMode::JointStereo => 0x01,
                };
                let blocks = match c.blocks {
                    4 => 0x80,
                    8 => 0x40,
                    12 => 0x20,
                    _ => 0x10,
                };
                let subbands = if c.subbands == 4 { 0x08 } else { 0x04 };
                let alloc = if c.allocation == sbc::Allocation::Snr { 0x02 } else { 0x01 };
                vec![MEDIA_TYPE_AUDIO << 4, CODEC_SBC, 0x10 | mode, blocks | subbands | alloc, 2, c.bitpool]
            }
            Self::AptX => vendor(APTX, &[0x12]),
            Self::AptXHd => vendor(APTX_HD, &[0x12, 0, 0, 0, 0]),
            Self::Ldac(_) => vendor(LDAC, &[0x10, 0x01]),
        }
    }

    /// Short text for logs and the Details dialog ("LDAC 660 kbps").
    pub fn describe(&self) -> String {
        match self {
            Self::Sbc(c) => format!("SBC {} kbps", c.bitrate() / 1000),
            Self::AptX => "aptX 384 kbps".into(),
            Self::AptXHd => "aptX HD 576 kbps".into(),
            Self::Ldac(q) => format!(
                "LDAC {} kbps",
                match q {
                    ldac::Quality::High => 909,
                    ldac::Quality::Standard => 606,
                    ldac::Quality::Mobile => 303,
                }
            ),
        }
    }
}

fn vendor((vendor, codec): (u32, u16), info: &[u8]) -> Vec<u8> {
    let mut out = vec![MEDIA_TYPE_AUDIO << 4, CODEC_VENDOR];
    out.extend_from_slice(&vendor.to_le_bytes());
    out.extend_from_slice(&codec.to_le_bytes());
    out.extend_from_slice(info);
    out
}

/// A negotiated stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamConfig {
    pub codec: CodecConfig,
    pub remote_seid: u8,
    pub delay_reporting: bool,
}

impl StreamConfig {
    /// Capabilities sent in SET_CONFIGURATION / GET_CONFIGURATION.
    pub fn capabilities(&self) -> Vec<(u8, Vec<u8>)> {
        let mut caps = vec![(category::MEDIA_TRANSPORT, vec![])];
        if self.delay_reporting {
            caps.push((category::DELAY_REPORTING, vec![]));
        }
        caps.push((category::MEDIA_CODEC, self.codec.media_codec()));
        caps
    }
}

/// What the local endpoint `seid` offers (answers to GET_CAPABILITIES).
pub fn local_capabilities(seid: u8, include_delay_reporting: bool) -> Option<Vec<(u8, Vec<u8>)>> {
    let codec = match seid {
        // 48 kHz; joint stereo, stereo, dual; all block lengths, both
        // subband counts and allocations; bitpool 2..=53.
        SEID_SBC => vec![MEDIA_TYPE_AUDIO << 4, CODEC_SBC, 0x17, 0xFF, 2, SBC_MAX_BITPOOL],
        SEID_APTX => vendor(APTX, &[0x12]),
        SEID_APTX_HD => vendor(APTX_HD, &[0x12, 0, 0, 0, 0]),
        SEID_LDAC => vendor(LDAC, &[0x10, 0x01]),
        _ => return None,
    };
    let mut caps = vec![(category::MEDIA_TRANSPORT, vec![])];
    if include_delay_reporting {
        caps.push((category::DELAY_REPORTING, vec![]));
    }
    caps.push((category::MEDIA_CODEC, codec));
    Some(caps)
}

/// SBC settings for the headset's capabilities, or `None` if it cannot
/// take 48 kHz stereo.
fn sbc_config(caps: &MediaCodec, quality: QualityPreference) -> Option<sbc::Config> {
    let c = caps.sbc()?;
    if c.sampling & 0x1 == 0 {
        return None;
    }
    let channel_mode =
        [(0x1, sbc::ChannelMode::JointStereo), (0x2, sbc::ChannelMode::Stereo), (0x4, sbc::ChannelMode::DualChannel)]
            .into_iter()
            .find(|(bit, _)| c.channel_modes & bit != 0)?
            .1;
    let blocks = [(0x1, 16), (0x2, 12), (0x4, 8), (0x8, 4)].into_iter().find(|(bit, _)| c.block_lengths & bit != 0)?.1;
    let subbands = if c.subbands & 0x1 != 0 {
        8
    } else if c.subbands & 0x2 != 0 {
        4
    } else {
        return None;
    };
    let allocation = if c.allocation & 0x1 != 0 { sbc::Allocation::Loudness } else { sbc::Allocation::Snr };
    let wanted = match quality {
        QualityPreference::Best | QualityPreference::Balanced => SBC_MAX_BITPOOL,
        QualityPreference::Stable => 35,
    };
    // Dual channel splits the bitpool per channel.
    let wanted = if channel_mode == sbc::ChannelMode::DualChannel { wanted.div_ceil(2) } else { wanted };
    let bitpool = wanted.min(c.max_bitpool).max(c.min_bitpool.max(2));
    let config =
        sbc::Config { frequency: sbc::Frequency::Hz48000, channel_mode, blocks, subbands, allocation, bitpool };
    config.validate().ok()?;
    Some(config)
}

/// Vendor codec bytes advertise 48 kHz stereo?
fn vendor_48k_stereo(caps: &MediaCodec, codec: Codec) -> bool {
    match codec {
        // aptX / aptX HD: high nibble sampling (0x10 = 48 kHz), low nibble
        // channel mode (0x02 = stereo).
        Codec::AptX | Codec::AptXHd => caps.info.first().is_some_and(|b| b & 0x10 != 0 && b & 0x02 != 0),
        // LDAC: byte 0 sampling (0x10 = 48 kHz), byte 1 mode (0x01 stereo).
        Codec::Ldac => matches!(caps.info[..], [rate, mode, ..] if rate & 0x10 != 0 && mode & 0x01 != 0),
        _ => false,
    }
}

fn ldac_quality(quality: QualityPreference) -> ldac::Quality {
    match quality {
        QualityPreference::Best => ldac::Quality::High,
        QualityPreference::Balanced => ldac::Quality::Standard,
        QualityPreference::Stable => ldac::Quality::Mobile,
    }
}

/// A remote sink endpoint and what it can do.
#[derive(Debug, Clone)]
pub struct RemoteEndpoint {
    pub endpoint: StreamEndpoint,
    pub capabilities: Vec<Capability>,
}

impl RemoteEndpoint {
    fn media_codec(&self) -> Option<&MediaCodec> {
        self.capabilities.iter().find_map(|c| match c {
            Capability::MediaCodec(m) => Some(m),
            _ => None,
        })
    }

    fn delay_reporting(&self) -> bool {
        self.capabilities.contains(&Capability::DelayReporting)
    }

    fn offer(&self, prefs: &Preferences) -> Option<StreamConfig> {
        let caps = self.media_codec()?;
        let codec = match caps.codec() {
            Codec::Sbc => CodecConfig::Sbc(sbc_config(caps, prefs.quality)?),
            c @ (Codec::AptX | Codec::AptXHd | Codec::Ldac) if vendor_48k_stereo(caps, c) => match c {
                Codec::AptX => CodecConfig::AptX,
                Codec::AptXHd => CodecConfig::AptXHd,
                _ => CodecConfig::Ldac(ldac_quality(prefs.quality)),
            },
            _ => return None,
        };
        Some(StreamConfig { codec, remote_seid: self.endpoint.seid, delay_reporting: self.delay_reporting() })
    }
}

fn rank(codec: &CodecConfig, prefs: &Preferences) -> u8 {
    let forced = match (prefs.codec, codec) {
        (Some(PreferredCodec::Sbc), CodecConfig::Sbc(_))
        | (Some(PreferredCodec::Aptx), CodecConfig::AptX)
        | (Some(PreferredCodec::AptxHd), CodecConfig::AptXHd)
        | (Some(PreferredCodec::Ldac), CodecConfig::Ldac(_)) => 10,
        _ => 0,
    };
    forced
        + match codec {
            CodecConfig::Ldac(_) => 4,
            CodecConfig::AptXHd => 3,
            CodecConfig::AptX => 2,
            CodecConfig::Sbc(_) => 1,
        }
}

/// Picks the best configuration among the headset's free audio sinks.
pub fn choose(endpoints: &[RemoteEndpoint], prefs: &Preferences) -> Option<StreamConfig> {
    endpoints
        .iter()
        .filter(|e| e.endpoint.is_sink && !e.endpoint.in_use && e.endpoint.media_type == MEDIA_TYPE_AUDIO)
        .filter_map(|e| e.offer(prefs))
        .max_by_key(|c| rank(&c.codec, prefs))
}

/// Validates a configuration the headset sets on one of our endpoints
/// (the headset acting as initiator).
pub fn accept_remote(local_seid: u8, remote_seid: u8, caps: &[Capability]) -> Result<StreamConfig, u8> {
    use crate::avdtp::error;
    let codec_caps = caps
        .iter()
        .find_map(|c| match c {
            Capability::MediaCodec(m) => Some(m),
            _ => None,
        })
        .ok_or(error::UNSUPPORTED_CONFIGURATION)?;
    let delay_reporting = caps.contains(&Capability::DelayReporting);
    let codec = match (local_seid, codec_caps.codec()) {
        (SEID_SBC, Codec::Sbc) => {
            let c = codec_caps.sbc().ok_or(error::UNSUPPORTED_CONFIGURATION)?;
            let single = |v: u8| v.count_ones() == 1;
            if c.sampling != 0x1
                || !single(c.channel_modes)
                || !single(c.block_lengths)
                || !single(c.subbands)
                || !single(c.allocation)
            {
                return Err(error::UNSUPPORTED_CONFIGURATION);
            }
            let config = sbc_config(codec_caps, QualityPreference::Best)
                .map(|cfg| sbc::Config { bitpool: c.max_bitpool.min(SBC_MAX_BITPOOL), ..cfg })
                .ok_or(error::UNSUPPORTED_CONFIGURATION)?;
            config.validate().map_err(|_| error::UNSUPPORTED_CONFIGURATION)?;
            CodecConfig::Sbc(config)
        }
        (SEID_APTX, Codec::AptX) if vendor_48k_stereo(codec_caps, Codec::AptX) => CodecConfig::AptX,
        (SEID_APTX_HD, Codec::AptXHd) if vendor_48k_stereo(codec_caps, Codec::AptXHd) => CodecConfig::AptXHd,
        (SEID_LDAC, Codec::Ldac) if vendor_48k_stereo(codec_caps, Codec::Ldac) => {
            CodecConfig::Ldac(ldac::Quality::Standard)
        }
        (seid, _) if !LOCAL_SEIDS.contains(&seid) => return Err(error::BAD_ACP_SEID),
        _ => return Err(error::UNSUPPORTED_CONFIGURATION),
    };
    Ok(StreamConfig { codec, remote_seid, delay_reporting })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avdtp::parse_capabilities;

    fn sink(seid: u8, caps: &[u8]) -> RemoteEndpoint {
        RemoteEndpoint {
            endpoint: StreamEndpoint { seid, in_use: false, media_type: 0, is_sink: true },
            capabilities: parse_capabilities(caps).unwrap(),
        }
    }

    fn sbc_sink(seid: u8) -> RemoteEndpoint {
        sink(seid, &[0x01, 0x00, 0x07, 0x06, 0x00, 0x00, 0xFF, 0xFF, 0x02, 0x35])
    }

    fn ldac_sink(seid: u8) -> RemoteEndpoint {
        sink(seid, &[0x01, 0x00, 0x08, 0x00, 0x07, 0x0A, 0x00, 0xFF, 0x2D, 0x01, 0x00, 0x00, 0xAA, 0x00, 0x3C, 0x07])
    }

    fn aptx_hd_sink(seid: u8) -> RemoteEndpoint {
        sink(seid, &[0x01, 0x00, 0x07, 0x0D, 0x00, 0xFF, 0xD7, 0x00, 0x00, 0x00, 0x24, 0x00, 0x32, 0, 0, 0, 0])
    }

    #[test]
    fn prefers_ldac_then_aptx_hd() {
        let prefs = Preferences::default();
        let all = [sbc_sink(1), aptx_hd_sink(2), ldac_sink(3)];
        let c = choose(&all, &prefs).unwrap();
        assert_eq!(c.codec, CodecConfig::Ldac(ldac::Quality::Standard));
        assert_eq!(c.remote_seid, 3);
        assert!(c.delay_reporting);
        let c = choose(&all[..2], &prefs).unwrap();
        assert_eq!(c.codec, CodecConfig::AptXHd);
    }

    #[test]
    fn user_choice_wins_when_available() {
        let prefs = Preferences { codec: Some(PreferredCodec::Sbc), ..Default::default() };
        let c = choose(&[sbc_sink(1), ldac_sink(3)], &prefs).unwrap();
        assert!(matches!(c.codec, CodecConfig::Sbc(_)));
        let prefs = Preferences { codec: Some(PreferredCodec::Aptx), ..Default::default() };
        assert!(matches!(choose(&[sbc_sink(1), ldac_sink(3)], &prefs).unwrap().codec, CodecConfig::Ldac(_)));
    }

    #[test]
    fn sbc_uses_a_good_bitpool() {
        let c = choose(&[sbc_sink(1)], &Preferences::default()).unwrap();
        let CodecConfig::Sbc(sbc) = c.codec else { panic!() };
        assert_eq!(sbc.channel_mode, sbc::ChannelMode::JointStereo);
        assert_eq!((sbc.blocks, sbc.subbands, sbc.bitpool), (16, 8, 53));
        assert_eq!(c.codec.media_codec(), vec![0x00, 0x00, 0x11, 0x15, 0x02, 53]);
        let stable = Preferences { quality: QualityPreference::Stable, ..Default::default() };
        let CodecConfig::Sbc(sbc) = choose(&[sbc_sink(1)], &stable).unwrap().codec else { panic!() };
        assert_eq!(sbc.bitpool, 35);
    }

    #[test]
    fn skips_endpoints_without_48k_or_in_use() {
        // aptX HD at 44.1 kHz only.
        let hd_44 = sink(2, &[0x07, 0x0D, 0x00, 0xFF, 0xD7, 0x00, 0x00, 0x00, 0x24, 0x00, 0x22, 0, 0, 0, 0]);
        assert!(choose(&[hd_44], &Preferences::default()).is_none());
        let mut busy = ldac_sink(3);
        busy.endpoint.in_use = true;
        assert!(matches!(choose(&[busy, sbc_sink(1)], &Preferences::default()).unwrap().codec, CodecConfig::Sbc(_)));
    }

    #[test]
    fn vendor_configuration_bytes() {
        assert_eq!(CodecConfig::AptX.media_codec(), vec![0x00, 0xFF, 0x4F, 0, 0, 0, 0x01, 0x00, 0x12]);
        assert_eq!(
            CodecConfig::Ldac(ldac::Quality::High).media_codec(),
            vec![0x00, 0xFF, 0x2D, 0x01, 0, 0, 0xAA, 0x00, 0x10, 0x01]
        );
        let caps = local_capabilities(SEID_APTX_HD, true).unwrap();
        assert_eq!(caps.len(), 3);
        assert!(local_capabilities(9, false).is_none());
    }

    #[test]
    fn accepts_a_valid_remote_configuration_only() {
        let ok = parse_capabilities(&[0x01, 0x00, 0x07, 0x06, 0x00, 0x00, 0x11, 0x15, 0x02, 0x30]).unwrap();
        let c = accept_remote(SEID_SBC, 5, &ok).unwrap();
        let CodecConfig::Sbc(sbc) = c.codec else { panic!() };
        assert_eq!(sbc.bitpool, 48);
        // Two sampling rates at once is not a configuration.
        let bad = parse_capabilities(&[0x07, 0x06, 0x00, 0x00, 0x31, 0x15, 0x02, 0x30]).unwrap();
        assert_eq!(accept_remote(SEID_SBC, 5, &bad), Err(crate::avdtp::error::UNSUPPORTED_CONFIGURATION));
        assert_eq!(accept_remote(9, 5, &ok), Err(crate::avdtp::error::BAD_ACP_SEID));
    }
}
