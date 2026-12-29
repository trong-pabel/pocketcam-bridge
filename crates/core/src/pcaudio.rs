//! What the PC plays, captured and packaged for the phone: Opus for WebRTC, PCM for the TLS path.
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use bytes::Bytes;
use tokio::sync::mpsc;

use crate::audio::{self, Com, Meter, RATE};

pub enum Sink {
    /// 10 ms Opus packets with their time in 48 kHz samples.
    Opus(mpsc::Sender<(u64, Bytes)>),
    /// 20 ms of interleaved stereo 16-bit little-endian PCM.
    Pcm(mpsc::Sender<Bytes>),
}

#[derive(Default)]
pub struct PcShared {
    pub meter: Meter,
    pub muted: AtomicBool,
    pub volume: Mutex<f32>,
    /// The phone's own volume, applied here: iOS gives pages no volume control.
    pub phone_volume: Mutex<f32>,
    pub kbps: AtomicU32,
    pub bytes: AtomicU64,
    pub dropped: AtomicU64,
    pub device: Mutex<String>,
    pub error: Mutex<Option<String>>,
    /// The endpoint being captured, for muting the speakers.
    pub device_id: Mutex<String>,
}

pub struct PcAudio {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// Silence longer than this is not sent.
const HANGOVER: Duration = Duration::from_millis(300);

impl PcAudio {
    pub fn start(device: String, shared: Arc<PcShared>, sink: Sink) -> Result<Self, String> {
        let mut enc = opus::Encoder::new(RATE, opus::Channels::Stereo, opus::Application::LowDelay).map_err(|e| e.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let thread = std::thread::Builder::new()
            .name("pc-audio".into())
            .spawn(move || {
                let _com = Com::new();
                let block = if matches!(sink, Sink::Opus(_)) { 480 } else { 960 } * 2;
                let mut pending: Vec<f32> = Vec::with_capacity(block * 8);
                let mut packet = [0u8; 1500];
                let start = Instant::now();
                let mut time = 0u64; // samples since start
                let mut loud_at = Instant::now();
                let mut kbps = 0;
                while !s.load(Ordering::Relaxed) {
                    let r = audio::capture_loopback(
                        &device,
                        &s,
                        |id, name| {
                            // Everything sent into the cable is the phone's own microphone.
                            if audio::is_cable(name) {
                                return Err(format!("\"{name}\" carries the phone's microphone. Choose your speakers or headphones as the PC audio source."));
                            }
                            *shared.device.lock().unwrap() = name.into();
                            *shared.device_id.lock().unwrap() = id.into();
                            *shared.error.lock().unwrap() = None;
                            tracing::info!("pc audio: capturing");
                            Ok(())
                        },
                        |samples| {
                            pending.extend_from_slice(samples);
                            let mut used = 0;
                            let gain = if shared.muted.load(Ordering::Relaxed) {
                                0.0
                            } else {
                                *shared.volume.lock().unwrap() * *shared.phone_volume.lock().unwrap()
                            };
                            while pending.len() - used >= block {
                                let b = &mut pending[used..used + block];
                                used += block;
                                for v in b.iter_mut() {
                                    *v = (*v * gain).clamp(-1.0, 1.0);
                                }
                                shared.meter.observe(b);
                                if b.iter().any(|v| v.abs() > 1e-4) {
                                    loud_at = Instant::now();
                                }
                                // After a pause the clock has moved on; the media time follows it.
                                let now = start.elapsed().as_micros() as u64 * RATE as u64 / 1_000_000;
                                if now > time + RATE as u64 / 5 {
                                    time = now;
                                }
                                let t = time;
                                time += block as u64 / 2;
                                if loud_at.elapsed() > HANGOVER {
                                    continue;
                                }
                                let sent = match &sink {
                                    Sink::Opus(tx) => {
                                        let want = shared.kbps.load(Ordering::Relaxed);
                                        if want != kbps {
                                            kbps = want;
                                            let _ = enc.set_bitrate(opus::Bitrate::Bits(kbps as i32 * 1000));
                                        }
                                        match enc.encode_float(b, &mut packet) {
                                            Ok(n) => {
                                                shared.bytes.fetch_add(n as u64, Ordering::Relaxed);
                                                tx.try_send((t, Bytes::copy_from_slice(&packet[..n]))).is_ok()
                                            }
                                            Err(_) => false,
                                        }
                                    }
                                    Sink::Pcm(tx) => {
                                        let v: Vec<u8> = b.iter().flat_map(|s| ((s * 32767.0) as i16).to_le_bytes()).collect();
                                        shared.bytes.fetch_add(v.len() as u64, Ordering::Relaxed);
                                        tx.try_send(v.into()).is_ok()
                                    }
                                };
                                if !sent {
                                    shared.dropped.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                            pending.drain(..used);
                        },
                    );
                    if let Err(why) = r {
                        tracing::warn!("pc audio: {why}");
                        *shared.error.lock().unwrap() = Some(why);
                        // Device gone or refused: look again, but not in a busy loop.
                        for _ in 0..10 {
                            if s.load(Ordering::Relaxed) {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(100));
                        }
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { stop, thread: Some(thread) })
    }
}

impl Drop for PcAudio {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
