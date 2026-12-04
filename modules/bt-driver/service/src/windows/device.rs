//! One headset on Windows: three blocking reader threads (driver events,
//! signalling packets, PCM) feed one worker thread. No polling: every
//! thread sleeps in the driver or on a channel.

use super::ioctl::{self, CHANNEL_MEDIA, CHANNEL_SIGNALLING, Driver};
use super::service::{Board, Msg, log};
use crate::status::format_address;
use crate::worker::{DriverEvent, Input, Link, Media, Worker};
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::Instant;

pub struct Device {
    pub input: Sender<Input>,
    pub join: JoinHandle<()>,
}

struct DriverLink {
    address: u64,
    driver: Driver,
    input: Sender<Input>,
}

impl DriverLink {
    fn connect_async(&self, channel: u32) {
        let (address, input) = (self.address, self.input.clone());
        thread::spawn(move || {
            let result = Driver::open().and_then(|d| d.connect(address, channel));
            if let Err(e) = result {
                log(&format!("{}: channel {channel} connect failed: {e}", format_address(address)));
                if channel == CHANNEL_SIGNALLING {
                    let _ = input.send(Input::ConnectFailed);
                }
            }
        });
    }
}

impl Link for DriverLink {
    fn send_signal(&mut self, packet: &[u8]) {
        if let Err(e) = self.driver.send(self.address, CHANNEL_SIGNALLING, packet) {
            log(&format!("{}: signalling send failed: {e}", format_address(self.address)));
        }
    }

    fn connect_signalling(&mut self) {
        self.connect_async(CHANNEL_SIGNALLING);
    }

    fn open_media(&mut self) {
        self.connect_async(CHANNEL_MEDIA);
    }

    fn close_media(&mut self) {
        let _ = self.driver.disconnect(self.address, CHANNEL_MEDIA);
    }

    fn close_signalling(&mut self) {
        let _ = self.driver.disconnect(self.address, CHANNEL_SIGNALLING);
    }

    fn set_latency_ms(&mut self, ms: u32) {
        let _ = self.driver.set_latency(self.address, ms);
    }
}

pub fn spawn(address: u64, board: Arc<Board>, service: Sender<Msg>) -> std::io::Result<Device> {
    let (input, inbox) = mpsc::channel();
    let media = Media::new();
    let events = Arc::new(Driver::open()?);
    let signals = Arc::new(Driver::open()?);
    let pcm = Arc::new(Driver::open()?);
    let link = DriverLink { address, driver: Driver::open()?, input: input.clone() };

    let reader_events = {
        let (driver, input) = (events.clone(), input.clone());
        thread::spawn(move || {
            loop {
                match driver.wait_event(address) {
                    Ok((kind, value)) => {
                        let Some(event) = DriverEvent::from_raw(kind, value) else { continue };
                        if input.send(Input::Driver(event)).is_err() || event == DriverEvent::Removed {
                            break;
                        }
                    }
                    Err(e) => {
                        if !ioctl::is_cancelled(&e) {
                            let _ = input.send(Input::Driver(DriverEvent::Removed));
                        }
                        break;
                    }
                }
            }
        })
    };

    let reader_signals = {
        let (driver, input) = (signals.clone(), input.clone());
        thread::spawn(move || {
            let mut buffer = vec![0u8; ioctl::MAX_SIGNAL_PACKET];
            while let Ok(n) = driver.receive(address, &mut buffer) {
                if input.send(Input::Signal(buffer[..n].to_vec())).is_err() {
                    break;
                }
            }
        })
    };

    let reader_pcm = {
        let (driver, media) = (pcm.clone(), media.clone());
        thread::spawn(move || pcm_loop(address, &driver, &media))
    };

    let preferences = {
        let board = board.clone();
        Box::new(move || board.settings().preferences(address))
    };
    let join = thread::spawn(move || {
        let key = format_address(address);
        log(&format!("{key}: managed by Hearsmith"));
        let mut worker = Worker::new(link, media, preferences);
        worker.start();
        loop {
            let message = match worker.next_deadline() {
                Some(deadline) => inbox.recv_timeout(deadline.saturating_duration_since(Instant::now())),
                None => inbox.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            let running = match message {
                Ok(input) => worker.handle(input, Instant::now()),
                Err(RecvTimeoutError::Timeout) => {
                    worker.tick(Instant::now());
                    true
                }
                Err(RecvTimeoutError::Disconnected) => worker.handle(Input::Shutdown, Instant::now()),
            };
            if worker.take_changed() {
                board.set(&key, worker.status().clone());
            }
            if !running {
                break;
            }
        }
        for driver in [&events, &signals, &pcm] {
            driver.cancel();
        }
        let _ = reader_events.join();
        let _ = reader_signals.join();
        let _ = reader_pcm.join();
        board.remove(&key);
        log(&format!("{key}: stopped"));
        let _ = service.send(Msg::Exited(address));
    });
    Ok(Device { input, join })
}

fn pcm_loop(address: u64, driver: &Driver, media: &Media) {
    let _mmcss = Mmcss::enter();
    // 40 ms at 48 kHz stereo 16-bit.
    let mut bytes = vec![0u8; 48 * 4 * 40];
    let mut pcm: Vec<i16> = Vec::with_capacity(bytes.len() / 2);
    let mut packets = Vec::new();
    let mut send_errors = 0u32;
    while media.wait_playing() {
        let n = match driver.read_pcm(address, &mut bytes) {
            Ok(n) => n,
            Err(_) => break,
        };
        if n == 0 {
            // Playback just stopped; the worker clears `playing` shortly.
            thread::yield_now();
            continue;
        }
        pcm.clear();
        pcm.extend(bytes[..n].as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)));
        if let Err(e) = media.encode(&pcm, &mut packets) {
            log(&format!("{}: encoder: {e}", format_address(address)));
        }
        for packet in packets.drain(..) {
            if let Err(e) = driver.send(address, CHANNEL_MEDIA, &packet) {
                send_errors += 1;
                if send_errors.is_power_of_two() {
                    log(&format!("{}: media send failed ({send_errors}x): {e}", format_address(address)));
                }
            }
        }
    }
}

/// Real-time audio priority (MMCSS "Pro Audio") for the PCM thread.
struct Mmcss(windows::Win32::Foundation::HANDLE);

impl Mmcss {
    fn enter() -> Option<Self> {
        let mut index = 0u32;
        // SAFETY: constant task name, valid out pointer.
        unsafe {
            windows::Win32::System::Threading::AvSetMmThreadCharacteristicsW(windows_core::w!("Pro Audio"), &mut index)
        }
        .ok()
        .map(Self)
    }
}

impl Drop for Mmcss {
    fn drop(&mut self) {
        // SAFETY: handle from AvSetMmThreadCharacteristicsW.
        unsafe {
            let _ = windows::Win32::System::Threading::AvRevertMmThreadCharacteristics(self.0);
        }
    }
}
