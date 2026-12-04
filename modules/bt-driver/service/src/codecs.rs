//! A2DP media codec capabilities.
//!
//! Vendor ids / codec ids (A2DP vendor-specific codec, type 0xFF):
//!
//! | Codec    | Vendor id    | Codec id |
//! |----------|--------------|----------|
//! | aptX     | `0x0000004F` | `0x0001` |
//! | aptX HD  | `0x000000D7` | `0x0024` |
//! | LDAC     | `0x0000012D` | `0x00AA` |
//!
//! AAC and aptX Adaptive are recognised so they can be logged, but Hearsmith
//! will not encode them (patents / no free encoder).

pub const MEDIA_TYPE_AUDIO: u8 = 0x00;

pub const CODEC_SBC: u8 = 0x00;
pub const CODEC_MPEG12: u8 = 0x01;
pub const CODEC_AAC: u8 = 0x02;
pub const CODEC_VENDOR: u8 = 0xFF;

pub const APTX: (u32, u16) = (0x0000_004F, 0x0001);
pub const APTX_HD: (u32, u16) = (0x0000_00D7, 0x0024);
pub const APTX_ADAPTIVE: (u32, u16) = (0x0000_00D7, 0x00AD);
pub const LDAC: (u32, u16) = (0x0000_012D, 0x00AA);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    Sbc,
    Mpeg12,
    Aac,
    AptX,
    AptXHd,
    AptXAdaptive,
    Ldac,
    OtherVendor { vendor: u32, codec: u16 },
    Other(u8),
}

impl Codec {
    pub fn name(&self) -> String {
        match self {
            Self::Sbc => "SBC".into(),
            Self::Mpeg12 => "MPEG-1,2 Audio".into(),
            Self::Aac => "AAC".into(),
            Self::AptX => "aptX".into(),
            Self::AptXHd => "aptX HD".into(),
            Self::AptXAdaptive => "aptX Adaptive".into(),
            Self::Ldac => "LDAC".into(),
            Self::OtherVendor { vendor, codec } => format!("vendor {vendor:#010x}/{codec:#06x}"),
            Self::Other(t) => format!("codec type {t:#04x}"),
        }
    }

    /// Codecs Hearsmith plans to encode (free encoders available).
    pub fn is_supported_by_hearsmith(&self) -> bool {
        matches!(self, Self::Sbc | Self::AptX | Self::AptXHd | Self::Ldac)
    }
}

/// SBC capability bit fields (A2DP §4.3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SbcCaps {
    /// Bits: 0x8 = 16 kHz, 0x4 = 32 kHz, 0x2 = 44.1 kHz, 0x1 = 48 kHz.
    pub sampling: u8,
    /// Bits: 0x8 mono, 0x4 dual, 0x2 stereo, 0x1 joint stereo.
    pub channel_modes: u8,
    pub block_lengths: u8,
    pub subbands: u8,
    pub allocation: u8,
    pub min_bitpool: u8,
    pub max_bitpool: u8,
}

impl SbcCaps {
    pub fn sample_rates_hz(&self) -> Vec<u32> {
        [(0x8, 16_000), (0x4, 32_000), (0x2, 44_100), (0x1, 48_000)]
            .iter()
            .filter(|(bit, _)| self.sampling & bit != 0)
            .map(|(_, hz)| *hz)
            .collect()
    }
}

/// Media Codec service capability.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaCodec {
    pub media_type: u8,
    pub codec_type: u8,
    /// Codec-specific information elements (after vendor/codec id for
    /// vendor codecs).
    pub info: Vec<u8>,
    pub vendor: Option<(u32, u16)>,
}

impl MediaCodec {
    pub fn parse(body: &[u8]) -> Option<Self> {
        let [media, codec_type, info @ ..] = body else { return None };
        let media_type = media >> 4;
        if *codec_type == CODEC_VENDOR {
            let (ids, rest) = info.split_at_checked(6)?;
            let vendor = u32::from_le_bytes([ids[0], ids[1], ids[2], ids[3]]);
            let codec = u16::from_le_bytes([ids[4], ids[5]]);
            return Some(Self {
                media_type,
                codec_type: *codec_type,
                info: rest.to_vec(),
                vendor: Some((vendor, codec)),
            });
        }
        Some(Self { media_type, codec_type: *codec_type, info: info.to_vec(), vendor: None })
    }

    pub fn codec(&self) -> Codec {
        match (self.codec_type, self.vendor) {
            (CODEC_SBC, _) => Codec::Sbc,
            (CODEC_MPEG12, _) => Codec::Mpeg12,
            (CODEC_AAC, _) => Codec::Aac,
            (CODEC_VENDOR, Some(id)) if id == APTX => Codec::AptX,
            (CODEC_VENDOR, Some(id)) if id == APTX_HD => Codec::AptXHd,
            (CODEC_VENDOR, Some(id)) if id == APTX_ADAPTIVE => Codec::AptXAdaptive,
            (CODEC_VENDOR, Some(id)) if id == LDAC => Codec::Ldac,
            (CODEC_VENDOR, Some((vendor, codec))) => Codec::OtherVendor { vendor, codec },
            (t, _) => Codec::Other(t),
        }
    }

    pub fn sbc(&self) -> Option<SbcCaps> {
        if self.codec_type != CODEC_SBC {
            return None;
        }
        let [a, b, min, max, ..] = self.info[..] else { return None };
        Some(SbcCaps {
            sampling: a >> 4,
            channel_modes: a & 0x0F,
            block_lengths: b >> 4,
            subbands: (b >> 2) & 0x03,
            allocation: b & 0x03,
            min_bitpool: min,
            max_bitpool: max,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sbc_capabilities() {
        let c = MediaCodec::parse(&[0x00, 0x00, 0xFF, 0xFF, 0x02, 0x35]).unwrap();
        assert_eq!(c.codec(), Codec::Sbc);
        let sbc = c.sbc().unwrap();
        assert_eq!(sbc.sample_rates_hz(), vec![16_000, 32_000, 44_100, 48_000]);
        assert_eq!((sbc.min_bitpool, sbc.max_bitpool), (2, 53));
        assert_eq!(sbc.channel_modes, 0x0F);
    }

    #[test]
    fn vendor_codecs() {
        let ldac = MediaCodec::parse(&[0x00, 0xFF, 0x2D, 0x01, 0x00, 0x00, 0xAA, 0x00, 0x3C, 0x07]).unwrap();
        assert_eq!(ldac.codec(), Codec::Ldac);
        assert_eq!(ldac.info, vec![0x3C, 0x07]);

        let aptx = MediaCodec::parse(&[0x00, 0xFF, 0x4F, 0x00, 0x00, 0x00, 0x01, 0x00, 0xFF]).unwrap();
        assert_eq!(aptx.codec(), Codec::AptX);

        let hd = MediaCodec::parse(&[0x00, 0xFF, 0xD7, 0x00, 0x00, 0x00, 0x24, 0x00, 0xFF, 0, 0, 0, 0]).unwrap();
        assert_eq!(hd.codec(), Codec::AptXHd);
        assert!(hd.codec().is_supported_by_hearsmith());

        let aac = MediaCodec::parse(&[0x00, 0x02, 0x80, 0x01, 0x8C, 0x83, 0xE8, 0x00]).unwrap();
        assert_eq!(aac.codec(), Codec::Aac);
        assert!(!aac.codec().is_supported_by_hearsmith());
    }

    #[test]
    fn short_vendor_block_is_rejected() {
        assert!(MediaCodec::parse(&[0x00, 0xFF, 0x2D, 0x01]).is_none());
    }
}
