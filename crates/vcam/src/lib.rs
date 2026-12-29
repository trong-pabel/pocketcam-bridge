//! Safe wrapper over the native frame pipeline and virtual camera (native/src/ffi.cc).
use std::ffi::{CStr, c_char, c_void};
use std::ptr::NonNull;
use std::sync::Mutex;

#[repr(C)]
#[derive(Default, Clone, Copy, Debug)]
pub struct Stats {
    pub running: i32,
    pub width: i32,
    pub height: i32,
    /// 1 while an app reads the camera.
    pub consumers: i32,
    /// 1 while apps get the placeholder instead of the phone's picture.
    pub placeholder: i32,
    _reserved: i32,
    pub sent: u64,
    pub repeated: u64,
    pub dropped: u64,
    pub convert_us: u64,
    pub convert_n: u64,
}

unsafe extern "C" {
    fn rv_create() -> *mut c_void;
    fn rv_destroy(p: *mut c_void);
    fn rv_start(p: *mut c_void, w: i32, h: i32, fps: i32, err: *mut c_char, err_len: usize) -> i32;
    fn rv_stop(p: *mut c_void);
    fn rv_registered(p: *mut c_void) -> i32;
    #[allow(clippy::too_many_arguments)]
    fn rv_push_nv12(p: *mut c_void, data: *const u8, size: usize, w: i32, h: i32, stride: u32, uv: u32, bt709: i32, full: i32) -> i32;
    fn rv_placeholder(p: *mut c_void, rgba: *const u8, w: i32, h: i32);
    fn rv_show_placeholder(p: *mut c_void);
    fn rv_transform(p: *mut c_void, mirror: i32, rotation: i32, fill: i32);
    fn rv_preview(p: *mut c_void, enabled: i32, max_width: i32, interval_ms: i32);
    fn rv_take_preview(p: *mut c_void, rgba: *mut u8, cap: usize, w: *mut i32, h: *mut i32) -> usize;
    fn rv_stats(p: *mut c_void, out: *mut Stats);
}

/// One NV12 picture: luma first, chroma at `uv_offset`, the same stride for both.
pub struct Nv12<'a> {
    pub data: &'a [u8],
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub uv_offset: u32,
    pub bt709: bool,
    pub full_range: bool,
}

pub struct Camera {
    p: NonNull<c_void>,
    /// The native side locks its own frame state, but not start() against stop().
    lifecycle: Mutex<()>,
}
// SAFETY: everything but start/stop is guarded by the pipeline's own mutex or atomics; those two by `lifecycle`.
unsafe impl Send for Camera {}
unsafe impl Sync for Camera {}

impl Default for Camera {
    fn default() -> Self {
        Self::new()
    }
}

impl Camera {
    pub fn new() -> Self {
        let p = NonNull::new(unsafe { rv_create() }).expect("out of memory creating the camera pipeline");
        let cam = Self { p, lifecycle: Mutex::new(()) };
        let (rgba, w, h) = placeholder();
        unsafe { rv_placeholder(cam.p.as_ptr(), rgba.as_ptr(), w, h) };
        cam
    }

    /// Starts, or restarts, the output at a fixed size. The same size keeps the picture and every reader. Works without the camera being registered.
    pub fn start(&self, w: u32, h: u32, fps: u32) -> Result<(), String> {
        let _l = self.lifecycle.lock().unwrap();
        let mut err = [0 as c_char; 256];
        if unsafe { rv_start(self.p.as_ptr(), w as i32, h as i32, fps as i32, err.as_mut_ptr(), err.len()) } == 1 {
            return Ok(());
        }
        // SAFETY: rv_start always terminates the message.
        Err(unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy().into_owned())
    }

    pub fn stop(&self) {
        let _l = self.lifecycle.lock().unwrap();
        unsafe { rv_stop(self.p.as_ptr()) }
    }

    /// Whether Windows lists the camera to other apps.
    pub fn registered(&self) -> bool {
        unsafe { rv_registered(self.p.as_ptr()) == 1 }
    }

    /// False when the layout does not fit in the data.
    pub fn push(&self, f: &Nv12) -> bool {
        unsafe {
            rv_push_nv12(self.p.as_ptr(), f.data.as_ptr(), f.data.len(), f.width as i32, f.height as i32, f.stride, f.uv_offset,
                f.bt709 as i32, f.full_range as i32) == 1
        }
    }

    pub fn show_placeholder(&self) {
        unsafe { rv_show_placeholder(self.p.as_ptr()) }
    }

    pub fn transform(&self, mirror: bool, rotation: u32, fill: bool) {
        unsafe { rv_transform(self.p.as_ptr(), mirror as i32, rotation as i32, fill as i32) }
    }

    pub fn preview(&self, enabled: bool, max_width: u32, interval_ms: u32) {
        unsafe { rv_preview(self.p.as_ptr(), enabled as i32, max_width as i32, interval_ms as i32) }
    }

    /// The newest unread preview as RGBA.
    pub fn take_preview(&self) -> Option<(Vec<u8>, u32, u32)> {
        // Previews are at most 640 wide, and at most 16:9 tall.
        let mut buf = vec![0u8; 640 * 1200 * 4];
        let (mut w, mut h) = (0, 0);
        let n = unsafe { rv_take_preview(self.p.as_ptr(), buf.as_mut_ptr(), buf.len(), &mut w, &mut h) };
        if n == 0 {
            return None;
        }
        buf.truncate(n);
        Some((buf, w as u32, h as u32))
    }

    pub fn stats(&self) -> Stats {
        let mut s = Stats::default();
        unsafe { rv_stats(self.p.as_ptr(), &mut s) };
        s
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        unsafe { rv_destroy(self.p.as_ptr()) }
    }
}

/// What apps see before a phone sends video: a phone outline on a dark background.
fn placeholder() -> (Vec<u8>, i32, i32) {
    let (w, h) = (320i32, 180i32);
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = ((x - w / 2).abs(), (y - h / 2).abs());
            let edge = dx <= 24 && dy <= 42 && (dx >= 21 || dy >= 39);
            let lens = dx * dx + dy * dy <= 49;
            let c: [u8; 4] = if edge || lens { [46, 196, 164, 255] } else { [17, 24, 32, 255] };
            px.extend_from_slice(&c);
        }
    }
    (px, w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One pipeline at a time can feed the camera.
    static FEED: Mutex<()> = Mutex::new(());

    #[test]
    fn frames_reach_the_preview_at_the_output_shape() {
        let _one = FEED.lock().unwrap_or_else(|e| e.into_inner());
        let cam = Camera::new();
        // An upright phone in a landscape camera, as Zoom wants it: whole picture, bars left and right.
        cam.start(1280, 720, 30).unwrap();
        cam.preview(true, 640, 16);
        let mut data = vec![200u8; 720 * 1280];
        data.resize(720 * 1280 * 3 / 2, 128);
        let up = Nv12 { data: &data, width: 720, height: 1280, stride: 720, uv_offset: 720 * 1280, bt709: true, full_range: false };
        let (px, pw, ph) = (0..50)
            .find_map(|_| {
                assert!(cam.push(&up));
                std::thread::sleep(std::time::Duration::from_millis(20));
                cam.take_preview()
            })
            .expect("no preview");
        let at = |x: u32, y: u32| px[((y * pw + x) * 4) as usize];
        assert_eq!((pw, ph), (640, 360));
        assert!(at(10, 180) < 20 && at(630, 180) < 20 && at(320, 3) > 180 && at(320, 356) > 180);
        cam.stop();

        cam.start(720, 1280, 30).unwrap(); // portrait output
        cam.preview(true, 360, 16);
        let (w, h) = (1280u32, 720u32);
        let mut data = vec![200u8; (w * h) as usize];
        data.resize((w * h * 3 / 2) as usize, 128);
        let f = Nv12 { data: &data, width: w, height: h, stride: w, uv_offset: w * h, bt709: true, full_range: false };
        let grab = || {
            for _ in 0..50 {
                assert!(cam.push(&f));
                std::thread::sleep(std::time::Duration::from_millis(20));
                if let Some(p) = cam.take_preview() {
                    return p;
                }
            }
            panic!("no preview");
        };
        // Fit: a landscape picture on a portrait canvas gets black bars, never stretching.
        let (px, pw, ph) = grab();
        assert_eq!((pw, ph), (360, 640));
        let at = |px: &[u8], x: u32, y: u32| px[((y * pw + x) * 4) as usize];
        assert!(at(&px, 180, 10) < 20 && at(&px, 180, 320) > 180);
        // Fill covers the whole canvas.
        cam.transform(false, 0, true);
        for _ in 0..20 {
            if at(&grab().0, 180, 10) > 180 {
                return;
            }
        }
        panic!("fill still shows bars");
    }

    #[test]
    fn the_picture_survives_a_short_break_but_not_a_long_one() {
        let _one = FEED.lock().unwrap_or_else(|e| e.into_inner());
        let cam = Camera::new();
        cam.start(1280, 720, 30).unwrap();
        let data = vec![128u8; 64 * 64 * 3 / 2];
        assert!(cam.push(&Nv12 { data: &data, width: 64, height: 64, stride: 64, uv_offset: 4096, bt709: true, full_range: false }));
        cam.start(1280, 720, 60).unwrap(); // another rate, the same camera
        std::thread::sleep(std::time::Duration::from_secs(3));
        assert_eq!(cam.stats().placeholder, 0);
        std::thread::sleep(std::time::Duration::from_millis(3500));
        assert_eq!(cam.stats().placeholder, 1);
    }

    #[test]
    fn a_layout_larger_than_the_data_is_refused() {
        let cam = Camera::new();
        let f = Nv12 { data: &[0; 100], width: 64, height: 64, stride: 64, uv_offset: 4096, bt709: true, full_range: false };
        assert!(!cam.push(&f));
    }
}
