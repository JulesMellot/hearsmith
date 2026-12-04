//! Media packets: PCM in, A2DP media packets out.
//!
//! | Codec   | Packet                                                   |
//! |---------|----------------------------------------------------------|
//! | SBC     | RTP header + 1-byte frame count + SBC frames (A2DP §4.3.4) |
//! | aptX    | raw codewords, no RTP header                             |
//! | aptX HD | RTP header + raw codewords                               |
//! | LDAC    | RTP header + 1-byte frame count + LDAC frames            |

use crate::config::{CHANNELS, CodecConfig};
use hearsmith_codecs::{aptx, ldac, sbc};

pub const RTP_HEADER: usize = 12;
const RTP_PAYLOAD_TYPE: u8 = 96;
const SSRC: u32 = 1;
/// The SBC / LDAC frame count is 4 bits.
const MAX_FRAMES_PER_PACKET: usize = 15;
/// aptX packets: about 10 ms of audio, never more than the MTU.
const APTX_TARGET_SAMPLES: usize = 480;

enum Engine {
    Sbc(Box<sbc::Encoder>),
    AptX(Box<aptx::Encoder>),
    Ldac(ldac::Encoder),
}

enum Step {
    Wait,
    Framed,
    AptX { rtp: bool },
    Ldac(Vec<u8>, u8),
}

pub struct MediaEncoder {
    engine: Engine,
    mtu: usize,
    /// Interleaved PCM waiting for a full frame.
    pending: Vec<i16>,
    /// Encoded frames waiting for a full packet.
    frames: Vec<u8>,
    frame_count: usize,
    frame_samples: usize,
    sequence: u16,
    timestamp: u32,
}

#[derive(Debug)]
pub enum Error {
    Sbc(sbc::ConfigError),
    Ldac(ldac::Error),
    MtuTooSmall(usize),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sbc(e) => e.fmt(f),
            Self::Ldac(e) => e.fmt(f),
            Self::MtuTooSmall(m) => write!(f, "media MTU {m} is too small"),
        }
    }
}

impl std::error::Error for Error {}

impl MediaEncoder {
    /// `mtu`: MTU of the L2CAP media channel.
    pub fn new(codec: &CodecConfig, mtu: usize) -> Result<Self, Error> {
        let (engine, frame_samples) = match codec {
            CodecConfig::Sbc(cfg) => {
                if mtu < RTP_HEADER + 1 + cfg.frame_length() {
                    return Err(Error::MtuTooSmall(mtu));
                }
                (Engine::Sbc(Box::new(sbc::Encoder::new(*cfg).map_err(Error::Sbc)?)), cfg.frame_samples())
            }
            CodecConfig::AptX | CodecConfig::AptXHd => {
                let variant = if *codec == CodecConfig::AptX { aptx::Variant::AptX } else { aptx::Variant::AptXHd };
                if mtu < RTP_HEADER + 4 * variant.block_size() {
                    return Err(Error::MtuTooSmall(mtu));
                }
                (Engine::AptX(Box::new(aptx::Encoder::new(variant))), aptx::SAMPLES_PER_CODEWORD)
            }
            CodecConfig::Ldac(quality) => (
                Engine::Ldac(ldac::Encoder::new(crate::config::SAMPLE_RATE, *quality, mtu).map_err(Error::Ldac)?),
                ldac::SAMPLES_PER_CALL,
            ),
        };
        Ok(Self {
            engine,
            mtu,
            pending: Vec::new(),
            frames: Vec::new(),
            frame_count: 0,
            frame_samples,
            sequence: 0,
            timestamp: 0,
        })
    }

    /// Drop buffered audio (stream suspended / restarted).
    pub fn reset(&mut self) {
        self.pending.clear();
        self.frames.clear();
        self.frame_count = 0;
    }

    fn rtp_header(&mut self, out: &mut Vec<u8>) {
        out.extend_from_slice(&[0x80, RTP_PAYLOAD_TYPE]);
        out.extend_from_slice(&self.sequence.to_be_bytes());
        out.extend_from_slice(&self.timestamp.to_be_bytes());
        out.extend_from_slice(&SSRC.to_be_bytes());
        self.sequence = self.sequence.wrapping_add(1);
    }

    /// Feed interleaved 16-bit stereo PCM at 48 kHz; complete packets are
    /// appended to `packets`.
    pub fn push(&mut self, pcm: &[i16], packets: &mut Vec<Vec<u8>>) -> Result<(), Error> {
        self.pending.extend_from_slice(pcm);
        let chunk = self.frame_samples * CHANNELS;
        let mut consumed = 0;
        while self.pending.len() - consumed >= chunk {
            let input = &self.pending[consumed..consumed + chunk];
            consumed += chunk;
            let mtu = self.mtu;
            let step = match &mut self.engine {
                Engine::Sbc(enc) => {
                    let frame_len = enc.config().frame_length();
                    enc.encode_frame(input, &mut self.frames);
                    self.frame_count += 1;
                    let room = (mtu - RTP_HEADER - 1) / frame_len;
                    if self.frame_count >= room.min(MAX_FRAMES_PER_PACKET) { Step::Framed } else { Step::Wait }
                }
                Engine::AptX(enc) => {
                    enc.encode_s16(input, &mut self.frames);
                    self.frame_count += 1;
                    let hd = enc.variant() == aptx::Variant::AptXHd;
                    let room = (mtu - if hd { RTP_HEADER } else { 0 }) / enc.variant().block_size();
                    let target = APTX_TARGET_SAMPLES / aptx::SAMPLES_PER_CODEWORD;
                    if self.frame_count >= room.min(target) { Step::AptX { rtp: hd } } else { Step::Wait }
                }
                Engine::Ldac(enc) => {
                    let input: &[i16; 2 * ldac::SAMPLES_PER_CALL] = input.try_into().expect("chunk size");
                    match enc.encode(input).map_err(Error::Ldac)? {
                        Some(p) => Step::Ldac(p.data.to_vec(), p.frames),
                        None => Step::Wait,
                    }
                }
            };
            match step {
                Step::Wait => {}
                Step::Framed => self.flush_framed(packets),
                Step::AptX { rtp } => {
                    let mut packet = Vec::with_capacity(self.frames.len() + RTP_HEADER);
                    if rtp {
                        self.rtp_header(&mut packet);
                    }
                    packet.append(&mut self.frames);
                    packets.push(packet);
                    self.timestamp =
                        self.timestamp.wrapping_add((self.frame_count * aptx::SAMPLES_PER_CODEWORD) as u32);
                    self.frame_count = 0;
                }
                Step::Ldac(data, frames) => {
                    let mut packet = Vec::with_capacity(data.len() + RTP_HEADER + 1);
                    self.rtp_header(&mut packet);
                    packet.push(frames & 0x0F);
                    packet.extend_from_slice(&data);
                    packets.push(packet);
                    // LDAC frames: 128 samples at 44.1 / 48 kHz.
                    self.timestamp = self.timestamp.wrapping_add(u32::from(frames) * 128);
                }
            }
        }
        self.pending.drain(..consumed);
        Ok(())
    }

    fn flush_framed(&mut self, packets: &mut Vec<Vec<u8>>) {
        if self.frame_count == 0 {
            return;
        }
        let mut packet = Vec::with_capacity(self.frames.len() + RTP_HEADER + 1);
        self.rtp_header(&mut packet);
        packet.push(self.frame_count as u8 & 0x0F);
        packet.append(&mut self.frames);
        packets.push(packet);
        self.timestamp = self.timestamp.wrapping_add((self.frame_count * self.frame_samples) as u32);
        self.frame_count = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(samples: usize) -> Vec<i16> {
        (0..samples * 2).map(|i| (((i / 2) as f32 * 0.06).sin() * 10_000.0) as i16).collect()
    }

    #[test]
    fn sbc_packets_fill_the_mtu() {
        let cfg = sbc::Config::high_quality(sbc::Frequency::Hz48000, 53);
        let mut enc = MediaEncoder::new(&CodecConfig::Sbc(cfg), 895).unwrap();
        let mut packets = Vec::new();
        enc.push(&tone(48_000), &mut packets).unwrap();
        // (895 - 13) / 119 = 7 frames per packet.
        assert!(packets.iter().all(|p| p.len() == RTP_HEADER + 1 + 7 * 119));
        assert_eq!(packets[0][..2], [0x80, 96]);
        assert_eq!(packets[0][RTP_HEADER], 7);
        assert_eq!(packets[0][RTP_HEADER + 1], 0x9C);
        // Second packet: sequence 1, timestamp 7 * 128.
        assert_eq!(packets[1][2..4], [0, 1]);
        assert_eq!(u32::from_be_bytes(packets[1][4..8].try_into().unwrap()), 7 * 128);
    }

    #[test]
    fn aptx_has_no_rtp_header_but_hd_does() {
        let mut enc = MediaEncoder::new(&CodecConfig::AptX, 895).unwrap();
        let mut packets = Vec::new();
        enc.push(&tone(4800), &mut packets).unwrap();
        assert_eq!(packets.len(), 10);
        assert!(packets.iter().all(|p| p.len() == 480));

        let mut enc = MediaEncoder::new(&CodecConfig::AptXHd, 895).unwrap();
        let mut packets = Vec::new();
        enc.push(&tone(4800), &mut packets).unwrap();
        assert!(packets.iter().all(|p| p.len() == RTP_HEADER + 720 && p[0] == 0x80));
    }

    #[test]
    fn partial_input_is_kept_for_later() {
        let mut enc = MediaEncoder::new(&CodecConfig::AptX, 895).unwrap();
        let mut packets = Vec::new();
        let pcm = tone(481);
        enc.push(&pcm[..2 * 479], &mut packets).unwrap();
        assert!(packets.is_empty());
        enc.push(&pcm[2 * 479..], &mut packets).unwrap();
        assert_eq!(packets.len(), 1);
    }

    #[test]
    fn ldac_packets_carry_the_frame_count() {
        let mut enc = MediaEncoder::new(&CodecConfig::Ldac(ldac::Quality::Standard), 895).unwrap();
        let mut packets = Vec::new();
        enc.push(&tone(48_000), &mut packets).unwrap();
        assert!(!packets.is_empty());
        for p in &packets {
            assert!(p.len() <= 895);
            assert!((1..=15).contains(&(p[RTP_HEADER] & 0x0F)));
            assert_eq!(p[RTP_HEADER + 1], 0xAA);
        }
    }

    #[test]
    fn tiny_mtu_is_refused() {
        let cfg = sbc::Config::high_quality(sbc::Frequency::Hz48000, 53);
        assert!(matches!(MediaEncoder::new(&CodecConfig::Sbc(cfg), 100), Err(Error::MtuTooSmall(100))));
    }
}
