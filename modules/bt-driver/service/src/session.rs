//! AVDTP source session, written as a pure state machine ("sans I/O"):
//! the caller feeds events (signalling packets, channel and playback
//! changes) and executes the returned actions. This keeps the protocol
//! testable without Bluetooth hardware.
//!
//! Hearsmith normally initiates (DISCOVER → GET_ALL_CAPABILITIES →
//! SET_CONFIGURATION → OPEN → START), but also answers when the headset
//! drives the setup itself, which many headsets do right after connecting.

use crate::avdtp::{
    self, Capability, Header, MessageType, ParseError, Signal, StreamEndpoint, error, parse_capabilities,
    parse_discover,
};
use crate::config::{self, LOCAL_SEIDS, Preferences, RemoteEndpoint, StreamConfig};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event<'a> {
    /// A signalling packet from the headset.
    Signal(&'a [u8]),
    /// The media transport channel is connected.
    MediaConnected,
    MediaDisconnected,
    /// Windows started / stopped playing to our audio output.
    PlaybackStarted,
    PlaybackStopped,
    /// The pending command got no answer in time.
    Timeout,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Send a signalling packet.
    Send(Vec<u8>),
    /// Open the media transport channel (we are the initiator).
    OpenMedia,
    /// Close the media transport channel.
    CloseMedia,
    /// A stream configuration is agreed: prepare the encoder.
    Configured(StreamConfig),
    /// Start / stop sending media packets.
    StartMedia,
    StopMedia,
    /// Headset latency, in tenths of a millisecond.
    DelayReport(u16),
    /// Arm (`true`) or cancel (`false`) the command timeout.
    Timer(bool),
    /// Nothing usable: the reason, for the log.
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Idle,
    Discovering,
    /// Asking each candidate endpoint for its capabilities.
    Capabilities,
    SettingConfiguration,
    /// Configured by the headset, waiting for its OPEN.
    Configured,
    Opening,
    /// OPEN accepted, media channel not connected yet.
    WaitingMedia,
    Open,
    Starting,
    Streaming,
    Suspending,
    Closing,
}

#[derive(Debug)]
pub struct Session {
    state: State,
    prefs: Preferences,
    next_label: u8,
    /// Label and signal of the command waiting for an answer.
    pending: Option<(u8, Signal)>,
    candidates: Vec<StreamEndpoint>,
    remote: Vec<RemoteEndpoint>,
    /// The headset rejected GET_ALL_CAPABILITIES (AVDTP < 1.3).
    legacy_capabilities: bool,
    config: Option<StreamConfig>,
    playback: bool,
}

impl Session {
    pub fn new(prefs: Preferences) -> Self {
        Self {
            state: State::Idle,
            prefs,
            next_label: 0,
            pending: None,
            candidates: Vec::new(),
            remote: Vec::new(),
            legacy_capabilities: false,
            config: None,
            playback: false,
        }
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn config(&self) -> Option<&StreamConfig> {
        self.config.as_ref()
    }

    /// What the headset offered (for the log / Details).
    pub fn remote_endpoints(&self) -> &[RemoteEndpoint] {
        &self.remote
    }

    /// The signalling channel is up: start the setup.
    pub fn connect(&mut self) -> Vec<Action> {
        if self.state != State::Idle {
            return Vec::new();
        }
        self.remote.clear();
        self.candidates.clear();
        self.state = State::Discovering;
        self.command(Signal::Discover, &[])
    }

    pub fn handle(&mut self, event: Event<'_>) -> Vec<Action> {
        match event {
            Event::Signal(packet) => self.on_signal(packet),
            Event::MediaConnected => self.on_media_connected(),
            Event::MediaDisconnected => {
                let streaming = self.state == State::Streaming;
                self.reset();
                if streaming { vec![Action::StopMedia] } else { Vec::new() }
            }
            Event::PlaybackStarted => {
                self.playback = true;
                if self.state == State::Open { self.start() } else { Vec::new() }
            }
            Event::PlaybackStopped => {
                self.playback = false;
                if self.state == State::Streaming {
                    self.state = State::Suspending;
                    let seid = self.remote_seid();
                    let mut out = vec![Action::StopMedia];
                    out.extend(self.command(Signal::Suspend, &[seid << 2]));
                    out
                } else {
                    Vec::new()
                }
            }
            Event::Timeout => {
                let what = self.pending.take().map(|(_, s)| format!("{s:?}")).unwrap_or_default();
                let mut out = vec![Action::Failed(format!("no answer to {what}"))];
                if self.config.is_some() {
                    out.push(Action::CloseMedia);
                }
                if self.state == State::Streaming {
                    out.insert(0, Action::StopMedia);
                }
                self.reset();
                out
            }
        }
    }

    fn reset(&mut self) {
        self.state = State::Idle;
        self.pending = None;
        self.config = None;
    }

    fn remote_seid(&self) -> u8 {
        self.config.map(|c| c.remote_seid).unwrap_or(0)
    }

    fn command(&mut self, signal: Signal, payload: &[u8]) -> Vec<Action> {
        let label = self.next_label;
        self.next_label = (self.next_label + 1) & 0x0F;
        self.pending = Some((label, signal));
        vec![Action::Send(avdtp::packet(label, MessageType::Command, signal, payload)), Action::Timer(true)]
    }

    fn start(&mut self) -> Vec<Action> {
        self.state = State::Starting;
        let seid = self.remote_seid();
        self.command(Signal::Start, &[seid << 2])
    }

    fn on_media_connected(&mut self) -> Vec<Action> {
        if self.state != State::WaitingMedia {
            return Vec::new();
        }
        self.state = State::Open;
        if self.playback { self.start() } else { Vec::new() }
    }

    fn on_signal(&mut self, packet: &[u8]) -> Vec<Action> {
        let Some((label, message_type, signal_id)) = avdtp::raw_header(packet) else { return Vec::new() };
        let (header, payload) = match Header::parse(packet) {
            Ok(parsed) => parsed,
            Err(ParseError::UnknownSignal(_)) if message_type == 0 => {
                return vec![Action::Send(avdtp::general_reject(label, signal_id))];
            }
            // Fragmented or malformed: ignore (we never send large commands).
            Err(_) => return Vec::new(),
        };
        match header.message_type {
            MessageType::Command => self.on_command(header, payload),
            _ => self.on_response(header, payload),
        }
    }

    // ------------------------------------------------------------ responses

    fn on_response(&mut self, header: Header, payload: &[u8]) -> Vec<Action> {
        if self.pending != Some((header.transaction, header.signal)) {
            return Vec::new(); // late or unexpected answer
        }
        self.pending = None;
        let accepted = header.message_type == MessageType::ResponseAccept;
        let mut out = vec![Action::Timer(false)];
        out.extend(match header.signal {
            Signal::Discover => self.on_discover(accepted, payload),
            Signal::GetAllCapabilities | Signal::GetCapabilities => {
                self.on_capabilities(header.signal, accepted, payload)
            }
            Signal::SetConfiguration => self.on_set_configuration(accepted),
            Signal::Open if self.state == State::Opening => {
                if accepted {
                    self.state = State::WaitingMedia;
                    vec![Action::OpenMedia]
                } else {
                    self.fail("the headset refused OPEN")
                }
            }
            Signal::Start if self.state == State::Starting => {
                if accepted {
                    self.state = State::Streaming;
                    vec![Action::StartMedia]
                } else {
                    // Stay open; a later playback start retries.
                    self.state = State::Open;
                    vec![Action::Failed("the headset refused START".into())]
                }
            }
            Signal::Suspend if self.state == State::Suspending => {
                self.state = State::Open;
                if self.playback { self.start() } else { Vec::new() }
            }
            Signal::Close if self.state == State::Closing => {
                self.reset();
                vec![Action::CloseMedia]
            }
            _ => Vec::new(),
        });
        out
    }

    fn fail(&mut self, why: &str) -> Vec<Action> {
        let had_config = self.config.is_some();
        self.reset();
        let mut out = vec![Action::Failed(why.into())];
        if had_config {
            out.push(Action::CloseMedia);
        }
        out
    }

    fn on_discover(&mut self, accepted: bool, payload: &[u8]) -> Vec<Action> {
        if self.state != State::Discovering {
            return Vec::new();
        }
        if !accepted {
            return self.fail("the headset refused DISCOVER");
        }
        self.candidates = parse_discover(payload)
            .into_iter()
            .filter(|e| e.is_sink && !e.in_use && e.media_type == crate::codecs::MEDIA_TYPE_AUDIO)
            .collect();
        self.state = State::Capabilities;
        self.next_capabilities()
    }

    fn next_capabilities(&mut self) -> Vec<Action> {
        let Some(next) = self.candidates.first().copied() else { return self.configure() };
        let signal = if self.legacy_capabilities { Signal::GetCapabilities } else { Signal::GetAllCapabilities };
        self.command(signal, &[next.seid << 2])
    }

    fn on_capabilities(&mut self, signal: Signal, accepted: bool, payload: &[u8]) -> Vec<Action> {
        if self.state != State::Capabilities || self.candidates.is_empty() {
            return Vec::new();
        }
        if !accepted && signal == Signal::GetAllCapabilities && !self.legacy_capabilities {
            // AVDTP 1.0-1.2 headset: ask again with GET_CAPABILITIES.
            self.legacy_capabilities = true;
            return self.next_capabilities();
        }
        let endpoint = self.candidates.remove(0);
        if accepted && let Ok(capabilities) = parse_capabilities(payload) {
            self.remote.push(RemoteEndpoint { endpoint, capabilities });
        }
        self.next_capabilities()
    }

    fn configure(&mut self) -> Vec<Action> {
        let Some(config) = config::choose(&self.remote, &self.prefs) else {
            return self.fail("no codec in common at 48 kHz stereo");
        };
        self.config = Some(config);
        self.state = State::SettingConfiguration;
        let mut payload = vec![config.remote_seid << 2, config.codec.local_seid() << 2];
        payload.extend(avdtp::encode_capabilities(&config.capabilities()));
        self.command(Signal::SetConfiguration, &payload)
    }

    fn on_set_configuration(&mut self, accepted: bool) -> Vec<Action> {
        if self.state != State::SettingConfiguration {
            return Vec::new();
        }
        let Some(config) = self.config else { return Vec::new() };
        if !accepted {
            // Try the next best endpoint before giving up.
            self.remote.retain(|r| r.endpoint.seid != config.remote_seid);
            self.config = None;
            return self.configure();
        }
        self.state = State::Opening;
        let mut out = vec![Action::Configured(config)];
        out.extend(self.command(Signal::Open, &[config.remote_seid << 2]));
        out
    }

    // ------------------------------------------------------------- commands

    fn reply(label: u8, signal: Signal, accept: bool, payload: &[u8]) -> Action {
        let mt = if accept { MessageType::ResponseAccept } else { MessageType::ResponseReject };
        Action::Send(avdtp::packet(label, mt, signal, payload))
    }

    fn local_endpoints(&self) -> Vec<StreamEndpoint> {
        let busy = self.config.map(|c| c.codec.local_seid());
        LOCAL_SEIDS
            .iter()
            .map(|&seid| StreamEndpoint { seid, in_use: busy == Some(seid), media_type: 0, is_sink: false })
            .collect()
    }

    fn on_command(&mut self, header: Header, payload: &[u8]) -> Vec<Action> {
        let (label, signal) = (header.transaction, header.signal);
        let first_seid = payload.first().map(|b| b >> 2).unwrap_or(0);
        let ours = |seid: u8| LOCAL_SEIDS.contains(&seid);
        let current = self.config.map(|c| c.codec.local_seid());

        match signal {
            Signal::Discover => {
                vec![Self::reply(label, signal, true, &avdtp::encode_discover(&self.local_endpoints()))]
            }
            Signal::GetCapabilities | Signal::GetAllCapabilities => {
                match config::local_capabilities(first_seid, signal == Signal::GetAllCapabilities) {
                    Some(caps) => vec![Self::reply(label, signal, true, &avdtp::encode_capabilities(&caps))],
                    None => vec![Self::reply(label, signal, false, &[error::BAD_ACP_SEID])],
                }
            }
            Signal::SetConfiguration => {
                let int_seid = payload.get(1).map(|b| b >> 2).unwrap_or(0);
                if !ours(first_seid) {
                    return vec![Self::reply(label, signal, false, &[0x00, error::BAD_ACP_SEID])];
                }
                // Busy with our own stream (not merely discovering).
                if self.config.is_some() {
                    return vec![Self::reply(label, signal, false, &[0x00, error::SEP_IN_USE])];
                }
                let caps = match parse_capabilities(payload.get(2..).unwrap_or_default()) {
                    Ok(caps) => caps,
                    Err(_) => return vec![Self::reply(label, signal, false, &[0x00, error::BAD_PAYLOAD_FORMAT])],
                };
                match config::accept_remote(first_seid, int_seid, &caps) {
                    Ok(config) => {
                        // The headset leads: drop our own discovery.
                        self.pending = None;
                        self.config = Some(config);
                        self.state = State::Configured;
                        vec![Action::Timer(false), Self::reply(label, signal, true, &[]), Action::Configured(config)]
                    }
                    Err(code) => {
                        vec![Self::reply(label, signal, false, &[crate::avdtp::category::MEDIA_CODEC, code])]
                    }
                }
            }
            Signal::GetConfiguration => match self.config {
                Some(c) if current == Some(first_seid) => {
                    vec![Self::reply(label, signal, true, &avdtp::encode_capabilities(&c.capabilities()))]
                }
                _ => vec![Self::reply(label, signal, false, &[error::BAD_ACP_SEID])],
            },
            Signal::Open => {
                if current != Some(first_seid) {
                    return vec![Self::reply(label, signal, false, &[error::BAD_ACP_SEID])];
                }
                if self.state != State::Configured {
                    return vec![Self::reply(label, signal, false, &[error::BAD_STATE])];
                }
                // The headset opens the media channel itself.
                self.state = State::WaitingMedia;
                vec![Self::reply(label, signal, true, &[])]
            }
            Signal::Start => {
                if current != Some(first_seid) {
                    return vec![Self::reply(label, signal, false, &[first_seid << 2, error::BAD_ACP_SEID])];
                }
                match self.state {
                    State::Open | State::Starting => {
                        if self.state == State::Starting {
                            // Both sides started at once: ours is moot.
                            self.pending = None;
                        }
                        self.state = State::Streaming;
                        vec![Action::Timer(false), Self::reply(label, signal, true, &[]), Action::StartMedia]
                    }
                    State::Streaming => vec![Self::reply(label, signal, true, &[])],
                    _ => vec![Self::reply(label, signal, false, &[first_seid << 2, error::BAD_STATE])],
                }
            }
            Signal::Suspend => {
                if current != Some(first_seid) {
                    return vec![Self::reply(label, signal, false, &[first_seid << 2, error::BAD_ACP_SEID])];
                }
                let was_streaming = matches!(self.state, State::Streaming | State::Suspending);
                if self.state == State::Suspending {
                    self.pending = None;
                }
                if matches!(self.state, State::Streaming | State::Suspending | State::Starting) {
                    self.state = State::Open;
                }
                let mut out = vec![Self::reply(label, signal, true, &[])];
                if was_streaming {
                    out.push(Action::StopMedia);
                }
                out
            }
            Signal::Close | Signal::Abort => {
                if current != Some(first_seid) && signal == Signal::Close {
                    return vec![Self::reply(label, signal, false, &[error::BAD_ACP_SEID])];
                }
                let streaming = self.state == State::Streaming;
                self.reset();
                let mut out = Vec::new();
                if streaming {
                    out.push(Action::StopMedia);
                }
                out.push(Action::Timer(false));
                out.push(Self::reply(label, signal, true, &[]));
                out.push(Action::CloseMedia);
                out
            }
            Signal::DelayReport => {
                let delay = match payload {
                    [_, hi, lo, ..] => u16::from_be_bytes([*hi, *lo]),
                    _ => return vec![Self::reply(label, signal, false, &[error::BAD_PAYLOAD_FORMAT])],
                };
                vec![Self::reply(label, signal, true, &[]), Action::DelayReport(delay)]
            }
            Signal::Reconfigure => vec![Self::reply(label, signal, false, &[0x00, error::NOT_SUPPORTED_COMMAND])],
            Signal::SecurityControl => vec![Self::reply(label, signal, false, &[error::NOT_SUPPORTED_COMMAND])],
        }
    }

    /// Close the stream (device removed from Hearsmith, service stopping).
    pub fn close(&mut self) -> Vec<Action> {
        match self.config {
            Some(c) if !matches!(self.state, State::Idle | State::Closing) => {
                let mut out = Vec::new();
                if self.state == State::Streaming {
                    out.push(Action::StopMedia);
                }
                self.state = State::Closing;
                out.extend(self.command(Signal::Close, &[c.remote_seid << 2]));
                out
            }
            _ => Vec::new(),
        }
    }
}

/// Media capability helper for logs: "SBC, aptX HD, LDAC".
pub fn describe_remote(endpoints: &[RemoteEndpoint]) -> String {
    let mut names: Vec<String> = endpoints
        .iter()
        .flat_map(|e| e.capabilities.iter())
        .filter_map(|c| match c {
            Capability::MediaCodec(m) => Some(m.codec().name()),
            _ => None,
        })
        .collect();
    names.dedup();
    names.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{CodecConfig, SEID_LDAC, SEID_SBC};

    fn sent(actions: &[Action]) -> Vec<Vec<u8>> {
        actions
            .iter()
            .filter_map(|a| match a {
                Action::Send(p) => Some(p.clone()),
                _ => None,
            })
            .collect()
    }

    fn accept(label: u8, signal: Signal, payload: &[u8]) -> Vec<u8> {
        avdtp::packet(label, MessageType::ResponseAccept, signal, payload)
    }

    fn label_of(actions: &[Action]) -> u8 {
        sent(actions)[0][0] >> 4
    }

    const SBC_CAPS: [u8; 10] = [0x01, 0x00, 0x07, 0x06, 0x00, 0x00, 0xFF, 0xFF, 0x02, 0x35];
    const LDAC_CAPS: [u8; 14] = [0x01, 0x00, 0x07, 0x0A, 0x00, 0xFF, 0x2D, 0x01, 0x00, 0x00, 0xAA, 0x00, 0x3C, 0x07];

    /// Runs the initiator path up to an open stream; returns the session.
    fn open_session() -> Session {
        let mut s = Session::new(Preferences::default());
        let a = s.connect();
        assert_eq!(sent(&a)[0][1], Signal::Discover as u8);

        // Two sinks: SEID 1 (SBC) and SEID 2 (LDAC).
        let a = s.handle(Event::Signal(&accept(label_of(&a), Signal::Discover, &[0x04, 0x08, 0x08, 0x08])));
        assert_eq!(sent(&a)[0], vec![label_of(&a) << 4, 0x0C, 0x04]);
        let a = s.handle(Event::Signal(&accept(label_of(&a), Signal::GetAllCapabilities, &SBC_CAPS)));
        assert_eq!(sent(&a)[0][2], 0x08);
        let a = s.handle(Event::Signal(&accept(label_of(&a), Signal::GetAllCapabilities, &LDAC_CAPS)));

        // SET_CONFIGURATION: remote SEID 2, local LDAC endpoint.
        let cmd = &sent(&a)[0];
        assert_eq!(cmd[1], Signal::SetConfiguration as u8);
        assert_eq!(&cmd[2..4], &[2 << 2, SEID_LDAC << 2]);
        let a = s.handle(Event::Signal(&accept(label_of(&a), Signal::SetConfiguration, &[])));
        assert!(matches!(a[1], Action::Configured(StreamConfig { codec: CodecConfig::Ldac(_), remote_seid: 2, .. })));
        assert_eq!(sent(&a)[0][1], Signal::Open as u8);
        let a = s.handle(Event::Signal(&accept(label_of(&a), Signal::Open, &[])));
        assert!(a.contains(&Action::OpenMedia));
        assert!(s.handle(Event::MediaConnected).is_empty());
        assert_eq!(s.state(), &State::Open);
        s
    }

    #[test]
    fn initiator_path_streams_on_playback() {
        let mut s = open_session();
        let a = s.handle(Event::PlaybackStarted);
        assert_eq!(sent(&a)[0][1..], [Signal::Start as u8, 2 << 2]);
        let a = s.handle(Event::Signal(&accept(label_of(&a), Signal::Start, &[])));
        assert!(a.contains(&Action::StartMedia));
        assert_eq!(s.state(), &State::Streaming);

        let a = s.handle(Event::PlaybackStopped);
        assert_eq!(a[0], Action::StopMedia);
        let a = s.handle(Event::Signal(&accept(label_of(&a[1..]), Signal::Suspend, &[])));
        assert_eq!(a, vec![Action::Timer(false)]);
        assert_eq!(s.state(), &State::Open);
    }

    #[test]
    fn legacy_headsets_get_get_capabilities() {
        let mut s = Session::new(Preferences::default());
        let a = s.connect();
        let a = s.handle(Event::Signal(&accept(label_of(&a), Signal::Discover, &[0x04, 0x08])));
        let reject = avdtp::general_reject(label_of(&a), Signal::GetAllCapabilities as u8);
        let a = s.handle(Event::Signal(&reject));
        assert_eq!(sent(&a)[0][1], Signal::GetCapabilities as u8);
        let a = s.handle(Event::Signal(&accept(label_of(&a), Signal::GetCapabilities, &SBC_CAPS)));
        assert_eq!(sent(&a)[0][1], Signal::SetConfiguration as u8);
    }

    #[test]
    fn headset_as_initiator() {
        let mut s = Session::new(Preferences::default());
        // DISCOVER from the headset: we list four source endpoints.
        let a = s.on_signal(&avdtp::packet(3, MessageType::Command, Signal::Discover, &[]));
        assert_eq!(sent(&a)[0], {
            let mut p = vec![0x32, 0x01];
            p.extend([0x04, 0x00, 0x08, 0x00, 0x0C, 0x00, 0x10, 0x00]);
            p
        });
        // SET_CONFIGURATION on our SBC endpoint.
        let mut cfg = vec![SEID_SBC << 2, 7 << 2];
        cfg.extend([0x01, 0x00, 0x07, 0x06, 0x00, 0x00, 0x11, 0x15, 0x02, 0x35]);
        let a = s.on_signal(&avdtp::packet(4, MessageType::Command, Signal::SetConfiguration, &cfg));
        assert_eq!(sent(&a)[0], vec![0x42, 0x03]);
        assert!(matches!(a[2], Action::Configured(StreamConfig { remote_seid: 7, .. })));
        let a = s.on_signal(&avdtp::packet(5, MessageType::Command, Signal::Open, &[SEID_SBC << 2]));
        assert_eq!(sent(&a)[0], vec![0x52, 0x06]);
        s.handle(Event::MediaConnected);
        // The headset starts the stream (play button).
        let a = s.on_signal(&avdtp::packet(6, MessageType::Command, Signal::Start, &[SEID_SBC << 2]));
        assert!(a.contains(&Action::StartMedia));
        // And closes it.
        let a = s.on_signal(&avdtp::packet(7, MessageType::Command, Signal::Close, &[SEID_SBC << 2]));
        assert!(a.contains(&Action::StopMedia) && a.contains(&Action::CloseMedia));
        assert_eq!(s.state(), &State::Idle);
    }

    #[test]
    fn unknown_signals_get_a_general_reject() {
        let mut s = Session::new(Preferences::default());
        let a = s.on_signal(&[0x50, 0x3E]);
        assert_eq!(sent(&a)[0], vec![0x51, 0x3E]);
    }

    #[test]
    fn rejects_configuration_on_unknown_endpoint_and_bad_state() {
        let mut s = Session::new(Preferences::default());
        let a = s.on_signal(&avdtp::packet(1, MessageType::Command, Signal::SetConfiguration, &[9 << 2, 1 << 2]));
        assert_eq!(sent(&a)[0], vec![0x13, 0x03, 0x00, error::BAD_ACP_SEID]);
        let a = s.on_signal(&avdtp::packet(2, MessageType::Command, Signal::Open, &[SEID_SBC << 2]));
        assert_eq!(sent(&a)[0][2], error::BAD_ACP_SEID);
    }

    #[test]
    fn delay_report_and_timeout() {
        let mut s = open_session();
        let a = s.on_signal(&avdtp::packet(9, MessageType::Command, Signal::DelayReport, &[2 << 2, 0x05, 0xDC]));
        assert!(a.contains(&Action::DelayReport(1500)));
        let a = s.handle(Event::PlaybackStarted);
        assert!(a.contains(&Action::Timer(true)));
        let a = s.handle(Event::Timeout);
        assert!(matches!(a[0], Action::Failed(_)));
        assert!(a.contains(&Action::CloseMedia));
        assert_eq!(s.state(), &State::Idle);
    }

    #[test]
    fn late_answers_are_ignored() {
        let mut s = Session::new(Preferences::default());
        s.connect();
        assert!(s.on_signal(&accept(9, Signal::Discover, &[0x04, 0x08])).is_empty());
    }

    #[test]
    fn refused_configuration_tries_the_next_endpoint() {
        let mut s = Session::new(Preferences::default());
        let a = s.connect();
        let a = s.handle(Event::Signal(&accept(label_of(&a), Signal::Discover, &[0x04, 0x08, 0x08, 0x08])));
        let a = s.handle(Event::Signal(&accept(label_of(&a), Signal::GetAllCapabilities, &SBC_CAPS)));
        let a = s.handle(Event::Signal(&accept(label_of(&a), Signal::GetAllCapabilities, &LDAC_CAPS)));
        let reject = avdtp::packet(label_of(&a), MessageType::ResponseReject, Signal::SetConfiguration, &[7, 0x29]);
        let a = s.handle(Event::Signal(&reject));
        let cmd = &sent(&a)[0];
        assert_eq!(&cmd[2..4], &[1 << 2, SEID_SBC << 2]);
    }
}
