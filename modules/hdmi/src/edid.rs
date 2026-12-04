//! EDID parsing, limited to what Hearsmith needs: the display name and the
//! CEA-861 (CTA-861) Audio Data Block.
//!
//! References: VESA E-EDID 1.4, CTA-861-H §7.5.2 (Short Audio Descriptors).

use hearsmith_core::model::AudioCaps;

const HEADER: [u8; 8] = [0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00];
const BLOCK: usize = 128;
const CTA_EXTENSION_TAG: u8 = 0x02;
const AUDIO_DATA_BLOCK_TAG: u8 = 1;

/// CTA-861 Audio Format Codes (byte 1, bits 6..3 of a SAD).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioFormat {
    Lpcm,
    Ac3,
    Mpeg1,
    Mp3,
    Mpeg2,
    AacLc,
    Dts,
    Atrac,
    OneBitAudio,
    /// Dolby Digital Plus.
    Eac3,
    /// DTS-HD (High Resolution / Master Audio).
    DtsHd,
    /// MAT / MLP: Dolby TrueHD.
    Mat,
    Dst,
    WmaPro,
    /// Audio Format Code 15: the real format is in byte 3 (extension code).
    Extended(u8),
    Reserved,
}

impl AudioFormat {
    fn from_code(code: u8) -> Self {
        match code {
            1 => Self::Lpcm,
            2 => Self::Ac3,
            3 => Self::Mpeg1,
            4 => Self::Mp3,
            5 => Self::Mpeg2,
            6 => Self::AacLc,
            7 => Self::Dts,
            8 => Self::Atrac,
            9 => Self::OneBitAudio,
            10 => Self::Eac3,
            11 => Self::DtsHd,
            12 => Self::Mat,
            13 => Self::Dst,
            14 => Self::WmaPro,
            _ => Self::Reserved,
        }
    }

    /// Name for the "Details" section. These are format names, never translated.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Lpcm => "LPCM",
            Self::Ac3 => "Dolby Digital",
            Self::Mpeg1 => "MPEG-1",
            Self::Mp3 => "MP3",
            Self::Mpeg2 => "MPEG-2",
            Self::AacLc => "AAC LC",
            Self::Dts => "DTS",
            Self::Atrac => "ATRAC",
            Self::OneBitAudio => "One Bit Audio",
            Self::Eac3 => "Dolby Digital Plus",
            Self::DtsHd => "DTS-HD",
            Self::Mat => "Dolby TrueHD",
            Self::Dst => "DST",
            Self::WmaPro => "WMA Pro",
            Self::Extended(_) => "Extended",
            Self::Reserved => "Reserved",
        }
    }
}

/// One Short Audio Descriptor (3 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShortAudioDescriptor {
    pub format: AudioFormat,
    pub max_channels: u8,
    /// Bit field of sample rates: bit0 32 kHz … bit6 192 kHz.
    pub sample_rates: u8,
    /// Format-dependent third byte.
    pub byte3: u8,
}

impl ShortAudioDescriptor {
    fn parse(b: &[u8]) -> Self {
        let code = (b[0] >> 3) & 0x0F;
        let format = if code == 15 { AudioFormat::Extended(b[2] >> 3) } else { AudioFormat::from_code(code) };
        Self { format, max_channels: (b[0] & 0x07) + 1, sample_rates: b[1] & 0x7F, byte3: b[2] }
    }

    /// Sample rates in kHz, highest first.
    pub fn sample_rates_khz(&self) -> Vec<f64> {
        const RATES: [f64; 7] = [32.0, 44.1, 48.0, 88.2, 96.0, 176.4, 192.0];
        (0..7).rev().filter(|i| self.sample_rates & (1 << i) != 0).map(|i| RATES[i]).collect()
    }

    /// Dolby Digital Plus with Joint Object Coding = Dolby Atmos over DD+.
    /// Bit 0 of byte 3, per "Dolby Audio and Dolby Atmos over HDMI" v1.0.
    pub fn eac3_joc(&self) -> bool {
        self.format == AudioFormat::Eac3 && self.byte3 & 0x01 != 0
    }

    /// MAT with object audio (bit 0 of byte 3) = Dolby Atmos over TrueHD.
    pub fn mat_object_audio(&self) -> bool {
        self.format == AudioFormat::Mat && self.byte3 & 0x01 != 0
    }

    /// DTS-HD with DTS:X. Bit 1 of byte 3.
    ///
    /// **Not in the public CTA-861 text**: this bit is reverse-engineered
    /// (see edid-decode and `docs/research.md`). Treat it as a strong hint,
    /// not as a guarantee.
    pub fn dtsx_hint(&self) -> bool {
        self.format == AudioFormat::DtsHd && self.byte3 & 0x02 != 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edid {
    /// Three-letter PNP manufacturer id (`GSM` for LG, `SAM` for Samsung...).
    pub manufacturer: String,
    pub product_code: u16,
    /// Display name from the Monitor Name descriptor (`LG TV`).
    pub monitor_name: Option<String>,
    pub audio: Vec<ShortAudioDescriptor>,
    /// Basic audio support flag of the CTA extension (stereo LPCM).
    pub basic_audio: bool,
    /// Extension blocks whose checksum was wrong (they are still parsed).
    pub bad_checksums: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EdidError {
    TooShort,
    BadHeader,
}

impl std::fmt::Display for EdidError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooShort => f.write_str("EDID shorter than one block"),
            Self::BadHeader => f.write_str("EDID header is invalid"),
        }
    }
}

impl std::error::Error for EdidError {}

fn checksum_ok(block: &[u8]) -> bool {
    block.iter().fold(0u8, |acc, b| acc.wrapping_add(*b)) == 0
}

pub fn parse(data: &[u8]) -> Result<Edid, EdidError> {
    if data.len() < BLOCK {
        return Err(EdidError::TooShort);
    }
    if data[..8] != HEADER {
        return Err(EdidError::BadHeader);
    }
    let base = &data[..BLOCK];
    let mfg = u16::from_be_bytes([base[8], base[9]]);
    let letter = |shift: u16| (((mfg >> shift) & 0x1F) as u8 + b'A' - 1) as char;
    let manufacturer: String = [letter(10), letter(5), letter(0)].iter().collect();
    let product_code = u16::from_le_bytes([base[10], base[11]]);

    // Four 18-byte descriptors at 54, 72, 90, 108. Monitor name tag = 0xFC.
    let monitor_name = (0..4).find_map(|i| {
        let d = &base[54 + i * 18..54 + (i + 1) * 18];
        (d[0] == 0 && d[1] == 0 && d[3] == 0xFC).then(|| {
            let raw = &d[5..18];
            let end = raw.iter().position(|&c| c == 0x0A).unwrap_or(raw.len());
            String::from_utf8_lossy(&raw[..end]).trim().to_owned()
        })
    });

    let mut edid = Edid {
        manufacturer,
        product_code,
        monitor_name: monitor_name.filter(|n| !n.is_empty()),
        audio: Vec::new(),
        basic_audio: false,
        bad_checksums: 0,
    };

    // The declared extension count is not trusted: blocks are read as long
    // as there are bytes (Windows sometimes stores more than declared).
    for block in data[BLOCK..].as_chunks::<BLOCK>().0 {
        if !checksum_ok(block) {
            edid.bad_checksums += 1;
        }
        if block[0] == CTA_EXTENSION_TAG {
            parse_cta(block, &mut edid);
        }
    }
    Ok(edid)
}

fn parse_cta(block: &[u8], edid: &mut Edid) {
    let revision = block[1];
    let dtd_offset = block[2] as usize;
    if revision >= 2 {
        edid.basic_audio |= block[3] & 0x40 != 0;
    }
    if revision < 3 || dtd_offset < 4 {
        return; // No data block collection before revision 3.
    }
    let end = dtd_offset.min(BLOCK - 1);
    let mut i = 4;
    while i < end {
        let tag = block[i] >> 5;
        let len = (block[i] & 0x1F) as usize;
        let body_end = (i + 1 + len).min(end);
        if tag == AUDIO_DATA_BLOCK_TAG {
            for sad in block[i + 1..body_end].as_chunks::<3>().0 {
                let sad = ShortAudioDescriptor::parse(sad);
                if sad.format != AudioFormat::Reserved {
                    edid.audio.push(sad);
                }
            }
        }
        i += 1 + len;
    }
}

impl Edid {
    /// Summarises the descriptors into the capabilities the rules care about.
    pub fn caps(&self) -> AudioCaps {
        let mut caps = AudioCaps { max_pcm_channels: if self.basic_audio { 2 } else { 0 }, ..Default::default() };
        for sad in &self.audio {
            match sad.format {
                AudioFormat::Lpcm => caps.max_pcm_channels = caps.max_pcm_channels.max(sad.max_channels),
                AudioFormat::Ac3 => caps.ac3 = true,
                AudioFormat::Eac3 => {
                    caps.eac3 = true;
                    caps.atmos |= sad.eac3_joc();
                }
                AudioFormat::Mat => {
                    caps.truehd = true;
                    caps.atmos |= sad.mat_object_audio();
                }
                AudioFormat::Dts => caps.dts = true,
                AudioFormat::DtsHd => {
                    caps.dts_hd = true;
                    caps.dtsx |= sad.dtsx_hint();
                }
                _ => {}
            }
        }
        caps
    }

    /// Format names for the "Details" section, without duplicates.
    pub fn format_names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        let mut push = |n: &str| {
            if !names.iter().any(|x| x == n) {
                names.push(n.to_owned());
            }
        };
        for sad in &self.audio {
            push(sad.format.name());
            if sad.eac3_joc() || sad.mat_object_audio() {
                push("Dolby Atmos");
            }
            if sad.dtsx_hint() {
                push("DTS:X");
            }
        }
        names
    }
}
