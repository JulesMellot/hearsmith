// SPDX-License-Identifier: MIT OR Apache-2.0
//
//! SBC encoder, written from the A2DP specification (appendix B).
//!
//! Floating point is fine here: this runs in the user-mode service, never in
//! the kernel. The output is checked against the reference libsbc decoder in
//! `tests/sbc_reference.rs`.

use std::f32::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Frequency {
    Hz16000,
    Hz32000,
    Hz44100,
    Hz48000,
}

impl Frequency {
    pub fn hz(self) -> u32 {
        match self {
            Self::Hz16000 => 16_000,
            Self::Hz32000 => 32_000,
            Self::Hz44100 => 44_100,
            Self::Hz48000 => 48_000,
        }
    }

    pub fn from_hz(hz: u32) -> Option<Self> {
        Some(match hz {
            16_000 => Self::Hz16000,
            32_000 => Self::Hz32000,
            44_100 => Self::Hz44100,
            48_000 => Self::Hz48000,
            _ => return None,
        })
    }

    fn code(self) -> u8 {
        match self {
            Self::Hz16000 => 0,
            Self::Hz32000 => 1,
            Self::Hz44100 => 2,
            Self::Hz48000 => 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelMode {
    Mono,
    DualChannel,
    Stereo,
    JointStereo,
}

impl ChannelMode {
    pub fn channels(self) -> usize {
        if self == Self::Mono { 1 } else { 2 }
    }

    fn code(self) -> u8 {
        match self {
            Self::Mono => 0,
            Self::DualChannel => 1,
            Self::Stereo => 2,
            Self::JointStereo => 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Allocation {
    Loudness,
    Snr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    pub frequency: Frequency,
    pub channel_mode: ChannelMode,
    /// 4, 8, 12 or 16.
    pub blocks: u8,
    /// 4 or 8.
    pub subbands: u8,
    pub allocation: Allocation,
    pub bitpool: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    Blocks(u8),
    Subbands(u8),
    Bitpool(u8),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Blocks(b) => write!(f, "invalid SBC block count {b}"),
            Self::Subbands(s) => write!(f, "invalid SBC subband count {s}"),
            Self::Bitpool(b) => write!(f, "SBC bitpool {b} out of range"),
        }
    }
}

impl std::error::Error for ConfigError {}

impl Config {
    /// The "high quality" setting most sources use (joint stereo, 16 blocks,
    /// 8 subbands, loudness) with the given bitpool.
    pub fn high_quality(frequency: Frequency, bitpool: u8) -> Self {
        Self {
            frequency,
            channel_mode: ChannelMode::JointStereo,
            blocks: 16,
            subbands: 8,
            allocation: Allocation::Loudness,
            bitpool,
        }
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        if ![4, 8, 12, 16].contains(&self.blocks) {
            return Err(ConfigError::Blocks(self.blocks));
        }
        if ![4, 8].contains(&self.subbands) {
            return Err(ConfigError::Subbands(self.subbands));
        }
        let per_channel_max = 16 * u32::from(self.subbands);
        let max = match self.channel_mode {
            ChannelMode::Mono | ChannelMode::DualChannel => per_channel_max,
            ChannelMode::Stereo | ChannelMode::JointStereo => 2 * per_channel_max,
        };
        if self.bitpool < 2 || u32::from(self.bitpool) > max.min(250) {
            return Err(ConfigError::Bitpool(self.bitpool));
        }
        Ok(())
    }

    pub fn channels(&self) -> usize {
        self.channel_mode.channels()
    }

    /// PCM samples per channel in one frame.
    pub fn frame_samples(&self) -> usize {
        usize::from(self.blocks) * usize::from(self.subbands)
    }

    /// Encoded frame length in bytes (A2DP §12.9).
    pub fn frame_length(&self) -> usize {
        let (sb, blocks, bitpool) = (usize::from(self.subbands), usize::from(self.blocks), usize::from(self.bitpool));
        let ch = self.channels();
        let header = 4 + (4 * sb * ch) / 8;
        header
            + match self.channel_mode {
                ChannelMode::Mono | ChannelMode::DualChannel => (blocks * ch * bitpool).div_ceil(8),
                ChannelMode::Stereo => (blocks * bitpool).div_ceil(8),
                ChannelMode::JointStereo => (sb + blocks * bitpool).div_ceil(8),
            }
    }

    /// Bit rate in bits per second.
    pub fn bitrate(&self) -> u32 {
        let frames_per_sec = self.frequency.hz() as f64 / self.frame_samples() as f64;
        (8.0 * self.frame_length() as f64 * frames_per_sec).round() as u32
    }
}

/// Prototype filter for 4 subbands (A2DP table 12.23), spec values verbatim.
#[allow(clippy::excessive_precision)]
const PROTO_4: [f32; 40] = [
    0.000_000_00e+00,
    5.365_489_76e-04,
    1.491_883_57e-03,
    2.733_709_04e-03,
    3.837_201_93e-03,
    3.892_051_49e-03,
    1.865_816_91e-03,
    -3.060_122_86e-03,
    1.091_376_20e-02,
    2.043_850_87e-02,
    2.887_573_92e-02,
    3.219_392_90e-02,
    2.587_678_11e-02,
    6.132_451_86e-03,
    -2.882_172_74e-02,
    -7.764_634_94e-02,
    1.355_932_74e-01,
    1.949_878_41e-01,
    2.466_366_62e-01,
    2.818_282_03e-01,
    2.943_153_32e-01,
    2.818_282_03e-01,
    2.466_366_62e-01,
    1.949_878_41e-01,
    -1.355_932_74e-01,
    -7.764_634_94e-02,
    -2.882_172_74e-02,
    6.132_451_86e-03,
    2.587_678_11e-02,
    3.219_392_90e-02,
    2.887_573_92e-02,
    2.043_850_87e-02,
    -1.091_376_20e-02,
    -3.060_122_86e-03,
    1.865_816_91e-03,
    3.892_051_49e-03,
    3.837_201_93e-03,
    2.733_709_04e-03,
    1.491_883_57e-03,
    5.365_489_76e-04,
];

/// Prototype filter for 8 subbands (A2DP table 12.24), spec values verbatim.
#[allow(clippy::excessive_precision)]
const PROTO_8: [f32; 80] = [
    0.000_000_00e+00,
    1.565_753_98e-04,
    3.432_564_25e-04,
    5.546_202_02e-04,
    8.239_195_06e-04,
    1.139_925_07e-03,
    1.476_401_69e-03,
    1.783_717_25e-03,
    2.011_825_42e-03,
    2.103_719_89e-03,
    1.994_545_54e-03,
    1.616_562_83e-03,
    9.021_545_02e-04,
    -1.788_053_61e-04,
    -1.649_730_98e-03,
    -3.497_174_54e-03,
    5.659_494_73e-03,
    8.029_411_63e-03,
    1.045_844_43e-02,
    1.274_723_35e-02,
    1.465_252_63e-02,
    1.590_456_03e-02,
    1.622_084_71e-02,
    1.531_841_06e-02,
    1.293_718_06e-02,
    8.857_575_40e-03,
    2.924_084_42e-03,
    -4.915_780_24e-03,
    -1.464_040_76e-02,
    -2.610_987_52e-02,
    -3.907_513_81e-02,
    -5.318_730_32e-02,
    6.799_894_31e-02,
    8.298_475_78e-02,
    9.757_539_18e-02,
    1.111_966_89e-01,
    1.232_645_48e-01,
    1.332_644_15e-01,
    1.407_535_05e-01,
    1.453_898_47e-01,
    1.469_550_68e-01,
    1.453_898_47e-01,
    1.407_535_05e-01,
    1.332_644_15e-01,
    1.232_645_48e-01,
    1.111_966_89e-01,
    9.757_539_18e-02,
    8.298_475_78e-02,
    -6.799_894_31e-02,
    -5.318_730_32e-02,
    -3.907_513_81e-02,
    -2.610_987_52e-02,
    -1.464_040_76e-02,
    -4.915_780_24e-03,
    2.924_084_42e-03,
    8.857_575_40e-03,
    1.293_718_06e-02,
    1.531_841_06e-02,
    1.622_084_71e-02,
    1.590_456_03e-02,
    1.465_252_63e-02,
    1.274_723_35e-02,
    1.045_844_43e-02,
    8.029_411_63e-03,
    -5.659_494_73e-03,
    -3.497_174_54e-03,
    -1.649_730_98e-03,
    -1.788_053_61e-04,
    9.021_545_02e-04,
    1.616_562_83e-03,
    1.994_545_54e-03,
    2.103_719_89e-03,
    2.011_825_42e-03,
    1.783_717_25e-03,
    1.476_401_69e-03,
    1.139_925_07e-03,
    8.239_195_06e-04,
    5.546_202_02e-04,
    3.432_564_25e-04,
    1.565_753_98e-04,
];

/// Loudness offsets (A2DP tables 12.20 and 12.21), indexed by frequency.
const OFFSET_4: [[i32; 4]; 4] = [[-1, 0, 0, 0], [-2, 0, 0, 1], [-2, 0, 0, 1], [-2, 0, 0, 1]];
const OFFSET_8: [[i32; 8]; 4] =
    [[-2, 0, 0, 0, 0, 0, 0, 1], [-3, 0, 0, 0, 0, 0, 1, 2], [-4, 0, 0, 0, 0, 0, 1, 2], [-4, 0, 0, 0, 0, 0, 1, 2]];

const SYNCWORD: u8 = 0x9C;
const MAX_SCALE_FACTOR: u32 = 15;

pub struct Encoder {
    config: Config,
    /// Analysis history per channel, newest sample first (X in the spec).
    history: [[f32; 80]; 2],
    /// Matrixing coefficients M[k][i] = cos((k + 0.5)(i - M/2)π/M).
    matrix: Vec<[f32; 16]>,
}

impl Encoder {
    pub fn new(config: Config) -> Result<Self, ConfigError> {
        config.validate()?;
        let m = usize::from(config.subbands);
        let matrix = (0..m)
            .map(|k| {
                let mut row = [0f32; 16];
                for (i, c) in row.iter_mut().enumerate().take(2 * m) {
                    *c = ((k as f32 + 0.5) * (i as f32 - m as f32 / 2.0) * PI / m as f32).cos();
                }
                row
            })
            .collect();
        Ok(Self { config, history: [[0.0; 80]; 2], matrix })
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Encode one frame from interleaved 16-bit PCM
    /// (`frame_samples() * channels()` values) and append it to `out`.
    pub fn encode_frame(&mut self, pcm: &[i16], out: &mut Vec<u8>) {
        let cfg = self.config;
        let m = usize::from(cfg.subbands);
        let blocks = usize::from(cfg.blocks);
        let channels = cfg.channels();
        assert_eq!(pcm.len(), blocks * m * channels, "one SBC frame of PCM expected");

        // Analysis: subband samples [block][channel][subband].
        let mut sb = vec![[[0f32; 8]; 2]; blocks];
        for (blk, samples) in sb.iter_mut().enumerate() {
            for (ch, out) in samples.iter_mut().enumerate().take(channels) {
                let input = (0..m).map(|i| f32::from(pcm[(blk * m + i) * channels + ch]));
                self.analyze(ch, input, &mut out[..m]);
            }
        }

        let mut scale = [[0u32; 8]; 2];
        for (ch, scale) in scale.iter_mut().enumerate().take(channels) {
            for (s, scale) in scale.iter_mut().enumerate().take(m) {
                *scale = scale_factor(sb.iter().map(|b| b[ch][s]));
            }
        }

        let mut joint = 0u8;
        if cfg.channel_mode == ChannelMode::JointStereo {
            // The last subband never uses joint stereo.
            for s in 0..m - 1 {
                let mid = sb.iter().map(|b| (b[0][s] + b[1][s]) / 2.0);
                let side = sb.iter().map(|b| (b[0][s] - b[1][s]) / 2.0);
                let (sm, ss) = (scale_factor(mid), scale_factor(side));
                if sm + ss < scale[0][s] + scale[1][s] {
                    joint |= 1 << (m - 1 - s);
                    scale[0][s] = sm;
                    scale[1][s] = ss;
                    for b in sb.iter_mut() {
                        let (l, r) = (b[0][s], b[1][s]);
                        b[0][s] = (l + r) / 2.0;
                        b[1][s] = (l - r) / 2.0;
                    }
                }
            }
        }

        let bits = bit_allocation(&cfg, &scale);

        // Header.
        let byte1 = (cfg.frequency.code() << 6)
            | ((cfg.blocks / 4 - 1) << 4)
            | (cfg.channel_mode.code() << 2)
            | (u8::from(cfg.allocation == Allocation::Snr) << 1)
            | u8::from(m == 8);
        let start = out.len();
        out.extend_from_slice(&[SYNCWORD, byte1, cfg.bitpool, 0]);

        let mut w = BitWriter::new(out);
        let mut crc = Crc8::new();
        crc.push(u32::from(byte1), 8);
        crc.push(u32::from(cfg.bitpool), 8);
        if cfg.channel_mode == ChannelMode::JointStereo {
            w.push(u32::from(joint), m as u32);
            crc.push(u32::from(joint), m as u32);
        }
        for scale in scale.iter().take(channels) {
            for &s in scale.iter().take(m) {
                w.push(s, 4);
                crc.push(s, 4);
            }
        }

        // Quantised samples.
        for samples in &sb {
            for ch in 0..channels {
                for s in 0..m {
                    let b = bits[ch][s];
                    if b == 0 {
                        continue;
                    }
                    let levels = (1u32 << b) - 1;
                    let scale_value = (2u32 << scale[ch][s]) as f32;
                    let q = ((samples[ch][s] / scale_value + 1.0) * levels as f32 / 2.0).floor();
                    w.push((q.max(0.0) as u32).min(levels), b);
                }
            }
        }
        w.flush();
        out[start + 3] = crc.value();
    }

    /// Polyphase analysis of one block for one channel (A2DP figure 12.5).
    fn analyze(&mut self, ch: usize, input: impl Iterator<Item = f32>, out: &mut [f32]) {
        let m = out.len();
        let x = &mut self.history[ch];
        let len = 10 * m;
        x.copy_within(0..len - m, m);
        for (i, sample) in input.enumerate() {
            x[m - 1 - i] = sample;
        }
        let proto: &[f32] = if m == 4 { &PROTO_4 } else { &PROTO_8 };
        let mut y = [0f32; 16];
        for (i, y) in y.iter_mut().enumerate().take(2 * m) {
            *y = (0..5).map(|j| proto[i + 2 * m * j] * x[i + 2 * m * j]).sum();
        }
        for (k, out) in out.iter_mut().enumerate() {
            *out = self.matrix[k].iter().zip(&y).take(2 * m).map(|(c, y)| c * y).sum();
        }
    }
}

/// Smallest scale factor `s` (0..=15) with `|sample| <= 2^(s+1)`.
fn scale_factor(samples: impl Iterator<Item = f32>) -> u32 {
    let peak = samples.fold(0f32, |a, s| a.max(s.abs()));
    let mut s = 0;
    while s < MAX_SCALE_FACTOR && peak > (2u32 << s) as f32 {
        s += 1;
    }
    s
}

/// Bit allocation (A2DP §12.6.3), straight from the specification.
fn bit_allocation(cfg: &Config, scale: &[[u32; 8]; 2]) -> [[u32; 8]; 2] {
    let m = usize::from(cfg.subbands);
    let freq = usize::from(cfg.frequency.code());
    let bitpool = i32::from(cfg.bitpool);

    let bitneed = |ch: usize, sb: usize| -> i32 {
        let sf = scale[ch][sb] as i32;
        if cfg.allocation == Allocation::Snr {
            return sf;
        }
        if sf == 0 {
            return -5;
        }
        let offset = if m == 4 { OFFSET_4[freq][sb] } else { OFFSET_8[freq][sb] };
        let loudness = sf - offset;
        if loudness > 0 { loudness / 2 } else { loudness }
    };

    let groups: Vec<Vec<(usize, usize)>> = match cfg.channel_mode {
        ChannelMode::Mono => vec![(0..m).map(|sb| (0, sb)).collect()],
        ChannelMode::DualChannel => (0..2).map(|ch| (0..m).map(|sb| (ch, sb)).collect()).collect(),
        // Stereo modes share the bitpool; the order (ch 0, ch 1 for each
        // subband) matters for the left-over distribution.
        ChannelMode::Stereo | ChannelMode::JointStereo => {
            vec![(0..m).flat_map(|sb| [(0, sb), (1, sb)]).collect()]
        }
    };

    let mut bits = [[0u32; 8]; 2];
    for group in groups {
        let need: Vec<i32> = group.iter().map(|&(ch, sb)| bitneed(ch, sb)).collect();
        let max_bitneed = need.iter().copied().max().unwrap_or(0).max(0);

        let mut bitcount = 0;
        let mut slicecount = 0;
        let mut bitslice = max_bitneed + 1;
        loop {
            bitslice -= 1;
            bitcount += slicecount;
            slicecount = 0;
            for &n in &need {
                if n > bitslice + 1 && n < bitslice + 16 {
                    slicecount += 1;
                } else if n == bitslice + 1 {
                    slicecount += 2;
                }
            }
            if bitcount + slicecount >= bitpool {
                break;
            }
        }
        if bitcount + slicecount == bitpool {
            bitcount += slicecount;
            bitslice -= 1;
        }

        let mut b: Vec<i32> = need.iter().map(|&n| if n < bitslice + 2 { 0 } else { (n - bitslice).min(16) }).collect();

        for (i, n) in need.iter().enumerate() {
            if bitcount >= bitpool {
                break;
            }
            if b[i] >= 2 && b[i] < 16 {
                b[i] += 1;
                bitcount += 1;
            } else if *n == bitslice + 1 && bitpool > bitcount + 1 {
                b[i] = 2;
                bitcount += 2;
            }
        }
        for v in b.iter_mut() {
            if bitcount >= bitpool {
                break;
            }
            if *v < 16 {
                *v += 1;
                bitcount += 1;
            }
        }

        for (&(ch, sb), v) in group.iter().zip(b) {
            bits[ch][sb] = v as u32;
        }
    }
    bits
}

struct BitWriter<'a> {
    out: &'a mut Vec<u8>,
    cache: u32,
    count: u32,
}

impl<'a> BitWriter<'a> {
    fn new(out: &'a mut Vec<u8>) -> Self {
        Self { out, cache: 0, count: 0 }
    }

    fn push(&mut self, value: u32, bits: u32) {
        for i in (0..bits).rev() {
            self.cache = (self.cache << 1) | ((value >> i) & 1);
            self.count += 1;
            if self.count == 8 {
                self.out.push(self.cache as u8);
                self.cache = 0;
                self.count = 0;
            }
        }
    }

    fn flush(&mut self) {
        if self.count > 0 {
            self.out.push((self.cache << (8 - self.count)) as u8);
            self.cache = 0;
            self.count = 0;
        }
    }
}

/// CRC-8, polynomial x^8 + x^4 + x^3 + x^2 + 1, initial value 0x0F.
struct Crc8(u8);

impl Crc8 {
    fn new() -> Self {
        Self(0x0F)
    }

    fn push(&mut self, value: u32, bits: u32) {
        for i in (0..bits).rev() {
            let bit = ((value >> i) & 1) as u8;
            let feedback = (self.0 >> 7) ^ bit;
            self.0 = (self.0 << 1) ^ if feedback != 0 { 0x1D } else { 0 };
        }
    }

    fn value(&self) -> u8 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_lengths_match_the_usual_settings() {
        // Values every A2DP source uses (BlueZ, Android).
        let hq = Config::high_quality(Frequency::Hz44100, 53);
        assert_eq!(hq.frame_length(), 119);
        assert_eq!(hq.bitrate(), 327_994);
        let hq48 = Config::high_quality(Frequency::Hz48000, 51);
        assert_eq!(hq48.frame_length(), 115);
        let mono = Config { channel_mode: ChannelMode::Mono, ..Config::high_quality(Frequency::Hz48000, 32) };
        assert_eq!(mono.frame_length(), 4 + 4 + 64);
    }

    #[test]
    fn invalid_configs_are_rejected() {
        let mut c = Config::high_quality(Frequency::Hz44100, 53);
        c.blocks = 5;
        assert_eq!(c.validate(), Err(ConfigError::Blocks(5)));
        let mut c = Config::high_quality(Frequency::Hz44100, 1);
        assert_eq!(c.validate(), Err(ConfigError::Bitpool(1)));
        c.bitpool = 251;
        assert!(c.validate().is_err());
        c.subbands = 6;
        c.bitpool = 30;
        assert_eq!(c.validate(), Err(ConfigError::Subbands(6)));
    }

    #[test]
    fn crc_matches_the_spec_table() {
        // First entries of the CRC table used by every SBC implementation:
        // crc_table[1] = 0x1D, crc_table[2] = 0x3A, crc_table[0x80] = 0x26.
        for (byte, expected) in [(1u32, 0x1Du8), (2, 0x3A), (0x80, 0x26)] {
            let mut c = Crc8(0);
            c.push(byte, 8);
            assert_eq!(c.value(), expected);
        }
    }

    #[test]
    fn frames_have_the_announced_length() {
        for mode in [ChannelMode::Mono, ChannelMode::DualChannel, ChannelMode::Stereo, ChannelMode::JointStereo] {
            for subbands in [4, 8] {
                let cfg = Config {
                    frequency: Frequency::Hz48000,
                    channel_mode: mode,
                    blocks: 16,
                    subbands,
                    allocation: Allocation::Loudness,
                    bitpool: 18,
                };
                let mut enc = Encoder::new(cfg).unwrap();
                let pcm: Vec<i16> = (0..cfg.frame_samples() * cfg.channels())
                    .map(|i| ((i as f32 * 0.05).sin() * 12_000.0) as i16)
                    .collect();
                let mut out = Vec::new();
                enc.encode_frame(&pcm, &mut out);
                assert_eq!(out.len(), cfg.frame_length(), "{mode:?} {subbands}");
                assert_eq!(out[0], SYNCWORD);
            }
        }
    }
}
