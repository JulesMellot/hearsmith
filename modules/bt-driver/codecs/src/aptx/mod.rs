// SPDX-License-Identifier: LGPL-2.1-or-later
//
// aptX and aptX HD encoder (and a decoder, used to test the encoder).
//
// Rust port of FFmpeg's libavcodec/aptx.c, aptxenc.c and aptxdec.c
// (Copyright (C) 2017 Aurelien Jacobs <aurel@gnuage.org>), which are
// distributed under the GNU Lesser General Public License 2.1 or later.
// This file keeps that license; see LICENSE-LGPL-2.1 in this crate.
//
// The arithmetic follows the C code exactly (same rounding, same clipping),
// so the bitstream is identical to FFmpeg's. Where the C code relies on
// unsigned wrap-around, the port uses explicit wrapping operations.

mod tables;

use tables::*;

const NB_SUBBANDS: usize = 4;
const FILTER_TAPS: usize = 16;

/// Stereo PCM samples consumed by one codeword.
pub const SAMPLES_PER_CODEWORD: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    /// aptX: 16-bit codeword per channel, 4:1 compression.
    AptX,
    /// aptX HD: 24-bit codeword per channel.
    AptXHd,
}

impl Variant {
    /// Encoded bytes for four stereo samples.
    pub fn block_size(self) -> usize {
        match self {
            Self::AptX => 4,
            Self::AptXHd => 6,
        }
    }

    fn hd(self) -> bool {
        self == Self::AptXHd
    }
}

struct Tables {
    quantize_intervals: &'static [i32],
    invert_quantize_dither_factors: &'static [i32],
    quantize_dither_factors: &'static [i32],
    quantize_factor_select_offset: &'static [i16],
    factor_max: i32,
    prediction_order: usize,
}

static QUANT_TABLES: [[Tables; NB_SUBBANDS]; 2] = [
    [
        Tables {
            quantize_intervals: &QUANTIZE_INTERVALS_LF,
            invert_quantize_dither_factors: &INVERT_QUANTIZE_DITHER_FACTORS_LF,
            quantize_dither_factors: &QUANTIZE_DITHER_FACTORS_LF,
            quantize_factor_select_offset: &QUANTIZE_FACTOR_SELECT_OFFSET_LF,
            factor_max: 0x11FF,
            prediction_order: 24,
        },
        Tables {
            quantize_intervals: &QUANTIZE_INTERVALS_MLF,
            invert_quantize_dither_factors: &INVERT_QUANTIZE_DITHER_FACTORS_MLF,
            quantize_dither_factors: &QUANTIZE_DITHER_FACTORS_MLF,
            quantize_factor_select_offset: &QUANTIZE_FACTOR_SELECT_OFFSET_MLF,
            factor_max: 0x14FF,
            prediction_order: 12,
        },
        Tables {
            quantize_intervals: &QUANTIZE_INTERVALS_MHF,
            invert_quantize_dither_factors: &INVERT_QUANTIZE_DITHER_FACTORS_MHF,
            quantize_dither_factors: &QUANTIZE_DITHER_FACTORS_MHF,
            quantize_factor_select_offset: &QUANTIZE_FACTOR_SELECT_OFFSET_MHF,
            factor_max: 0x16FF,
            prediction_order: 6,
        },
        Tables {
            quantize_intervals: &QUANTIZE_INTERVALS_HF,
            invert_quantize_dither_factors: &INVERT_QUANTIZE_DITHER_FACTORS_HF,
            quantize_dither_factors: &QUANTIZE_DITHER_FACTORS_HF,
            quantize_factor_select_offset: &QUANTIZE_FACTOR_SELECT_OFFSET_HF,
            factor_max: 0x15FF,
            prediction_order: 12,
        },
    ],
    [
        Tables {
            quantize_intervals: &HD_QUANTIZE_INTERVALS_LF,
            invert_quantize_dither_factors: &HD_INVERT_QUANTIZE_DITHER_FACTORS_LF,
            quantize_dither_factors: &HD_QUANTIZE_DITHER_FACTORS_LF,
            quantize_factor_select_offset: &HD_QUANTIZE_FACTOR_SELECT_OFFSET_LF,
            factor_max: 0x11FF,
            prediction_order: 24,
        },
        Tables {
            quantize_intervals: &HD_QUANTIZE_INTERVALS_MLF,
            invert_quantize_dither_factors: &HD_INVERT_QUANTIZE_DITHER_FACTORS_MLF,
            quantize_dither_factors: &HD_QUANTIZE_DITHER_FACTORS_MLF,
            quantize_factor_select_offset: &HD_QUANTIZE_FACTOR_SELECT_OFFSET_MLF,
            factor_max: 0x14FF,
            prediction_order: 12,
        },
        Tables {
            quantize_intervals: &HD_QUANTIZE_INTERVALS_MHF,
            invert_quantize_dither_factors: &HD_INVERT_QUANTIZE_DITHER_FACTORS_MHF,
            quantize_dither_factors: &HD_QUANTIZE_DITHER_FACTORS_MHF,
            quantize_factor_select_offset: &HD_QUANTIZE_FACTOR_SELECT_OFFSET_MHF,
            factor_max: 0x16FF,
            prediction_order: 6,
        },
        Tables {
            quantize_intervals: &HD_QUANTIZE_INTERVALS_HF,
            invert_quantize_dither_factors: &HD_INVERT_QUANTIZE_DITHER_FACTORS_HF,
            quantize_dither_factors: &HD_QUANTIZE_DITHER_FACTORS_HF,
            quantize_factor_select_offset: &HD_QUANTIZE_FACTOR_SELECT_OFFSET_HF,
            factor_max: 0x15FF,
            prediction_order: 12,
        },
    ],
];

// ---------------------------------------------------------------- helpers

/// Rounded right shift (ties to even on the dropped bit, like FFmpeg).
fn rshift32(value: i32, shift: u32) -> i32 {
    let rounding = 1i32 << (shift - 1);
    let mask = (1i32 << (shift + 1)) - 1;
    (value.wrapping_add(rounding) >> shift) - i32::from((value & mask) == rounding)
}

fn rshift64(value: i64, shift: u32) -> i64 {
    let rounding = 1i64 << (shift - 1);
    let mask = (1i64 << (shift + 1)) - 1;
    (value.wrapping_add(rounding) >> shift) - i64::from((value & mask) == rounding)
}

/// Clip a signed value to `p + 1` bits.
fn clip_intp2(a: i64, p: u32) -> i32 {
    a.clamp(-(1i64 << p), (1i64 << p) - 1) as i32
}

fn rshift32_clip24(value: i32, shift: u32) -> i32 {
    clip_intp2(i64::from(rshift32(value, shift)), 23)
}

fn rshift64_clip24(value: i64, shift: u32) -> i32 {
    clip_intp2(rshift64(value, shift), 23)
}

fn mul64(a: i32, b: i32) -> i64 {
    i64::from(a) * i64::from(b)
}

fn mulh(a: i32, b: i32) -> i32 {
    (mul64(a, b) >> 32) as i32
}

fn diff_sign(x: i32, y: i32) -> i32 {
    i32::from(x > y) - i32::from(x < y)
}

fn sign_extend(value: u32, bits: u32) -> i32 {
    let shift = 32 - bits;
    ((value << shift) as i32) >> shift
}

// ---------------------------------------------------------------- state

#[derive(Clone, Copy, Default)]
struct FilterSignal {
    pos: usize,
    buffer: [i32; 2 * FILTER_TAPS],
}

impl FilterSignal {
    fn push(&mut self, sample: i32) {
        self.buffer[self.pos] = sample;
        self.buffer[self.pos + FILTER_TAPS] = sample;
        self.pos = (self.pos + 1) & (FILTER_TAPS - 1);
    }

    /// Convolution with the coefficients, reduced to 24 bits.
    fn convolution(&self, coeffs: &[i32; FILTER_TAPS], shift: u32) -> i32 {
        let sig = &self.buffer[self.pos..self.pos + FILTER_TAPS];
        let e: i64 = sig.iter().zip(coeffs).map(|(s, c)| mul64(*s, *c)).sum();
        rshift64_clip24(e, shift)
    }
}

#[derive(Clone, Copy, Default)]
struct Qmf {
    outer: [FilterSignal; 2],
    inner: [[FilterSignal; 2]; 2],
}

#[derive(Clone, Copy, Default)]
struct Quantize {
    quantized_sample: i32,
    quantized_sample_parity_change: i32,
    error: i32,
}

#[derive(Clone, Copy, Default)]
struct InvertQuantize {
    quantization_factor: i32,
    factor_select: i32,
    reconstructed_difference: i32,
}

#[derive(Clone, Copy)]
struct Prediction {
    prev_sign: [i32; 2],
    s_weight: [i32; 2],
    d_weight: [i32; 24],
    pos: usize,
    reconstructed_differences: [i32; 48],
    previous_reconstructed_sample: i32,
    predicted_difference: i32,
    predicted_sample: i32,
}

impl Default for Prediction {
    fn default() -> Self {
        Self {
            prev_sign: [1, 1],
            s_weight: [0; 2],
            d_weight: [0; 24],
            pos: 0,
            reconstructed_differences: [0; 48],
            previous_reconstructed_sample: 0,
            predicted_difference: 0,
            predicted_sample: 0,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Channel {
    codeword_history: i32,
    dither_parity: i32,
    dither: [i32; NB_SUBBANDS],
    qmf: Qmf,
    quantize: [Quantize; NB_SUBBANDS],
    invert_quantize: [InvertQuantize; NB_SUBBANDS],
    prediction: [Prediction; NB_SUBBANDS],
}

impl Channel {
    fn update_codeword_history(&mut self) {
        let cw = (self.quantize[0].quantized_sample & 3)
            + ((self.quantize[1].quantized_sample & 2) << 1)
            + ((self.quantize[2].quantized_sample & 1) << 3);
        self.codeword_history = (cw << 8).wrapping_add(((self.codeword_history as u32) << 4) as i32);
    }

    fn generate_dither(&mut self) {
        self.update_codeword_history();
        let m = 5_184_443i64 * i64::from(self.codeword_history >> 7);
        let d = ((m * 4) + (m >> 22)) as i32;
        for (subband, dither) in self.dither.iter_mut().enumerate() {
            *dither = ((d as u32) << (23 - 5 * subband)) as i32;
        }
        self.dither_parity = (d >> 25) & 1;
    }

    fn quantized_parity(&self) -> i32 {
        self.quantize.iter().fold(self.dither_parity, |p, q| p ^ q.quantized_sample) & 1
    }

    fn invert_quantize_and_prediction(&mut self, hd: bool) {
        let parts = self.invert_quantize.iter_mut().zip(&mut self.prediction).zip(&self.quantize).zip(&self.dither);
        for ((((iq, prediction), q), dither), tables) in parts.zip(&QUANT_TABLES[usize::from(hd)]) {
            process_subband(iq, prediction, q.quantized_sample, *dither, tables);
        }
    }
}

fn invert_quantization(iq: &mut InvertQuantize, quantized_sample: i32, dither: i32, tables: &Tables) {
    let idx = ((quantized_sample ^ -i32::from(quantized_sample < 0)) + 1) as usize;
    let mut qr = tables.quantize_intervals[idx] / 2;
    if quantized_sample < 0 {
        qr = -qr;
    }
    qr = rshift64_clip24((i64::from(qr) << 32) + mul64(dither, tables.invert_quantize_dither_factors[idx]), 32);
    iq.reconstructed_difference = (mul64(iq.quantization_factor, qr) >> 19) as i32;

    let factor_select = 32620 * iq.factor_select;
    let factor_select = rshift32(factor_select + i32::from(tables.quantize_factor_select_offset[idx]) * (1 << 15), 15);
    iq.factor_select = factor_select.clamp(0, tables.factor_max);

    let idx = ((iq.factor_select & 0xFF) >> 3) as usize;
    let shift = (tables.factor_max - iq.factor_select) >> 8;
    iq.quantization_factor = (i32::from(QUANTIZATION_FACTORS[idx]) << 11) >> shift;
}

/// Store the new difference in the circular history; returns the index of
/// the newest entry (`rd2[p]` in the C code).
fn reconstructed_differences_update(p: &mut Prediction, reconstructed_difference: i32, order: usize) -> usize {
    let pos = p.pos;
    p.reconstructed_differences[pos] = p.reconstructed_differences[order + pos];
    p.pos = (pos + 1) % order;
    p.reconstructed_differences[order + p.pos] = reconstructed_difference;
    order + p.pos
}

fn prediction_filtering(p: &mut Prediction, reconstructed_difference: i32, order: usize) {
    let reconstructed_sample = clip_intp2(i64::from(reconstructed_difference) + i64::from(p.predicted_sample), 23);
    let predictor = clip_intp2(
        (mul64(p.s_weight[0], p.previous_reconstructed_sample) + mul64(p.s_weight[1], reconstructed_sample)) >> 22,
        23,
    );
    p.previous_reconstructed_sample = reconstructed_sample;

    let newest = reconstructed_differences_update(p, reconstructed_difference, order);
    let srd0 = diff_sign(reconstructed_difference, 0) * (1 << 23);
    let mut predicted_difference = 0i64;
    for i in 0..order {
        let srd = (p.reconstructed_differences[newest - i - 1] >> 31) | 1;
        p.d_weight[i] -= rshift32(p.d_weight[i] - srd * srd0, 8);
        predicted_difference += mul64(p.reconstructed_differences[newest - i], p.d_weight[i]);
    }

    p.predicted_difference = clip_intp2(predicted_difference >> 22, 23);
    p.predicted_sample = clip_intp2(i64::from(predictor) + i64::from(p.predicted_difference), 23);
}

fn process_subband(iq: &mut InvertQuantize, p: &mut Prediction, quantized_sample: i32, dither: i32, tables: &Tables) {
    invert_quantization(iq, quantized_sample, dither, tables);

    let sign = diff_sign(iq.reconstructed_difference, -p.predicted_difference);
    let same_sign = [sign * p.prev_sign[0], sign * p.prev_sign[1]];
    p.prev_sign[0] = p.prev_sign[1];
    p.prev_sign[1] = sign | 1;

    let range = 0x10_0000;
    let sw1 = rshift32(-same_sign[1] * p.s_weight[1], 1);
    let sw1 = (sw1.clamp(-range, range) & !0xF) * 16;

    let range = 0x30_0000;
    let weight0 = 254 * p.s_weight[0] + 0x80_0000 * same_sign[0] + sw1;
    p.s_weight[0] = rshift32(weight0, 8).clamp(-range, range);

    let range = 0x3C_0000 - p.s_weight[0];
    let weight1 = 255 * p.s_weight[1] + 0xC0_0000 * same_sign[1];
    p.s_weight[1] = rshift32(weight1, 8).clamp(-range, range);

    prediction_filtering(p, iq.reconstructed_difference, tables.prediction_order);
}

/// For each sample, the parity of all subbands of both channels must be 0,
/// except once every 8 samples where it is forced to 1 (sync).
fn check_parity(channels: &[Channel; 2], idx: &mut i32) -> bool {
    let parity = channels[0].quantized_parity() ^ channels[1].quantized_parity();
    let eighth = i32::from(*idx == 7);
    *idx = (*idx + 1) & 7;
    (parity ^ eighth) != 0
}

// ---------------------------------------------------------------- encoder

fn qmf_polyphase_analysis(
    signal: &mut [FilterSignal; 2],
    coeffs: &[[i32; FILTER_TAPS]; 2],
    shift: u32,
    samples: [i32; 2],
) -> (i32, i32) {
    let mut subbands = [0i32; 2];
    for i in 0..2 {
        signal[i].push(samples[1 - i]);
        subbands[i] = signal[i].convolution(&coeffs[i], shift);
    }
    let low = clip_intp2(i64::from(subbands[0]) + i64::from(subbands[1]), 23);
    let high = clip_intp2(i64::from(subbands[0]) - i64::from(subbands[1]), 23);
    (low, high)
}

fn qmf_tree_analysis(qmf: &mut Qmf, samples: [i32; 4]) -> [i32; 4] {
    let mut intermediate = [0i32; 4];
    for i in 0..2 {
        let (low, high) =
            qmf_polyphase_analysis(&mut qmf.outer, &QMF_OUTER_COEFFS, 23, [samples[2 * i], samples[2 * i + 1]]);
        intermediate[i] = low;
        intermediate[2 + i] = high;
    }
    let mut subbands = [0i32; 4];
    for i in 0..2 {
        let (low, high) = qmf_polyphase_analysis(
            &mut qmf.inner[i],
            &QMF_INNER_COEFFS,
            23,
            [intermediate[2 * i], intermediate[2 * i + 1]],
        );
        subbands[2 * i] = low;
        subbands[2 * i + 1] = high;
    }
    subbands
}

fn bin_search(value: i32, factor: i32, intervals: &[i32]) -> usize {
    let mut idx = 0usize;
    let mut i = intervals.len() >> 1;
    while i > 0 {
        if mul64(factor, intervals[idx + i]) <= (i64::from(value) << 24) {
            idx += i;
        }
        i >>= 1;
    }
    idx
}

fn quantize_difference(q: &mut Quantize, sample_difference: i32, dither: i32, quantization_factor: i32, t: &Tables) {
    let abs = sample_difference.abs().min((1 << 23) - 1);
    let index = bin_search(abs >> 4, quantization_factor, t.quantize_intervals);

    let d = rshift32_clip24(mulh(dither, dither), 7) - (1 << 23);
    let d = rshift64(mul64(d, t.quantize_dither_factors[index]), 23) as i32;

    let intervals = &t.quantize_intervals[index..];
    let mean = (intervals[1] + intervals[0]) / 2;
    let interval = (intervals[1] - intervals[0]) * (-i32::from(sample_difference < 0) | 1);

    let dithered =
        rshift64_clip24(mul64(dither, interval) + (i64::from(clip_intp2(i64::from(mean + d), 23)) << 32), 32);
    let error = (i64::from(abs) << 20) - mul64(dithered, quantization_factor);
    q.error = rshift64(error, 23).abs() as i32;

    // `index` < 512, so the conversions are lossless; the result may be -1.
    let mut quantized = index as i32;
    let mut parity_change = quantized;
    if error < 0 {
        quantized -= 1;
    } else {
        parity_change -= 1;
    }

    let inv = -i32::from(sample_difference < 0);
    q.quantized_sample = quantized ^ inv;
    q.quantized_sample_parity_change = parity_change ^ inv;
}

fn encode_channel(channel: &mut Channel, samples: [i32; 4], hd: bool) {
    let subband_samples = qmf_tree_analysis(&mut channel.qmf, samples);
    channel.generate_dither();
    for subband in 0..NB_SUBBANDS {
        let diff = clip_intp2(
            i64::from(subband_samples[subband]) - i64::from(channel.prediction[subband].predicted_sample),
            23,
        );
        let factor = channel.invert_quantize[subband].quantization_factor;
        quantize_difference(
            &mut channel.quantize[subband],
            diff,
            channel.dither[subband],
            factor,
            &QUANT_TABLES[usize::from(hd)][subband],
        );
    }
}

fn insert_sync(channels: &mut [Channel; 2], idx: &mut i32) {
    if !check_parity(channels, idx) {
        return;
    }
    const MAP: [usize; 4] = [1, 2, 0, 3];
    let mut min = (1usize, MAP[0]);
    for c in (0..2).rev() {
        for &subband in &MAP {
            if channels[c].quantize[subband].error < channels[min.0].quantize[min.1].error {
                min = (c, subband);
            }
        }
    }
    // Force the parity by moving the subband with the smallest quantisation
    // error to its other candidate value.
    let q = &mut channels[min.0].quantize[min.1];
    q.quantized_sample = q.quantized_sample_parity_change;
}

fn pack_codeword(channel: &Channel) -> u16 {
    let q = &channel.quantize;
    let parity = channel.quantized_parity();
    ((((q[3].quantized_sample & 0x06) | parity) << 13)
        | ((q[2].quantized_sample & 0x03) << 11)
        | ((q[1].quantized_sample & 0x0F) << 7)
        | (q[0].quantized_sample & 0x7F)) as u16
}

fn pack_codeword_hd(channel: &Channel) -> u32 {
    let q = &channel.quantize;
    let parity = channel.quantized_parity();
    ((((q[3].quantized_sample & 0x01E) | parity) << 19)
        | ((q[2].quantized_sample & 0x00F) << 15)
        | ((q[1].quantized_sample & 0x03F) << 9)
        | (q[0].quantized_sample & 0x1FF)) as u32
}

/// aptX / aptX HD encoder, stereo only.
pub struct Encoder {
    variant: Variant,
    sync_idx: i32,
    channels: [Channel; 2],
}

impl Encoder {
    pub fn new(variant: Variant) -> Self {
        Self { variant, sync_idx: 0, channels: [Channel::default(); 2] }
    }

    pub fn variant(&self) -> Variant {
        self.variant
    }

    /// Encode four stereo samples (24-bit values, sign-extended in `i32`)
    /// and append the codewords (left then right, big-endian) to `out`.
    pub fn encode_block(&mut self, samples: [[i32; 4]; 2], out: &mut Vec<u8>) {
        let hd = self.variant.hd();
        for (channel, samples) in self.channels.iter_mut().zip(samples) {
            encode_channel(channel, samples, hd);
        }
        insert_sync(&mut self.channels, &mut self.sync_idx);
        for channel in &mut self.channels {
            channel.invert_quantize_and_prediction(hd);
            if hd {
                out.extend_from_slice(&pack_codeword_hd(channel).to_be_bytes()[1..]);
            } else {
                out.extend_from_slice(&pack_codeword(channel).to_be_bytes());
            }
        }
    }

    /// Encode interleaved 16-bit stereo PCM. `pcm.len()` must be a multiple
    /// of 8 (four stereo samples); a shorter tail is ignored and the number
    /// of samples consumed (per channel) is returned.
    pub fn encode_s16(&mut self, pcm: &[i16], out: &mut Vec<u8>) -> usize {
        let blocks = pcm.len() / (2 * SAMPLES_PER_CODEWORD);
        for block in pcm.as_chunks::<{ 2 * SAMPLES_PER_CODEWORD }>().0 {
            let mut samples = [[0i32; 4]; 2];
            for (i, frame) in block.as_chunks::<2>().0.iter().enumerate() {
                samples[0][i] = i32::from(frame[0]) << 8;
                samples[1][i] = i32::from(frame[1]) << 8;
            }
            self.encode_block(samples, out);
        }
        blocks * SAMPLES_PER_CODEWORD
    }
}

// ---------------------------------------------------------------- decoder

fn qmf_polyphase_synthesis(
    signal: &mut [FilterSignal; 2],
    coeffs: &[[i32; FILTER_TAPS]; 2],
    shift: u32,
    low: i32,
    high: i32,
) -> [i32; 2] {
    let subbands = [low.wrapping_add(high), low.wrapping_sub(high)];
    let mut samples = [0i32; 2];
    for i in 0..2 {
        signal[i].push(subbands[1 - i]);
        samples[i] = signal[i].convolution(&coeffs[i], shift);
    }
    samples
}

fn qmf_tree_synthesis(qmf: &mut Qmf, subbands: [i32; 4]) -> [i32; 4] {
    let mut intermediate = [0i32; 4];
    for i in 0..2 {
        let s = qmf_polyphase_synthesis(&mut qmf.inner[i], &QMF_INNER_COEFFS, 22, subbands[2 * i], subbands[2 * i + 1]);
        intermediate[2 * i..2 * i + 2].copy_from_slice(&s);
    }
    let mut samples = [0i32; 4];
    for i in 0..2 {
        let s = qmf_polyphase_synthesis(&mut qmf.outer, &QMF_OUTER_COEFFS, 21, intermediate[i], intermediate[2 + i]);
        samples[2 * i..2 * i + 2].copy_from_slice(&s);
    }
    samples
}

/// aptX / aptX HD decoder. Hearsmith only sends audio; the decoder exists
/// so the encoder can be tested end to end.
pub struct Decoder {
    variant: Variant,
    sync_idx: i32,
    channels: [Channel; 2],
}

impl Decoder {
    pub fn new(variant: Variant) -> Self {
        Self { variant, sync_idx: 0, channels: [Channel::default(); 2] }
    }

    /// Decode one block (4 or 6 bytes) into four stereo 24-bit samples.
    /// The flag is `false` when the sync parity did not match.
    pub fn decode_block(&mut self, input: &[u8]) -> ([[i32; 4]; 2], bool) {
        let hd = self.variant.hd();
        for (c, channel) in self.channels.iter_mut().enumerate() {
            channel.generate_dither();
            let q = &mut channel.quantize;
            if hd {
                let b = &input[3 * c..3 * c + 3];
                let codeword = u32::from_be_bytes([0, b[0], b[1], b[2]]);
                q[0].quantized_sample = sign_extend(codeword, 9);
                q[1].quantized_sample = sign_extend(codeword >> 9, 6);
                q[2].quantized_sample = sign_extend(codeword >> 15, 4);
                q[3].quantized_sample = sign_extend(codeword >> 19, 5);
            } else {
                let codeword = u32::from(u16::from_be_bytes([input[2 * c], input[2 * c + 1]]));
                q[0].quantized_sample = sign_extend(codeword, 7);
                q[1].quantized_sample = sign_extend(codeword >> 7, 4);
                q[2].quantized_sample = sign_extend(codeword >> 11, 2);
                q[3].quantized_sample = sign_extend(codeword >> 13, 3);
            }
            let parity = channel.quantized_parity();
            channel.quantize[3].quantized_sample = (channel.quantize[3].quantized_sample & !1) | parity;
            channel.invert_quantize_and_prediction(hd);
        }

        let sync_error = check_parity(&self.channels, &mut self.sync_idx);

        let mut out = [[0i32; 4]; 2];
        for (channel, out) in self.channels.iter_mut().zip(out.iter_mut()) {
            let subbands: [i32; 4] = std::array::from_fn(|s| channel.prediction[s].previous_reconstructed_sample);
            *out = qmf_tree_synthesis(&mut channel.qmf, subbands);
        }
        (out, !sync_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_matches_ffmpeg() {
        // Ties go to even, like FFmpeg's rshift macros.
        assert_eq!(rshift32(3, 1), 2);
        assert_eq!(rshift32(1, 1), 0);
        assert_eq!(rshift32(5, 1), 2);
        assert_eq!(rshift32(-3, 1), -2);
        assert_eq!(rshift64(0x1_8000_0000, 32), 2);
        assert_eq!(clip_intp2(1 << 24, 23), (1 << 23) - 1);
        assert_eq!(clip_intp2(-(1 << 24), 23), -(1 << 23));
        assert_eq!(sign_extend(0x7F, 7), -1);
        assert_eq!(sign_extend(0x3F, 7), 63);
    }

    #[test]
    fn silence_stays_in_sync() {
        for variant in [Variant::AptX, Variant::AptXHd] {
            let mut enc = Encoder::new(variant);
            let mut dec = Decoder::new(variant);
            let mut out = Vec::new();
            enc.encode_s16(&[0i16; 8 * 64], &mut out);
            assert_eq!(out.len(), 64 * variant.block_size());
            for block in out.chunks_exact(variant.block_size()) {
                let (_, in_sync) = dec.decode_block(block);
                assert!(in_sync);
            }
        }
    }
}
