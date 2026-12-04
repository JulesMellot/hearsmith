//! AVDTP signalling: packet header and service capabilities.

use crate::codecs::MediaCodec;

/// AVDTP signal identifiers (AVDTP 1.3, §8.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Signal {
    Discover = 0x01,
    GetCapabilities = 0x02,
    SetConfiguration = 0x03,
    GetConfiguration = 0x04,
    Reconfigure = 0x05,
    Open = 0x06,
    Start = 0x07,
    Close = 0x08,
    Suspend = 0x09,
    Abort = 0x0A,
    SecurityControl = 0x0B,
    GetAllCapabilities = 0x0C,
    DelayReport = 0x0D,
}

impl Signal {
    pub fn from_u8(v: u8) -> Option<Self> {
        use Signal::*;
        Some(match v & 0x3F {
            0x01 => Discover,
            0x02 => GetCapabilities,
            0x03 => SetConfiguration,
            0x04 => GetConfiguration,
            0x05 => Reconfigure,
            0x06 => Open,
            0x07 => Start,
            0x08 => Close,
            0x09 => Suspend,
            0x0A => Abort,
            0x0B => SecurityControl,
            0x0C => GetAllCapabilities,
            0x0D => DelayReport,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageType {
    Command,
    GeneralReject,
    ResponseAccept,
    ResponseReject,
}

/// Header of a single (non-fragmented) AVDTP signalling packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub transaction: u8,
    pub message_type: MessageType,
    pub signal: Signal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    Truncated,
    Fragmented,
    UnknownSignal(u8),
}

impl Header {
    /// Parses a single-packet header and returns it with the payload.
    pub fn parse(packet: &[u8]) -> Result<(Self, &[u8]), ParseError> {
        let [b0, b1, payload @ ..] = packet else { return Err(ParseError::Truncated) };
        if (b0 >> 2) & 0x03 != 0 {
            return Err(ParseError::Fragmented);
        }
        let message_type = match b0 & 0x03 {
            0 => MessageType::Command,
            1 => MessageType::GeneralReject,
            2 => MessageType::ResponseAccept,
            _ => MessageType::ResponseReject,
        };
        let signal = Signal::from_u8(*b1).ok_or(ParseError::UnknownSignal(*b1))?;
        Ok((Self { transaction: b0 >> 4, message_type, signal }, payload))
    }

    pub fn encode(&self) -> [u8; 2] {
        let mt = match self.message_type {
            MessageType::Command => 0,
            MessageType::GeneralReject => 1,
            MessageType::ResponseAccept => 2,
            MessageType::ResponseReject => 3,
        };
        [(self.transaction & 0x0F) << 4 | mt, self.signal as u8]
    }
}

/// Builds a `GET_ALL_CAPABILITIES` command for a remote stream endpoint.
pub fn get_all_capabilities(transaction: u8, acp_seid: u8) -> [u8; 3] {
    let h = Header { transaction, message_type: MessageType::Command, signal: Signal::GetAllCapabilities }.encode();
    [h[0], h[1], (acp_seid & 0x3F) << 2]
}

/// One endpoint returned by `DISCOVER`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamEndpoint {
    pub seid: u8,
    pub in_use: bool,
    /// 0 = audio.
    pub media_type: u8,
    /// `true` for a sink (headset side).
    pub is_sink: bool,
}

pub fn parse_discover(payload: &[u8]) -> Vec<StreamEndpoint> {
    payload
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| StreamEndpoint {
            seid: c[0] >> 2,
            in_use: c[0] & 0x02 != 0,
            media_type: c[1] >> 4,
            is_sink: c[1] & 0x08 != 0,
        })
        .collect()
}

/// Service capabilities (AVDTP §8.21).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Capability {
    MediaTransport,
    Reporting,
    Recovery,
    ContentProtection(Vec<u8>),
    HeaderCompression,
    Multiplexing,
    MediaCodec(MediaCodec),
    DelayReporting,
    Unknown(u8, Vec<u8>),
}

/// Parses the capability list of a `GET_(ALL_)CAPABILITIES` response.
pub fn parse_capabilities(mut payload: &[u8]) -> Result<Vec<Capability>, ParseError> {
    let mut out = Vec::new();
    while !payload.is_empty() {
        let [category, len, rest @ ..] = payload else { return Err(ParseError::Truncated) };
        let len = *len as usize;
        if rest.len() < len {
            return Err(ParseError::Truncated);
        }
        let (body, tail) = rest.split_at(len);
        out.push(match category {
            0x01 => Capability::MediaTransport,
            0x02 => Capability::Reporting,
            0x03 => Capability::Recovery,
            0x04 => Capability::ContentProtection(body.to_vec()),
            0x05 => Capability::HeaderCompression,
            0x06 => Capability::Multiplexing,
            0x07 => Capability::MediaCodec(MediaCodec::parse(body).ok_or(ParseError::Truncated)?),
            0x08 => Capability::DelayReporting,
            c => Capability::Unknown(*c, body.to_vec()),
        });
        payload = tail;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codecs::Codec;

    #[test]
    fn header_round_trip() {
        let h =
            Header { transaction: 5, message_type: MessageType::ResponseAccept, signal: Signal::GetAllCapabilities };
        let bytes = h.encode();
        let packet = [bytes[0], bytes[1], 0xAA];
        let (back, payload) = Header::parse(&packet).unwrap();
        assert_eq!(back, h);
        assert_eq!(payload, &[0xAA]);
    }

    #[test]
    fn rejects_fragments_and_short_packets() {
        assert_eq!(Header::parse(&[0x04, 0x01]), Err(ParseError::Fragmented));
        assert_eq!(Header::parse(&[0x00]), Err(ParseError::Truncated));
    }

    #[test]
    fn get_all_capabilities_command() {
        assert_eq!(get_all_capabilities(3, 1), [0x30, 0x0C, 0x04]);
    }

    #[test]
    fn discover_response() {
        // SEID 1 sink audio free, SEID 2 sink audio in use.
        let eps = parse_discover(&[0x04, 0x08, 0x0A, 0x08]);
        assert_eq!(eps.len(), 2);
        assert_eq!(eps[0], StreamEndpoint { seid: 1, in_use: false, media_type: 0, is_sink: true });
        assert!(eps[1].in_use);
    }

    #[test]
    fn capabilities_with_sbc_and_delay_reporting() {
        let payload = [
            0x01, 0x00, // media transport
            0x07, 0x06, 0x00, 0x00, 0xFF, 0xFF, 0x02, 0x35, // SBC
            0x08, 0x00, // delay reporting
        ];
        let caps = parse_capabilities(&payload).unwrap();
        assert_eq!(caps.len(), 3);
        let Capability::MediaCodec(codec) = &caps[1] else { panic!() };
        assert_eq!(codec.codec(), Codec::Sbc);
        assert_eq!(caps[2], Capability::DelayReporting);
    }

    #[test]
    fn truncated_capabilities_fail_cleanly() {
        assert_eq!(parse_capabilities(&[0x07, 0x06, 0x00]), Err(ParseError::Truncated));
    }
}
