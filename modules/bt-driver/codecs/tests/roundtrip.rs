//! End-to-end checks: encode a test signal, decode it (libsbc for SBC, our
//! port of FFmpeg's decoder for aptX), and measure the signal-to-noise ratio.

use hearsmith_codecs::{aptx, sbc};

fn tone(len: usize, rate: f32, freqs: [f32; 2]) -> Vec<i16> {
    let mut pcm = Vec::with_capacity(len * 2);
    for i in 0..len {
        let t = i as f32 / rate;
        for f in freqs {
            pcm.push(((2.0 * std::f32::consts::PI * f * t).sin() * 16_000.0) as i16);
        }
    }
    pcm
}

/// Best SNR (dB) of `decoded` against `reference` over delays 0..max_delay
/// (codecs add a fixed latency), ignoring the start-up transient.
fn snr_db(reference: &[i16], decoded: &[i16], channels: usize, max_delay: usize) -> f64 {
    let skip = 1024;
    let mut best = f64::MIN;
    for delay in 0..max_delay {
        let (mut signal, mut noise) = (0f64, 0f64);
        let frames = (decoded.len() / channels).saturating_sub(delay).min(reference.len() / channels);
        for i in skip..frames {
            for c in 0..channels {
                let r = f64::from(reference[i * channels + c]);
                let d = f64::from(decoded[(i + delay) * channels + c]);
                signal += r * r;
                noise += (r - d) * (r - d);
            }
        }
        best = best.max(10.0 * (signal / noise.max(1e-9)).log10());
    }
    best
}

#[test]
fn sbc_decodes_with_libsbc() {
    if !hearsmith_sbc_reference::available() {
        eprintln!("libsbc not available here, skipped");
        return;
    }
    let configs = [
        sbc::Config::high_quality(sbc::Frequency::Hz44100, 53),
        sbc::Config::high_quality(sbc::Frequency::Hz48000, 51),
        sbc::Config {
            channel_mode: sbc::ChannelMode::Stereo,
            allocation: sbc::Allocation::Snr,
            ..sbc::Config::high_quality(sbc::Frequency::Hz48000, 64)
        },
        sbc::Config {
            channel_mode: sbc::ChannelMode::DualChannel,
            subbands: 4,
            blocks: 8,
            ..sbc::Config::high_quality(sbc::Frequency::Hz32000, 32)
        },
        sbc::Config {
            channel_mode: sbc::ChannelMode::Mono,
            blocks: 12,
            ..sbc::Config::high_quality(sbc::Frequency::Hz16000, 30)
        },
    ];
    for cfg in configs {
        let rate = cfg.frequency.hz() as f32;
        let channels = cfg.channels();
        let stereo = tone(cfg.frame_samples() * 200, rate, [440.0, 1_250.0]);
        let pcm: Vec<i16> = if channels == 1 { stereo.iter().step_by(2).copied().collect() } else { stereo };

        let mut enc = sbc::Encoder::new(cfg).unwrap();
        let mut stream = Vec::new();
        for frame in pcm.chunks_exact(cfg.frame_samples() * channels) {
            enc.encode_frame(frame, &mut stream);
        }
        assert_eq!(stream.len(), 200 * cfg.frame_length());

        let decoded = hearsmith_sbc_reference::decode(&stream);
        assert_eq!(decoded.len(), pcm.len());
        let snr = snr_db(&pcm, &decoded, channels, 200);
        eprintln!("SBC {cfg:?}: {snr:.1} dB");
        assert!(snr > 55.0, "{cfg:?}: SNR {snr:.1} dB");
    }
}

#[test]
fn aptx_roundtrip() {
    for (variant, min_snr) in [(aptx::Variant::AptX, 60.0), (aptx::Variant::AptXHd, 70.0)] {
        let pcm = tone(48_000, 48_000.0, [440.0, 3_000.0]);
        let mut enc = aptx::Encoder::new(variant);
        let mut stream = Vec::new();
        assert_eq!(enc.encode_s16(&pcm, &mut stream), 48_000);
        assert_eq!(stream.len(), 12_000 * variant.block_size());

        let mut dec = aptx::Decoder::new(variant);
        let mut decoded = Vec::with_capacity(pcm.len());
        let mut lost_sync = 0;
        for block in stream.chunks_exact(variant.block_size()) {
            let (samples, in_sync) = dec.decode_block(block);
            lost_sync += usize::from(!in_sync);
            for (l, r) in samples[0].iter().zip(&samples[1]) {
                decoded.push((l >> 8) as i16);
                decoded.push((r >> 8) as i16);
            }
        }
        assert_eq!(lost_sync, 0, "{variant:?}");
        let snr = snr_db(&pcm, &decoded, 2, 200);
        eprintln!("{variant:?}: {snr:.1} dB");
        assert!(snr > min_snr, "{variant:?}: SNR {snr:.1} dB");
    }
}

#[test]
fn ldac_produces_packets() {
    use hearsmith_codecs::ldac;
    let pcm = tone(48_000, 48_000.0, [440.0, 1_000.0]);
    let mut enc = ldac::Encoder::new(48_000, ldac::Quality::High, 1005).unwrap();
    let mut packets = 0;
    let mut frames = 0usize;
    for chunk in pcm.as_chunks::<{ 2 * ldac::SAMPLES_PER_CALL }>().0 {
        if let Some(packet) = enc.encode(chunk).unwrap() {
            assert!(packet.data.len() <= 1005 - 13);
            assert!(packet.frames > 0);
            // Every LDAC frame starts with the 0xAA sync byte.
            assert_eq!(packet.data[0], 0xAA);
            packets += 1;
            frames += usize::from(packet.frames);
        }
    }
    eprintln!("LDAC: {packets} packets, {frames} frames, {} kbps", enc.bitrate_kbps());
    assert!(packets > 0);
    // One LDAC frame holds 128 samples at 48 kHz: 375 frames per second.
    assert!((365..=380).contains(&frames), "{frames} frames");
    assert!(enc.bitrate_kbps() > 800);
}
