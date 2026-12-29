//! PocketCam Bridge's engine: everything but the desktop window.
pub mod audio;
pub mod cert;
mod decode;
mod mic;
pub mod net;
pub mod pairing;
mod pcaudio;
mod peer;
mod server;
pub mod settings;
pub mod sys;
mod video;

use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::{Duration, Instant};

use axum_server::tls_rustls::RustlsConfig;
use bytes::Bytes;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::task::AbortHandle;

use mic::{Mic, MicShared};
use pairing::{Budget, Pairing};
use pcaudio::{PcAudio, PcShared, Sink};
use replay_vcam::Camera;
use settings::Settings;
use video::VideoIn;

const APPROVE_WITHIN: Duration = Duration::from_secs(60);
/// With nobody watching for this long, the phone drops to a few frames a second to save its battery.
const IDLE_AFTER: Duration = Duration::from_secs(5);
/// The phone answers a ping every two seconds. One that left without a word is let go after this.
const SILENT_AFTER: Duration = Duration::from_secs(10);

struct Pending {
    id: u64,
    name: String,
    ip: IpAddr,
    answer: oneshot::Sender<bool>,
}

struct Peer {
    id: u64,
    name: String,
    ip: IpAddr,
    since: Instant,
    heard: Instant,
    ctl: mpsc::Sender<Value>,
    kick: Arc<Notify>,
    pcm: mpsc::Sender<Bytes>,
    opus: Option<mpsc::Sender<(u64, Bytes)>>,
    rtc: Option<AbortHandle>,
    camera: bool,
    mic: bool,
    /// How PC audio travels while the phone listens: "rtc" or "link".
    listen: Option<&'static str>,
    /// Last thing the phone said about itself, by message type.
    info: serde_json::Map<String, Value>,
    idle: bool,
}

impl Drop for Peer {
    fn drop(&mut self) {
        if let Some(t) = self.rtc.take() {
            t.abort();
        }
        self.kick.notify_one();
    }
}

/// Counters at the last look, to turn totals into rates.
struct Rates {
    at: Instant,
    totals: [u64; 4],
    fps: f32,
    video_kbps: f32,
    mic_kbps: f32,
    audio_kbps: f32,
    usage: sys::Usage,
    cpu: f32,
    ram_mb: f32,
}

pub struct Engine {
    dir: PathBuf,
    settings: RwLock<Settings>,
    pub(crate) pairing: Mutex<Pairing>,
    pub(crate) budget: Mutex<Budget>,
    pending: Mutex<Option<Pending>>,
    peer: Mutex<Option<Peer>>,
    next_id: AtomicU64,

    camera: Arc<Camera>,
    /// What the camera output runs at: width, height, fps; None while it is off.
    output: Mutex<Option<(u32, u32, u32)>>,
    camera_error: Mutex<Option<String>>,
    pub(crate) video: VideoIn,
    preview_asked: Mutex<Option<Instant>>,
    watched: Mutex<Instant>,

    mic: Mutex<Option<Mic>>,
    mic_shared: Arc<MicShared>,
    pc: Mutex<Option<PcAudio>>,
    pc_shared: Arc<PcShared>,

    port: AtomicU16,
    server_error: Mutex<Option<String>>,
    tls: RustlsConfig,
    fingerprint: Mutex<String>,
    /// Addresses the certificate was last checked against.
    addresses: Mutex<Vec<std::net::Ipv4Addr>>,
    rtt_us: AtomicU32,
    loss_ppm: AtomicU32,
    rejected: Mutex<Option<(String, Instant)>>,
    /// Lines the phone may add to the log.
    phone_log: Mutex<Budget>,
    /// What was last logged about the camera output: an app reads it, it shows the placeholder.
    output_seen: Mutex<(bool, bool)>,
    rates: Mutex<Rates>,
    stopping: AtomicBool,
    born: Instant,
    attention: Box<dyn Fn() + Send + Sync>,
}

fn tls_config(t: &cert::Tls) -> Result<(Arc<rustls::ServerConfig>, String), String> {
    let cert = CertificateDer::from_pem_slice(t.cert.as_bytes()).map_err(|e| e.to_string())?;
    let key = PrivateKeyDer::from_pem_slice(t.key.as_bytes()).map_err(|e| e.to_string())?;
    let print = sha256_hex(&cert);
    let mut c = rustls::ServerConfig::builder_with_provider(Arc::new(crypto()))
        .with_safe_default_protocol_versions()
        .and_then(|b| b.with_no_client_auth().with_single_cert(vec![cert], key))
        .map_err(|e| e.to_string())?;
    c.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok((Arc::new(c), print))
}

/// ring rather than aws-lc: it builds with MSVC alone. What it lacks is post-quantum key exchange, which
/// a connection inside the home network does without.
#[allow(deprecated)]
fn crypto() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

fn sha256_hex(data: &[u8]) -> String {
    let hash = crypto()
        .cipher_suites
        .iter()
        .find_map(|s| s.tls13().filter(|t| t.common.hash_provider.output_len() == 32).map(|t| t.common.hash_provider.hash(data)))
        .expect("ring has SHA-256");
    hash.as_ref().iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

impl Engine {
    /// Must run inside a tokio runtime. `attention` is called when a person has to decide something.
    pub async fn start(dir: &Path, attention: impl Fn() + Send + Sync + 'static) -> Result<Arc<Self>, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let settings = Settings::load(&dir.join("settings.json"));
        let ips: Vec<_> = net::adapters().iter().map(|a| a.ip).collect();
        let (tls, print) = tls_config(&cert::load_or_create(&dir.join("certificate.json"), &ips)?)?;
        let now = Instant::now();
        let camera = Arc::new(Camera::new());
        let engine = Arc::new(Self {
            dir: dir.into(),
            pairing: Mutex::new(Pairing::new(now)),
            budget: Mutex::new(Budget::new(10, Duration::from_secs(60))),
            pending: Mutex::default(),
            peer: Mutex::default(),
            next_id: AtomicU64::new(1),
            video: VideoIn::new(camera.clone()),
            camera,
            output: Mutex::default(),
            camera_error: Mutex::default(),
            preview_asked: Mutex::default(),
            watched: Mutex::new(now),
            mic: Mutex::default(),
            mic_shared: Arc::default(),
            pc: Mutex::default(),
            pc_shared: Arc::default(),
            port: AtomicU16::new(0),
            server_error: Mutex::default(),
            tls: RustlsConfig::from_config(tls),
            fingerprint: Mutex::new(print),
            addresses: Mutex::new(ips),
            rtt_us: AtomicU32::new(0),
            loss_ppm: AtomicU32::new(0),
            rejected: Mutex::default(),
            phone_log: Mutex::new(Budget::new(60, Duration::from_secs(60))),
            output_seen: Mutex::new((false, true)),
            rates: Mutex::new(Rates { at: now, totals: [0; 4], fps: 0.0, video_kbps: 0.0, mic_kbps: 0.0, audio_kbps: 0.0, usage: sys::Usage::new(), cpu: 0.0, ram_mb: 0.0 }),
            stopping: AtomicBool::new(false),
            born: now,
            attention: Box::new(attention),
            settings: RwLock::new(settings),
        });
        *engine.pc_shared.phone_volume.lock().unwrap() = 1.0;
        engine.apply_live_settings();
        engine.apply_output(true);
        if let Err(e) = engine.listen_on(engine.settings().port) {
            tracing::error!("server: {e}");
            *engine.server_error.lock().unwrap() = Some(e);
        }
        let weak = Arc::downgrade(&engine);
        std::thread::Builder::new().name("housekeeping".into()).spawn(move || housekeeping(weak)).map_err(|e| e.to_string())?;
        Ok(engine)
    }

    fn listen_on(self: &Arc<Self>, port: u16) -> Result<(), String> {
        let ip = if net::local_only() { std::net::Ipv4Addr::LOCALHOST } else { std::net::Ipv4Addr::UNSPECIFIED };
        let bind = |p| std::net::TcpListener::bind((ip, p));
        let l = bind(port)
            .or_else(|e| {
                tracing::warn!("server: port {port} is taken ({e}), using another");
                bind(0)
            })
            .map_err(|e| format!("no network port available: {e}"))?;
        l.set_nonblocking(true).map_err(|e| e.to_string())?;
        self.port.store(l.local_addr().map_err(|e| e.to_string())?.port(), Relaxed);
        let mut server = axum_server::from_tcp_rustls(l, self.tls.clone()).map_err(|e| e.to_string())?;
        // Connections that open and then say nothing are dropped.
        server.http_builder().http1().timer(hyper_util::rt::TokioTimer::new()).header_read_timeout(Duration::from_secs(10));
        let app = server::router(self.clone()).into_make_service_with_connect_info::<SocketAddr>();
        tokio::spawn(async move {
            if let Err(e) = server.serve(app).await {
                tracing::error!("server: stopped: {e}");
            }
        });
        Ok(())
    }

    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }

    /// Merges `patch` into the settings, saves them and applies what changed.
    pub fn update_settings(&self, patch: Value) -> Result<Settings, String> {
        let old = self.settings();
        let mut v = serde_json::to_value(&old).map_err(|e| e.to_string())?;
        let before = v.clone();
        let (Some(v_map), Value::Object(p)) = (v.as_object_mut(), patch) else { return Err("not an object".into()) };
        for (k, val) in p {
            if k == "muted_device" || !v_map.contains_key(&k) {
                return Err(format!("unknown setting {k}"));
            }
            v_map.insert(k, val);
        }
        let new = serde_json::from_value::<Settings>(v).map_err(|e| e.to_string())?.sanitized();
        if new == old {
            return Ok(new);
        }
        let after = serde_json::to_value(&new).map_err(|e| e.to_string())?;
        let changed: Vec<_> = after.as_object().into_iter().flatten().filter(|(k, v)| before[k.as_str()] != **v).map(|(k, _)| k.as_str()).collect();
        tracing::info!("settings: changed {}", changed.join(", "));
        *self.settings.write().unwrap() = new.clone();
        new.save(&self.dir.join("settings.json"));
        self.apply_live_settings();
        if !new.camera_enabled && old.camera_enabled {
            self.video.stop(true);
            self.command(json!({ "camera": false }));
        }
        // An app that reads the camera loses it when the size changes: only for the settings that are about its shape.
        let shape = |s: &Settings| (s.camera_enabled, s.output.clone(), s.orientation.clone(), s.output_fps);
        self.apply_output(shape(&new) != shape(&old));
        if new.hardware_decode != old.hardware_decode {
            self.video.stop(false); // the next frame starts the other decoder
        }
        if new.mic_device != old.mic_device && self.mic.lock().unwrap().is_some() {
            self.start_mic();
        }
        if new.audio_device != old.audio_device {
            self.start_pc_audio();
        }
        self.tell_settings();
        Ok(new)
    }

    fn apply_live_settings(&self) {
        let s = self.settings();
        self.camera.transform(s.mirror, s.rotation, s.fill);
        self.mic_shared.muted.store(s.mic_muted, Relaxed);
        *self.mic_shared.volume.lock().unwrap() = s.mic_volume;
        self.pc_shared.muted.store(s.audio_muted, Relaxed);
        *self.pc_shared.volume.lock().unwrap() = s.audio_volume;
        self.pc_shared.kbps.store(s.audio_kbps, Relaxed);
    }

    /// Brings the virtual camera to the wanted size. Apps agree on a size once, so while one is
    /// reading, only a change the user made (`force`) restarts it.
    fn apply_output(&self, force: bool) {
        let s = self.settings();
        let mut out = self.output.lock().unwrap();
        if !s.camera_enabled {
            if out.take().is_some() {
                self.camera.stop();
            }
            return;
        }
        let (w, h) = (self.video.stats.width.load(Relaxed), self.video.stats.height.load(Relaxed));
        let turned = s.rotation % 180 == 90;
        let portrait = match (w, out.as_ref()) {
            (0, Some((ow, oh, _))) if s.orientation == "auto" => oh > ow, // no picture: stay
            (0, _) => false,
            _ => (h > w) != turned,
        };
        let (w, h) = s.output_size(portrait);
        let want = (w, h, s.output_fps);
        if *out == Some(want) || (out.is_some() && !force && self.camera.stats().consumers > 0) {
            return;
        }
        let r = self.camera.start(w, h, s.output_fps);
        let mut error = self.camera_error.lock().unwrap();
        match &r {
            Ok(()) => tracing::info!("camera output: {w}x{h} at {} fps, was {:?}, {}", s.output_fps, *out, if force { "by a setting" } else { "to fit the phone" }),
            Err(e) if error.as_ref() != Some(e) => tracing::warn!("camera output: {e}"), // tried again every second
            Err(_) => {}
        }
        *out = r.is_ok().then_some(want);
        *error = r.err();
    }

    // --- pairing ------------------------------------------------------------------------------

    /// Asks the person at the PC. Err when another phone is already waiting for an answer.
    pub(crate) async fn approve(&self, name: &str, ip: IpAddr) -> Result<bool, &'static str> {
        if !self.settings().require_approval {
            return Ok(true);
        }
        let (tx, rx) = oneshot::channel();
        {
            let mut p = self.pending.lock().unwrap();
            if p.as_ref().is_some_and(|p| !p.answer.is_closed()) {
                return Err("busy");
            }
            *p = Some(Pending { id: self.next_id.fetch_add(1, Relaxed), name: name.into(), ip, answer: tx });
        }
        (self.attention)();
        Ok(matches!(tokio::time::timeout(APPROVE_WITHIN, rx).await, Ok(Ok(true))))
    }

    /// `id` from the snapshot: an answer meant for one phone must never let in the next.
    pub fn answer_pairing(&self, id: u64, allow: bool) {
        if let Some(p) = self.pending.lock().unwrap().take_if(|p| p.id == id) {
            let _ = p.answer.send(allow);
        }
    }

    pub fn new_code(&self) {
        self.pairing.lock().unwrap().renew_token(Instant::now());
    }

    /// Ends the phone's session for good; it has to scan a new code.
    pub fn disconnect(&self) {
        {
            let mut p = self.pairing.lock().unwrap();
            p.end_session();
            p.renew_token(Instant::now());
        }
        let id = self.peer.lock().unwrap().as_ref().map(|p| {
            let _ = p.ctl.try_send(json!({ "t": "bye" }));
            p.id
        });
        if let Some(id) = id {
            self.detach(id, true);
        }
    }

    pub(crate) fn rejected(&self, why: &str) {
        let mut r = self.rejected.lock().unwrap();
        // One log line every few seconds: a device that keeps trying must not fill the disk.
        if r.as_ref().is_none_or(|(_, at)| at.elapsed() > Duration::from_secs(5)) {
            tracing::warn!("security: refused a connection: {why}");
        }
        *r = Some((why.into(), Instant::now()));
    }

    // --- the connected phone --------------------------------------------------------------------

    pub(crate) fn attach(&self, name: String, ip: IpAddr, ctl: mpsc::Sender<Value>, pcm: mpsc::Sender<Bytes>, kick: Arc<Notify>) -> u64 {
        let id = self.next_id.fetch_add(1, Relaxed);
        tracing::info!("phone connected");
        let old = self.peer.lock().unwrap().replace(Peer {
            id, name, ip, since: Instant::now(), heard: Instant::now(), ctl, kick, pcm, opus: None, rtc: None,
            camera: false, mic: false, listen: None, info: Default::default(), idle: false,
        });
        if old.is_some() {
            self.stop_media(false);
        }
        self.tell_settings();
        id
    }

    /// `hide`: someone chose to end it, so apps must not go on showing the last picture.
    pub(crate) fn detach(&self, id: u64, hide: bool) {
        let gone = {
            let mut p = self.peer.lock().unwrap();
            if p.as_ref().is_some_and(|p| p.id == id) { p.take() } else { None }
        };
        if gone.is_some() {
            tracing::info!("phone disconnected");
            self.stop_media(hide);
        }
    }

    fn stop_media(&self, hide: bool) {
        self.video.stop(hide);
        *self.mic.lock().unwrap() = None;
        *self.pc.lock().unwrap() = None;
        self.rtt_us.store(0, Relaxed);
        self.loss_ppm.store(0, Relaxed);
    }

    /// Runs `f` on the peer if it is still the one with this id.
    fn with_peer<R>(&self, id: u64, f: impl FnOnce(&mut Peer) -> R) -> Option<R> {
        self.peer.lock().unwrap().as_mut().filter(|p| p.id == id).map(f)
    }

    /// Notes a sign of life. False when this phone is no longer the connected one.
    pub(crate) fn heard(&self, id: u64) -> bool {
        self.with_peer(id, |p| p.heard = Instant::now()).is_some()
    }

    pub(crate) fn ctl(&self, id: u64) -> Option<mpsc::Sender<Value>> {
        self.with_peer(id, |p| p.ctl.clone())
    }

    /// Milliseconds since the engine started, for round trips.
    pub(crate) fn clock_ms(&self) -> u64 {
        self.born.elapsed().as_millis() as u64
    }

    fn tell(&self, v: Value) {
        if let Some(p) = &*self.peer.lock().unwrap() {
            let _ = p.ctl.try_send(v);
        }
    }

    fn tell_settings(&self) {
        let s = self.settings();
        self.tell(json!({ "t": "settings", "pc": std::env::var("COMPUTERNAME").unwrap_or_default(), "camera": s.camera_enabled,
            "echo": s.mic_echo, "audioMode": s.audio_mode, "bufferMs": s.audio_buffer_ms }));
    }

    /// A control from the desktop window: camera, mic, listen, facing, preset, torch, zoom.
    pub fn command(&self, mut v: Value) {
        if v.is_object() {
            v["t"] = "cmd".into();
            self.tell(v);
        }
    }

    pub(crate) fn rtc_started(&self, id: u64, opus: mpsc::Sender<(u64, Bytes)>, task: AbortHandle) {
        let t = task.clone();
        let ok = self.with_peer(id, |p| {
            p.opus = Some(opus);
            if let Some(old) = p.rtc.replace(t) {
                old.abort();
            }
            p.listen == Some("rtc")
        });
        match ok {
            None => task.abort(),
            Some(true) => self.start_pc_audio(), // move the running capture to the new connection
            Some(false) => {}
        }
    }

    pub(crate) async fn phone_says(self: &Arc<Self>, id: u64, v: Value) {
        let e = self.clone();
        // Opening and closing audio devices blocks for tens of milliseconds.
        let _ = tokio::task::spawn_blocking(move || {
            let _com = audio::Com::new();
            e.handle(id, v);
        })
        .await;
    }

    fn handle(&self, id: u64, v: Value) {
        match v["t"].as_str().unwrap_or("") {
            "sources" => {
                let (camera, mic) = (v["camera"] == true && self.settings().camera_enabled, v["mic"] == true);
                let Some((was_camera, was_mic)) = self.with_peer(id, |p| {
                    let was = (p.camera, p.mic);
                    (p.camera, p.mic, p.idle) = (camera, mic, false);
                    was
                }) else { return };
                if was_camera && !camera {
                    self.video.stop(true);
                }
                if camera && !was_camera {
                    *self.watched.lock().unwrap() = Instant::now();
                }
                if mic && !was_mic {
                    self.start_mic();
                } else if !mic {
                    *self.mic.lock().unwrap() = None;
                }
            }
            "listen" => {
                let via = match (v["on"] == true, v["via"].as_str()) {
                    (true, Some("rtc")) => Some("rtc"),
                    (true, _) => Some("link"),
                    _ => None,
                };
                // The phone repeats itself; a running capture must not stutter for that.
                if self.with_peer(id, |p| std::mem::replace(&mut p.listen, via)).is_some_and(|was| was != via) {
                    self.start_pc_audio();
                }
            }
            "volume" => {
                if let Some(x) = v["v"].as_f64() {
                    *self.pc_shared.phone_volume.lock().unwrap() = x.clamp(0.0, 1.0) as f32;
                }
            }
            "log" => {
                let ip = self.with_peer(id, |p| p.ip);
                if ip.is_some_and(|ip| self.phone_log.lock().unwrap().allow(ip, Instant::now())) {
                    // One short line, whatever the phone sent.
                    let text: String = v["text"].as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(160).collect();
                    tracing::info!("phone: {text} ({} ms ago)", v["ago"].as_u64().unwrap_or(0));
                }
            }
            kind @ ("track" | "caps" | "stats" | "problem") => {
                let kind = kind.to_owned();
                self.with_peer(id, |p| p.info.insert(kind, v));
            }
            _ => {}
        }
    }

    fn start_mic(&self) {
        let _com = audio::Com::new();
        let mut slot = self.mic.lock().unwrap();
        *slot = None; // closes the old one first
        let want = self.settings().mic_device;
        let cables: Vec<_> = audio::outputs().unwrap_or_default().into_iter().filter(|d| d.cable).collect();
        let cable = cables.iter().find(|d| d.id == want).or(cables.first());
        *self.mic_shared.error.lock().unwrap() =
            cable.is_none().then(|| "No virtual cable found. Install VB-CABLE to use the phone's microphone in other apps.".into());
        match Mic::start(cable, self.mic_shared.clone()) {
            Ok(m) => *slot = Some(m),
            Err(e) => {
                tracing::warn!("mic: {e}");
                *self.mic_shared.error.lock().unwrap() = Some(e);
            }
        }
    }

    /// Starts, restarts or stops the capture, depending on whether the phone listens.
    fn start_pc_audio(&self) {
        let mut slot = self.pc.lock().unwrap();
        *slot = None;
        *self.pc_shared.error.lock().unwrap() = None;
        let sink = match &*self.peer.lock().unwrap() {
            Some(p) => match (p.listen, &p.opus) {
                (Some("rtc"), Some(o)) => Sink::Opus(o.clone()),
                (Some("link"), _) => Sink::Pcm(p.pcm.clone()),
                _ => return,
            },
            None => return,
        };
        match PcAudio::start(self.settings().audio_device, self.pc_shared.clone(), sink) {
            Ok(a) => *slot = Some(a),
            Err(e) => *self.pc_shared.error.lock().unwrap() = Some(e),
        }
    }

    // --- media in ---------------------------------------------------------------------------------

    pub(crate) fn video_unit(&self, data: Arc<[u8]>, key: bool, intact: bool) {
        if self.peer.lock().unwrap().as_ref().is_some_and(|p| p.camera) {
            let hw = self.settings.read().unwrap().hardware_decode;
            self.video.push(data, key, intact, hw);
        }
    }

    pub(crate) fn mic_opus(&self, seq: u64, packet: &[u8]) {
        if let Some(m) = &mut *self.mic.lock().unwrap() {
            self.mic_shared.bytes.fetch_add(packet.len() as u64, Relaxed);
            m.opus(seq, packet, &self.mic_shared);
        }
    }

    /// The TLS path's messages, in OmniCam's layout: a kind byte (0 delta frame, 1 key frame, 2 audio),
    /// a big-endian f64 (capture time, or the sample rate for audio), then the payload.
    pub(crate) fn link_media(&self, id: u64, m: &[u8]) {
        if m.len() < 10 || self.with_peer(id, |_| ()).is_none() {
            return;
        }
        let body = &m[9..];
        match m[0] {
            k @ (0 | 1) => self.video_unit(body.into(), k == 1, true),
            2 => {
                if let Some(mic) = &mut *self.mic.lock().unwrap() {
                    self.mic_shared.bytes.fetch_add(body.len() as u64, Relaxed);
                    let rate = f64::from_be_bytes(m[1..9].try_into().expect("eight bytes"));
                    mic.pcm(rate as u32, body, &self.mic_shared);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn link_quality(&self, rtt: Option<Duration>, loss: Option<f32>) {
        if let Some(r) = rtt {
            self.rtt_us.store(r.as_micros() as u32, Relaxed);
        }
        self.loss_ppm.store((loss.unwrap_or(0.0).clamp(0.0, 1.0) * 1e6) as u32, Relaxed);
    }

    pub(crate) fn socket_rtt(&self, ms: u64) {
        if self.peer.lock().unwrap().as_ref().is_some_and(|p| p.rtc.as_ref().is_none_or(|t| t.is_finished())) {
            self.rtt_us.store((ms * 1000) as u32, Relaxed);
        }
    }

    // --- for the window --------------------------------------------------------------------------

    /// The newest preview picture; also keeps the preview running for the next two seconds.
    pub fn preview(&self) -> Option<(Vec<u8>, u32, u32)> {
        let fresh = self.preview_asked.lock().unwrap().replace(Instant::now()).is_none();
        if fresh {
            self.camera.preview(true, 480, 80);
        }
        self.camera.take_preview()
    }

    /// The pairing address, which holds the secret token: for the window only, never for the log.
    pub fn pairing_url(&self) -> Option<(String, Duration)> {
        let port = self.port.load(Relaxed);
        let ip = net::pick(&net::adapters(), &self.settings().adapter_ip)?;
        let mut p = self.pairing.lock().unwrap();
        let (token, left) = p.token(Instant::now());
        (port != 0).then(|| (format!("https://{ip}:{port}/?t={token}"), left))
    }

    pub fn qr_svg(url: &str) -> Result<String, String> {
        let code = qrcode::QrCode::new(url).map_err(|e| e.to_string())?;
        Ok(code.render::<qrcode::render::svg::Color>().min_dimensions(240, 240).quiet_zone(true).build())
    }

    /// Audio devices, slower to list than the snapshot.
    pub fn devices(&self) -> Value {
        let _com = audio::Com::new();
        let list = audio::outputs().unwrap_or_default();
        json!({
            "cable_missing": !list.iter().any(|d| d.cable),
            // VB-CABLE's installer can do this: all PC sound would then end up in the "microphone".
            "default_is_cable": list.iter().any(|d| d.cable && d.default),
            "outputs": list,
        })
    }

    pub fn snapshot(&self) -> Value {
        let url = self.pairing_url();
        let cam = self.camera.stats();
        let v = &self.video.stats;
        let rates = self.rates.lock().unwrap();
        let mic = self.mic.lock().unwrap().as_ref().map(|m| {
            let (ms, underruns) = m.status();
            json!({ "device": m.device, "buffer_ms": ms, "underruns": underruns })
        });
        let listening = self.pc.lock().unwrap().is_some();
        let peer = self.peer.lock().unwrap().as_ref().map(|p| {
            json!({ "name": p.name, "ip": p.ip, "seconds": p.since.elapsed().as_secs(), "camera": p.camera, "mic": p.mic, "listen": p.listen,
                "transport": if p.rtc.as_ref().is_some_and(|t| !t.is_finished()) { "WebRTC" } else { "TLS" }, "idle": p.idle, "info": p.info })
        });
        let pending = self.pending.lock().unwrap().as_ref().filter(|p| !p.answer.is_closed()).map(|p| json!({ "id": p.id, "name": p.name, "ip": p.ip }));
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "settings": self.settings(),
            "url": url.as_ref().map(|u| &u.0),
            "code_seconds": url.as_ref().map(|u| u.1.as_secs()),
            "fingerprint": *self.fingerprint.lock().unwrap(),
            "adapters": net::adapters(),
            "server_error": *self.server_error.lock().unwrap(),
            "pending": pending,
            "peer": peer,
            "rejected": self.rejected.lock().unwrap().as_ref().filter(|r| r.1.elapsed() < Duration::from_secs(20)).map(|r| &r.0),
            "camera": {
                "registered": self.camera.registered(), "error": *self.camera_error.lock().unwrap(), "decode_error": *v.error.lock().unwrap(),
                "in_use": cam.consumers > 0, "width": cam.width, "height": cam.height, "running": cam.running != 0, "placeholder": cam.placeholder != 0,
                "source_width": v.width.load(Relaxed), "source_height": v.height.load(Relaxed), "hardware": v.hardware.load(Relaxed),
                "fps": rates.fps, "kbps": rates.video_kbps, "dropped": cam.dropped + v.skipped.load(Relaxed),
                "convert_ms": if cam.convert_n > 0 { cam.convert_us as f64 / cam.convert_n as f64 / 1000.0 } else { 0.0 },
                "decode_ms": match v.frames.load(Relaxed) { 0 => 0.0, n => v.decode_us.load(Relaxed) as f64 / n as f64 / 1000.0 },
            },
            "mic": { "output": mic, "level": self.mic_shared.meter.take(), "kbps": rates.mic_kbps, "error": *self.mic_shared.error.lock().unwrap() },
            "audio": { "active": listening, "device": *self.pc_shared.device.lock().unwrap(), "level": self.pc_shared.meter.take(), "kbps": rates.audio_kbps,
                "dropped": self.pc_shared.dropped.load(Relaxed), "error": *self.pc_shared.error.lock().unwrap() },
            "network": { "rtt_ms": self.rtt_us.load(Relaxed) as f64 / 1000.0, "loss_pct": self.loss_ppm.load(Relaxed) as f64 / 1e4 },
            "process": { "cpu_pct": rates.cpu, "ram_mb": rates.ram_mb },
            "autostart": sys::autostart(),
        })
    }

    /// Stops everything and gives the speakers back. Call once, before the process ends.
    pub fn shutdown(&self) {
        self.stopping.store(true, Relaxed);
        if let Some(p) = &*self.peer.lock().unwrap() {
            let _ = p.ctl.try_send(json!({ "t": "bye" }));
        }
        self.stop_media(true);
        let _com = audio::Com::new();
        self.speakers("");
        self.camera.stop();
    }

    /// Mutes `want` (empty: nothing) and unmutes what an earlier call muted.
    fn speakers(&self, want: &str) {
        let had = self.settings().muted_device;
        if had == want {
            return;
        }
        if !had.is_empty() {
            let _ = audio::set_muted(&had, false);
        }
        let ours = !want.is_empty() && matches!(audio::set_muted(want, true), Ok(false));
        let mut s = self.settings.write().unwrap();
        // A device the user had muted already stays the user's business.
        let now = if ours { want } else { "" };
        if s.muted_device != now {
            s.muted_device = now.into();
            s.save(&self.dir.join("settings.json"));
        }
    }

    fn tick(&self) {
        let silent = self.peer.lock().unwrap().as_ref().filter(|p| p.heard.elapsed() > SILENT_AFTER).map(|p| p.id);
        if let Some(id) = silent {
            tracing::info!("phone went silent");
            self.detach(id, false);
        }
        self.apply_output(false);
        {
            let c = self.camera.stats();
            let now = (c.consumers > 0, c.placeholder != 0);
            let was = std::mem::replace(&mut *self.output_seen.lock().unwrap(), now);
            if now.0 != was.0 {
                tracing::info!("camera output: {}", if now.0 { "an app reads it" } else { "no app reads it" });
            }
            if now.1 != was.1 {
                tracing::info!("camera output: {}", if now.1 { "no picture, showing the placeholder" } else { "showing the phone" });
            }
        }
        {
            let mut a = self.preview_asked.lock().unwrap();
            if a.is_some_and(|t| t.elapsed() > Duration::from_secs(2)) {
                *a = None;
                self.camera.preview(false, 480, 80);
            }
            let mut watched = self.watched.lock().unwrap();
            if a.is_some() || self.camera.stats().consumers > 0 {
                *watched = Instant::now();
            }
            let idle = watched.elapsed() > IDLE_AFTER;
            if let Some(p) = self.peer.lock().unwrap().as_mut().filter(|p| p.camera && p.idle != idle) {
                p.idle = idle;
                let _ = p.ctl.try_send(json!({ "t": "idle", "on": idle }));
            }
        }
        // On the TLS path nobody else asks for key frames.
        if self.video.stats.need_key.load(Relaxed) && self.peer.lock().unwrap().as_ref().is_some_and(|p| p.camera && p.rtc.as_ref().is_none_or(|t| t.is_finished())) {
            self.tell(json!({ "t": "keyframe" }));
        }
        let want = if self.settings().mute_speakers && self.pc.lock().unwrap().is_some() { self.pc_shared.device_id.lock().unwrap().clone() } else { String::new() };
        let had = self.settings().muted_device;
        // speakers() refuses to own a device the user muted; do not ask again every second.
        if had != want && (!had.is_empty() || !matches!(audio::is_muted(&want), Ok(true))) {
            self.speakers(&want);
        }
        self.renew_certificate();
        let v = &self.video.stats;
        let totals = [v.frames.load(Relaxed), v.bytes.load(Relaxed), self.mic_shared.bytes.load(Relaxed), self.pc_shared.bytes.load(Relaxed)];
        let mut r = self.rates.lock().unwrap();
        let dt = r.at.elapsed().as_secs_f32().max(0.001);
        let per = |i: usize| (totals[i] - r.totals[i]) as f32 / dt;
        let (fps, video, mic, audio) = (per(0), per(1) / 125.0, per(2) / 125.0, per(3) / 125.0);
        (r.fps, r.video_kbps, r.mic_kbps, r.audio_kbps) = (fps, video, mic, audio);
        (r.at, r.totals) = (Instant::now(), totals);
        (r.cpu, r.ram_mb) = r.usage.sample();
    }

    /// A new network means a new address, which the certificate has to name.
    fn renew_certificate(&self) {
        let ips: Vec<_> = net::adapters().iter().map(|a| a.ip).collect();
        let mut known = self.addresses.lock().unwrap();
        if *known == ips {
            return;
        }
        known.clone_from(&ips);
        let t = match cert::load_or_create(&self.dir.join("certificate.json"), &ips).and_then(|t| tls_config(&t)) {
            Ok(t) => t,
            Err(e) => return tracing::warn!("{e}"),
        };
        let mut f = self.fingerprint.lock().unwrap();
        if *f != t.1 {
            self.tls.reload_from_config(t.0);
            *f = t.1;
        }
    }
}

fn housekeeping(engine: Weak<Engine>) {
    let _com = audio::Com::new();
    loop {
        std::thread::sleep(Duration::from_secs(1));
        match engine.upgrade() {
            Some(e) if !e.stopping.load(Relaxed) => e.tick(),
            _ => return,
        }
    }
}
