//! The phone's microphone: Opus or PCM in, a virtual cable out.
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::audio::{self, Com, Meter, RATE};

const BASE_MS: f32 = 30.0;
const MAX_TARGET_MS: f32 = 150.0;

/// Joins two clocks: the phone's audio goes in at its own pace, the sound card takes it out at another.
/// Plays a touch faster or slower to hold the buffer near its target, and raises the target after a gap.
pub struct DriftBuffer {
    q: VecDeque<f32>,
    in_rate: f32,
    pos: f32,
    target_ms: f32,
    level: f32, // smoothed fill, in input samples
    trim: f32,  // the clocks' learned difference
    primed: bool,
    pub underruns: u64,
}

impl DriftBuffer {
    pub fn new(in_rate: u32) -> Self {
        Self { q: VecDeque::new(), in_rate: in_rate as f32, pos: 0.0, target_ms: BASE_MS, level: 0.0, trim: 0.0, primed: false, underruns: 0 }
    }

    fn target(&self) -> f32 {
        self.target_ms / 1000.0 * self.in_rate
    }

    pub fn push(&mut self, samples: &[f32]) {
        self.q.extend(samples);
        // A burst after a stall: skip ahead rather than stay late.
        let max = (self.target() * 4.0) as usize;
        if self.q.len() > max {
            self.q.drain(..self.q.len() - self.target() as usize);
            self.level = self.target();
        }
    }

    pub fn pull(&mut self, out: &mut [f32]) {
        let target = self.target();
        if !self.primed {
            if (self.q.len() as f32) < target {
                out.fill(0.0);
                return;
            }
            self.primed = true;
            self.level = self.q.len() as f32;
        }
        self.level += (self.q.len() as f32 - self.level) * 0.02;
        let err = ((self.level - target) / target).clamp(-1.0, 1.0);
        self.trim = (self.trim + err * 1e-4).clamp(-0.03, 0.03);
        let speed = 1.0 + self.trim + err * 0.03;
        let step = self.in_rate / RATE as f32 * speed;
        for (i, o) in out.iter_mut().enumerate() {
            if self.q.len() < 2 {
                out[i..].fill(0.0);
                self.primed = false;
                self.underruns += 1;
                self.target_ms = (self.target_ms * 1.3).min(MAX_TARGET_MS);
                return;
            }
            *o = self.q[0] + (self.q[1] - self.q[0]) * self.pos;
            self.pos += step;
            while self.pos >= 1.0 && self.q.len() > 1 {
                self.q.pop_front();
                self.pos -= 1.0;
            }
        }
        // Back to a short delay within a minute of quiet running.
        self.target_ms = (self.target_ms - 0.002 * out.len() as f32 / 48.0).max(BASE_MS);
    }

    pub fn buffered_ms(&self) -> f32 {
        self.q.len() as f32 / self.in_rate * 1000.0
    }
}

pub struct Mic {
    buf: Arc<Mutex<DriftBuffer>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    decoder: opus::Decoder,
    last_seq: Option<u64>,
    scratch: Vec<f32>,
    pub device: Option<String>,
}

/// Shared with the UI and settings, and outlives any one stream.
#[derive(Default)]
pub struct MicShared {
    pub meter: Meter,
    pub bytes: AtomicU64,
    pub muted: AtomicBool,
    pub volume: Mutex<f32>,
    pub error: Mutex<Option<String>>,
}

impl Mic {
    /// `cable`: where to play; never a real speaker. Without one the phone is still heard and metered.
    pub fn start(cable: Option<&audio::Device>, shared: Arc<MicShared>) -> Result<Self, String> {
        debug_assert!(cable.is_none_or(|d| d.cable));
        let buf = Arc::new(Mutex::new(DriftBuffer::new(RATE)));
        let stop = Arc::new(AtomicBool::new(false));
        let output = |id: String| {
            let (b, s) = (buf.clone(), stop.clone());
            std::thread::Builder::new().name("mic-out".into()).spawn(move || {
                let _com = Com::new();
                while !s.load(Ordering::Relaxed) {
                    let r = audio::play(&id, &s, |out| b.lock().unwrap().pull(out));
                    *shared.error.lock().unwrap() = r.err().map(|e| {
                        tracing::warn!("mic: playback stopped: {e}");
                        format!("The virtual cable stopped: {}", e.message())
                    });
                    if !s.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_secs(1)); // unplugged or reconfigured: try again
                    }
                }
            })
        };
        let thread = cable.map(|d| output(d.id.clone())).transpose().map_err(|e| e.to_string())?;
        Ok(Self {
            buf,
            stop,
            thread,
            decoder: opus::Decoder::new(RATE, opus::Channels::Mono).map_err(|e| e.to_string())?,
            last_seq: None,
            scratch: vec![0.0; 5760], // 120 ms, the longest Opus packet
            device: cable.map(|d| d.name.clone()),
        })
    }

    pub fn opus(&mut self, seq: u64, packet: &[u8], shared: &MicShared) {
        // Up to three lost packets are concealed; anything longer is a real gap.
        let lost = self.last_seq.map_or(0, |l| seq.saturating_sub(l + 1));
        self.last_seq = Some(seq);
        if (1..=3).contains(&lost) {
            let n = self.decoder.get_last_packet_duration().unwrap_or(960) as usize;
            for _ in 0..lost {
                if let Ok(n) = self.decoder.decode_float(&[], &mut self.scratch[..n.min(5760)], false) {
                    self.deliver(n, shared);
                }
            }
        }
        match self.decoder.decode_float(packet, &mut self.scratch, false) {
            Ok(n) => self.deliver(n, shared),
            Err(e) => tracing::debug!("mic: bad packet: {e}"),
        }
    }

    pub fn pcm(&mut self, rate: u32, bytes: &[u8], shared: &MicShared) {
        if !(8000..=96000).contains(&rate) || bytes.len() > 2 * 5760 {
            return;
        }
        {
            let mut b = self.buf.lock().unwrap();
            if b.in_rate != rate as f32 {
                *b = DriftBuffer::new(rate);
            }
        }
        let n = bytes.len() / 2;
        for (o, c) in self.scratch.iter_mut().zip(bytes.as_chunks::<2>().0) {
            *o = i16::from_le_bytes(*c) as f32 / 32768.0;
        }
        self.deliver(n, shared);
    }

    fn deliver(&mut self, n: usize, shared: &MicShared) {
        let gain = if shared.muted.load(Ordering::Relaxed) { 0.0 } else { *shared.volume.lock().unwrap() };
        for s in &mut self.scratch[..n] {
            *s = (*s * gain).clamp(-1.0, 1.0);
        }
        shared.meter.observe(&self.scratch[..n]);
        self.buf.lock().unwrap().push(&self.scratch[..n]);
    }

    pub fn status(&self) -> (f32, u64) {
        let b = self.buf.lock().unwrap();
        (b.buffered_ms(), b.underruns)
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 60 s of 20 ms packets from a clock that is `drift` off, pulled in 10 ms blocks.
    fn run(rate: u32, drift: f32) -> DriftBuffer {
        let mut b = DriftBuffer::new(rate);
        let (mut owed, mut out) = (0.0f32, [0.0; 480]);
        let packet = vec![0.25; rate as usize / 50];
        for _ in 0..6000 {
            owed += rate as f32 / 100.0 * drift;
            while owed >= packet.len() as f32 {
                b.push(&packet);
                owed -= packet.len() as f32;
            }
            b.pull(&mut out);
        }
        b
    }

    #[test]
    fn clock_drift_never_drains_or_grows_the_buffer() {
        // 2.6 % slow is what OmniCam measured on iPhones.
        for (rate, drift) in [(48000, 1.0), (48000, 1.005), (48000, 0.995), (44100, 1.0), (48000, 0.974)] {
            let b = run(rate, drift);
            assert!(b.underruns <= 3, "{rate} {drift}: {} underruns", b.underruns);
            assert!(b.buffered_ms() < 120.0, "{rate} {drift}: {} ms", b.buffered_ms());
        }
    }

    #[test]
    fn a_burst_is_cut_back_to_the_target() {
        let mut b = DriftBuffer::new(48000);
        b.push(&vec![0.0; 48000]);
        assert!(b.buffered_ms() <= BASE_MS + 1.0);
    }

    #[test]
    fn silence_until_primed() {
        let mut b = DriftBuffer::new(48000);
        b.push(&[1.0; 480]);
        let mut out = [9.0; 480];
        b.pull(&mut out);
        assert!(out.iter().all(|&s| s == 0.0) && b.underruns == 0);
    }
}
