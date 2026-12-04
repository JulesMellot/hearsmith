//! One headset: glue between the driver, the AVDTP session and the
//! encoder. Portable and synchronous: the Windows side feeds `Input`s,
//! calls `tick` at `next_deadline`, and implements `Link`.

use crate::config::Preferences;
use crate::media::{self, MediaEncoder};
use crate::session::{Action, Event, Session, State, describe_remote};
use crate::status::{DeviceStatus, LinkState};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How long we wait for the headset to answer a signalling command.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(4);
/// Most headsets set the stream up themselves right after connecting;
/// give them this long before we do it.
pub const KICK_DELAY: Duration = Duration::from_millis(1500);
/// After the headset's Bluetooth link comes up, how long we leave it to
/// open AVDTP itself before we do (avoids crossing connections).
pub const CONNECT_DELAY: Duration = Duration::from_millis(1500);

/// Events posted by the driver (`HSA2DP_EVENT_TYPE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverEvent {
    SignallingConnected { mtu: u16 },
    SignallingDisconnected,
    MediaConnected { mtu: u16 },
    MediaDisconnected,
    PlaybackStarted,
    PlaybackStopped,
    Removed,
}

impl DriverEvent {
    pub fn from_raw(kind: u32, value: u32) -> Option<Self> {
        let mtu = u16::try_from(value).unwrap_or(u16::MAX);
        Some(match kind {
            1 => Self::SignallingConnected { mtu },
            2 => Self::SignallingDisconnected,
            3 => Self::MediaConnected { mtu },
            4 => Self::MediaDisconnected,
            5 => Self::PlaybackStarted,
            6 => Self::PlaybackStopped,
            7 => Self::Removed,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    Driver(DriverEvent),
    /// One AVDTP signalling packet from the headset.
    Signal(Vec<u8>),
    /// Our outgoing signalling connection failed (headset off / busy).
    ConnectFailed,
    /// Windows reports the headset's Bluetooth link is up.
    AclConnected,
    Shutdown,
}

/// What the worker asks of the driver. Calls must not block for long:
/// connections complete later through `Input`.
pub trait Link {
    fn send_signal(&mut self, packet: &[u8]);
    fn connect_signalling(&mut self);
    fn open_media(&mut self);
    fn close_media(&mut self);
    fn close_signalling(&mut self);
    fn set_latency_ms(&mut self, ms: u32);
}

/// State shared with the thread that pulls PCM from the driver.
#[derive(Default)]
pub struct MediaState {
    pub encoder: Option<MediaEncoder>,
    /// Windows is playing to our output.
    pub playing: bool,
    pub shutdown: bool,
}

#[derive(Default)]
pub struct Media {
    state: Mutex<MediaState>,
    wake: Condvar,
}

impl Media {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn lock(&self) -> MutexGuard<'_, MediaState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn update(&self, f: impl FnOnce(&mut MediaState)) {
        f(&mut self.lock());
        self.wake.notify_all();
    }

    /// PCM thread: block until Windows plays to us. `false` on shutdown.
    pub fn wait_playing(&self) -> bool {
        let mut state = self.lock();
        while !state.shutdown && !state.playing {
            state = self.wake.wait(state).unwrap_or_else(|e| e.into_inner());
        }
        !state.shutdown
    }

    pub fn is_shutdown(&self) -> bool {
        self.lock().shutdown
    }

    /// Encode PCM if a stream is running; otherwise drop it.
    pub fn encode(&self, pcm: &[i16], packets: &mut Vec<Vec<u8>>) -> Result<(), media::Error> {
        match self.lock().encoder.as_mut() {
            Some(encoder) => encoder.push(pcm, packets),
            None => Ok(()),
        }
    }
}

pub struct Worker<L: Link> {
    link: L,
    media: Arc<Media>,
    preferences: Box<dyn Fn() -> Preferences + Send>,
    session: Option<Session>,
    signalling: bool,
    /// Our own signalling connect is in flight.
    connecting: bool,
    media_mtu: Option<u16>,
    status: DeviceStatus,
    changed: bool,
    command_deadline: Option<Instant>,
    kick_at: Option<Instant>,
    connect_at: Option<Instant>,
}

impl<L: Link> Worker<L> {
    pub fn new(link: L, media: Arc<Media>, preferences: Box<dyn Fn() -> Preferences + Send>) -> Self {
        Self {
            link,
            media,
            preferences,
            session: None,
            signalling: false,
            connecting: false,
            media_mtu: None,
            status: DeviceStatus::default(),
            changed: true,
            command_deadline: None,
            kick_at: None,
            connect_at: None,
        }
    }

    pub fn status(&self) -> &DeviceStatus {
        &self.status
    }

    /// `true` once after every status change (to rewrite status.json).
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        [self.command_deadline, self.kick_at, self.connect_at].into_iter().flatten().min()
    }

    /// The worker just started: the headset may already be connected.
    pub fn start(&mut self) {
        self.connect_signalling();
    }

    fn connect_signalling(&mut self) {
        if !self.signalling && !self.connecting {
            self.connecting = true;
            self.link.connect_signalling();
        }
    }

    fn set_state(&mut self, state: LinkState) {
        if self.status.state != state {
            self.status.state = state;
            self.changed = true;
        }
    }

    fn set_error(&mut self, error: Option<String>) {
        if self.status.error != error {
            self.status.error = error;
            self.changed = true;
        }
    }

    /// Returns `false` when the worker should exit.
    pub fn handle(&mut self, input: Input, now: Instant) -> bool {
        match input {
            Input::Driver(event) => return self.on_driver(event, now),
            Input::Signal(packet) => self.session_event(Event::Signal(&packet), now),
            Input::ConnectFailed => self.connecting = false,
            Input::AclConnected => {
                if !self.signalling && !self.connecting {
                    self.connect_at = Some(now + CONNECT_DELAY);
                }
            }
            Input::Shutdown => {
                if let Some(session) = self.session.as_mut() {
                    let actions = session.close();
                    self.run(actions, now);
                }
                self.stop_media();
                if self.media_mtu.is_some() {
                    self.link.close_media();
                }
                if self.signalling {
                    self.link.close_signalling();
                }
                self.media.update(|m| m.shutdown = true);
                return false;
            }
        }
        true
    }

    fn on_driver(&mut self, event: DriverEvent, now: Instant) -> bool {
        match event {
            DriverEvent::SignallingConnected { .. } => {
                let ours = std::mem::take(&mut self.connecting);
                self.signalling = true;
                self.connect_at = None;
                self.session = Some(Session::new((self.preferences)()));
                self.status.codec = None;
                self.set_error(None);
                self.set_state(LinkState::Connecting);
                // We opened it: start right away. The headset opened it: let
                // it drive the setup first.
                self.kick_at = Some(if ours { now } else { now + KICK_DELAY });
            }
            DriverEvent::SignallingDisconnected => {
                self.signalling = false;
                self.connecting = false;
                self.session = None;
                self.command_deadline = None;
                self.kick_at = None;
                self.stop_media();
                if self.media_mtu.is_some() {
                    self.link.close_media();
                }
                self.status.codec = None;
                self.status.latency_ms = None;
                self.set_state(LinkState::Disconnected);
            }
            DriverEvent::MediaConnected { mtu } => {
                self.media_mtu = Some(mtu);
                self.session_event(Event::MediaConnected, now);
            }
            DriverEvent::MediaDisconnected => {
                self.media_mtu = None;
                self.session_event(Event::MediaDisconnected, now);
            }
            DriverEvent::PlaybackStarted => {
                self.media.update(|m| m.playing = true);
                self.session_event(Event::PlaybackStarted, now);
            }
            DriverEvent::PlaybackStopped => {
                self.media.update(|m| m.playing = false);
                self.session_event(Event::PlaybackStopped, now);
            }
            DriverEvent::Removed => {
                self.media.update(|m| m.shutdown = true);
                return false;
            }
        }
        true
    }

    /// Call when `next_deadline` has passed.
    pub fn tick(&mut self, now: Instant) {
        if self.command_deadline.is_some_and(|d| d <= now) {
            self.command_deadline = None;
            self.session_event(Event::Timeout, now);
        }
        if self.kick_at.is_some_and(|d| d <= now) {
            self.kick_at = None;
            if let Some(session) = self.session.as_mut()
                && session.state() == &State::Idle
            {
                let actions = session.connect();
                self.run(actions, now);
            }
        }
        if self.connect_at.is_some_and(|d| d <= now) {
            self.connect_at = None;
            self.connect_signalling();
        }
    }

    fn session_event(&mut self, event: Event<'_>, now: Instant) {
        if let Some(session) = self.session.as_mut() {
            let actions = session.handle(event);
            self.run(actions, now);
        }
    }

    fn stop_media(&mut self) {
        self.media.update(|m| m.encoder = None);
    }

    fn run(&mut self, actions: Vec<Action>, now: Instant) {
        for action in actions {
            match action {
                Action::Send(packet) => self.link.send_signal(&packet),
                Action::OpenMedia => self.link.open_media(),
                Action::CloseMedia => self.link.close_media(),
                Action::Configured(config) => {
                    self.status.codec = Some(config.codec.describe());
                    if let Some(session) = self.session.as_ref()
                        && !session.remote_endpoints().is_empty()
                    {
                        self.status.headset_codecs = Some(describe_remote(session.remote_endpoints()));
                    }
                    self.changed = true;
                    self.set_state(LinkState::Ready);
                }
                Action::StartMedia => self.start_media(),
                Action::StopMedia => {
                    self.stop_media();
                    if self.signalling {
                        self.set_state(LinkState::Ready);
                    }
                }
                Action::DelayReport(tenths) => {
                    let ms = (u32::from(tenths) + 5) / 10;
                    self.link.set_latency_ms(ms);
                    self.status.latency_ms = Some(ms);
                    self.changed = true;
                }
                Action::Timer(armed) => self.command_deadline = armed.then(|| now + COMMAND_TIMEOUT),
                Action::Failed(reason) => self.set_error(Some(reason)),
            }
        }
    }

    fn start_media(&mut self) {
        let config = self.session.as_ref().and_then(|s| s.config().copied());
        let (Some(config), Some(mtu)) = (config, self.media_mtu) else {
            self.set_error(Some("stream started without a configuration or media channel".into()));
            return;
        };
        match MediaEncoder::new(&config.codec, usize::from(mtu)) {
            Ok(encoder) => {
                self.media.update(|m| m.encoder = Some(encoder));
                self.set_state(LinkState::Streaming);
            }
            Err(e) => self.set_error(Some(format!("encoder: {e}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avdtp::{self, MessageType, Signal};
    use crate::config::SEID_SBC;

    #[derive(Default)]
    struct FakeLink {
        log: Vec<String>,
        sent: Vec<Vec<u8>>,
    }

    impl Link for &mut FakeLink {
        fn send_signal(&mut self, packet: &[u8]) {
            self.sent.push(packet.to_vec());
        }
        fn connect_signalling(&mut self) {
            self.log.push("connect".into());
        }
        fn open_media(&mut self) {
            self.log.push("open-media".into());
        }
        fn close_media(&mut self) {
            self.log.push("close-media".into());
        }
        fn close_signalling(&mut self) {
            self.log.push("close".into());
        }
        fn set_latency_ms(&mut self, ms: u32) {
            self.log.push(format!("latency {ms}"));
        }
    }

    fn worker(link: &mut FakeLink) -> (Worker<&mut FakeLink>, Arc<Media>) {
        let media = Media::new();
        (Worker::new(link, media.clone(), Box::new(Preferences::default)), media)
    }

    #[test]
    fn we_connect_and_discover_at_once() {
        let mut link = FakeLink::default();
        let now = Instant::now();
        {
            let (mut w, _) = worker(&mut link);
            w.start();
            assert!(w.handle(Input::Driver(DriverEvent::SignallingConnected { mtu: 672 }), now));
            assert_eq!(w.next_deadline(), Some(now));
            w.tick(now);
            assert_eq!(w.status().state, LinkState::Connecting);
        }
        assert_eq!(link.log, ["connect"]);
        assert_eq!(link.sent[0][1], Signal::Discover as u8);
    }

    #[test]
    fn headset_driven_setup_streams() {
        let mut link = FakeLink::default();
        let now = Instant::now();
        let (mut w, media) = worker(&mut link);
        w.handle(Input::Driver(DriverEvent::SignallingConnected { mtu: 672 }), now);
        assert_eq!(w.next_deadline(), Some(now + KICK_DELAY));

        let mut cfg = vec![SEID_SBC << 2, 7 << 2];
        cfg.extend([0x01, 0x00, 0x07, 0x06, 0x00, 0x00, 0x11, 0x15, 0x02, 0x35]);
        let cmd =
            |label, signal, payload: &[u8]| Input::Signal(avdtp::packet(label, MessageType::Command, signal, payload));
        w.handle(cmd(1, Signal::SetConfiguration, &cfg), now);
        assert_eq!(w.status().state, LinkState::Ready);
        assert!(w.status().codec.as_deref().unwrap().starts_with("SBC"));
        w.handle(cmd(2, Signal::Open, &[SEID_SBC << 2]), now);
        w.handle(Input::Driver(DriverEvent::MediaConnected { mtu: 895 }), now);
        w.handle(Input::Driver(DriverEvent::PlaybackStarted), now);
        w.handle(cmd(3, Signal::Start, &[SEID_SBC << 2]), now);
        assert_eq!(w.status().state, LinkState::Streaming);
        assert!(media.wait_playing());

        // 20 ms of audio gives at least one SBC packet.
        let mut packets = Vec::new();
        media.encode(&vec![0i16; 2 * 960 * 4], &mut packets).unwrap();
        assert!(!packets.is_empty());

        // Kick timer passes: the headset already configured, nothing sent.
        let before = w.link.sent.len();
        w.tick(now + KICK_DELAY);
        assert_eq!(w.link.sent.len(), before);

        w.handle(Input::Driver(DriverEvent::SignallingDisconnected), now);
        assert_eq!(w.status().state, LinkState::Disconnected);
        packets.clear();
        media.encode(&vec![0i16; 2 * 960 * 4], &mut packets).unwrap();
        assert!(packets.is_empty());
        assert!(w.link.log.contains(&"close-media".to_string()));
    }

    #[test]
    fn acl_up_triggers_a_delayed_connect() {
        let mut link = FakeLink::default();
        let now = Instant::now();
        {
            let (mut w, _) = worker(&mut link);
            w.start();
            w.handle(Input::ConnectFailed, now);
            w.handle(Input::AclConnected, now);
            w.tick(now);
            w.tick(now + CONNECT_DELAY);
        }
        assert_eq!(link.log, ["connect", "connect"]);
    }

    #[test]
    fn shutdown_wakes_the_pcm_thread() {
        let mut link = FakeLink::default();
        let (mut w, media) = worker(&mut link);
        assert!(!w.handle(Input::Shutdown, Instant::now()));
        assert!(!media.wait_playing());
    }

    #[test]
    fn driver_events_decode() {
        assert_eq!(DriverEvent::from_raw(3, 895), Some(DriverEvent::MediaConnected { mtu: 895 }));
        assert_eq!(DriverEvent::from_raw(9, 0), None);
    }
}
