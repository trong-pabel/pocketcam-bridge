//! H.264 from the phone, decoded on its own thread into the virtual camera. The thread and the decoder
//! exist only while video arrives.
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use replay_vcam::Camera;

use crate::audio::Com;
use crate::decode::{H264Decoder, Mf};

/// About a quarter second at 30 fps; a decoder further behind than this skips to a key frame.
const QUEUE: usize = 8;

struct Unit {
    data: Arc<[u8]>,
    key: bool,
}

#[derive(Default)]
pub struct VideoStats {
    pub frames: AtomicU64,
    pub bytes: AtomicU64,
    pub skipped: AtomicU64,
    pub decode_us: AtomicU64,
    pub width: AtomicU32,
    pub height: AtomicU32,
    pub hardware: AtomicBool,
    /// Set whenever only a key frame can continue the picture; the transport asks the phone for one.
    pub need_key: AtomicBool,
    pub error: Mutex<Option<String>>,
}

pub struct VideoIn {
    camera: Arc<Camera>,
    pub stats: Arc<VideoStats>,
    tx: Mutex<Option<SyncSender<Unit>>>,
}

impl VideoIn {
    pub fn new(camera: Arc<Camera>) -> Self {
        Self { camera, stats: Arc::default(), tx: Mutex::default() }
    }

    /// `intact` is false when something before this frame was lost.
    pub fn push(&self, data: Arc<[u8]>, key: bool, intact: bool, hardware: bool) {
        let st = &self.stats;
        st.bytes.fetch_add(data.len() as u64, Relaxed);
        let mut tx = self.tx.lock().unwrap();
        if tx.is_none() || !intact {
            st.need_key.store(true, Relaxed);
        }
        if key {
            st.need_key.store(false, Relaxed);
        } else if st.need_key.load(Relaxed) {
            st.skipped.fetch_add(1, Relaxed);
            return;
        }
        let sender = tx.get_or_insert_with(|| self.spawn(hardware));
        match sender.try_send(Unit { data, key }) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                st.skipped.fetch_add(1, Relaxed);
                st.need_key.store(true, Relaxed);
            }
            Err(TrySendError::Disconnected(_)) => *tx = None, // the decoder gave up; the next key frame starts a new one
        }
    }

    /// Ends the decoder thread and frees the decoder.
    pub fn stop(&self) {
        *self.tx.lock().unwrap() = None;
        self.stats.width.store(0, Relaxed);
        self.stats.height.store(0, Relaxed);
        self.camera.show_placeholder();
    }

    fn spawn(&self, hardware: bool) -> SyncSender<Unit> {
        let (tx, rx) = sync_channel::<Unit>(QUEUE);
        let (cam, st) = (self.camera.clone(), self.stats.clone());
        std::thread::Builder::new()
            .name("video".into())
            .spawn(move || {
                let _com = Com::new();
                let run = |hardware: bool| -> windows::core::Result<bool> {
                    let _mf = Mf::new()?;
                    let mut dec = H264Decoder::new(hardware)?;
                    st.hardware.store(dec.hardware, Relaxed);
                    *st.error.lock().unwrap() = None;
                    tracing::info!("video: decoder started, {}", if dec.hardware { "GPU" } else { "software" });
                    let mut wait_key = false;
                    while let Ok(u) = rx.recv() {
                        if wait_key && !u.key {
                            continue;
                        }
                        wait_key = false;
                        let t = Instant::now();
                        let r = dec.decode(&u.data, |f| {
                            st.width.store(f.width, Relaxed);
                            st.height.store(f.height, Relaxed);
                            st.frames.fetch_add(1, Relaxed);
                            cam.push(f);
                        });
                        st.decode_us.fetch_add(t.elapsed().as_micros() as u64, Relaxed);
                        if let Err(e) = r {
                            tracing::warn!("video: decode failed: {e}");
                            wait_key = true;
                            st.need_key.store(true, Relaxed);
                            if dec.hardware {
                                return Ok(true); // GPU drivers do fail mid-stream: carry on in software
                            }
                        }
                    }
                    Ok(false)
                };
                let r = match run(hardware) {
                    Ok(true) => run(false),
                    r => r,
                };
                if let Err(e) = r {
                    tracing::error!("video: no decoder: {e}");
                    *st.error.lock().unwrap() = Some(format!(
                        "Windows has no H.264 decoder ({}). On an N edition of Windows, install the Media Feature Pack.",
                        e.message()
                    ));
                }
            })
            .expect("threads can be started");
        tx
    }
}
