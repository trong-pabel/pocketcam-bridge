//! H.264 to NV12 with the decoder that ships with Windows, in software or on the GPU (DXVA).
use std::mem::ManuallyDrop;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{Error, Interface, Result};

use replay_vcam::Nv12;

struct Shape {
    stride: u32,
    coded_height: u32,
    width: u32,
    height: u32,
    bt709: bool,
    full_range: bool,
}

pub struct H264Decoder {
    mft: IMFTransform,
    shape: Option<Shape>,
    /// Ours to reuse; None when the decoder brings its own (GPU) samples.
    sample: Option<IMFSample>,
    clock: i64,
    pub hardware: bool,
    _gpu: Option<IMFDXGIDeviceManager>,
}

/// Media Foundation for the current thread's work, for as long as the value lives.
pub struct Mf;
impl Mf {
    pub fn new() -> Result<Self> {
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE)? };
        Ok(Mf)
    }
}
impl Drop for Mf {
    fn drop(&mut self) {
        let _ = unsafe { MFShutdown() };
    }
}

impl H264Decoder {
    /// Needs COM and an `Mf` on this thread. With `hardware`, falls back to software when there is no GPU decoder.
    pub fn new(hardware: bool) -> Result<Self> {
        unsafe {
            let mft: IMFTransform = CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER)?;
            if let Ok(a) = mft.GetAttributes() {
                // Frames come out as soon as they are decoded instead of after a reorder delay.
                let _ = a.SetUINT32(&CODECAPI_AVLowLatencyMode, 1);
                // Left alone it starts a thread per core, which mostly spin: up to four times the processor time.
                let _ = a.SetUINT32(&CODECAPI_AVDecNumWorkerThreads, 2);
            }
            let gpu = if hardware {
                gpu_manager()
                    .and_then(|m| {
                        mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, m.as_raw() as usize)?;
                        Ok(m)
                    })
                    .inspect_err(|e| tracing::info!("video: no GPU decoder, using software ({e})"))
                    .ok()
            } else {
                None
            };
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            mft.SetInputType(0, &t, 0)?;
            let mut d = Self { mft, shape: None, sample: None, clock: 0, hardware: gpu.is_some(), _gpu: gpu };
            d.choose_output()?;
            d.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            Ok(d)
        }
    }

    unsafe fn choose_output(&mut self) -> Result<()> {
        unsafe {
            let mut i = 0;
            let t = loop {
                let t = self.mft.GetOutputAvailableType(0, i)?;
                if t.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_NV12 {
                    break t;
                }
                i += 1;
            };
            self.mft.SetOutputType(0, &t, 0)?;
            let size = t.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0);
            let (cw, ch) = ((size >> 32) as u32, size as u32);
            // The coded size is a multiple of 16; the aperture is the picture (1080 of 1088 lines).
            let mut area = MFVideoArea::default();
            let bytes = std::slice::from_raw_parts_mut((&raw mut area).cast::<u8>(), size_of::<MFVideoArea>());
            let cropped = t.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, bytes, None).is_ok() && area.Area.cx > 0 && area.Area.cy > 0;
            let (w, h) = if cropped { (area.Area.cx as u32, area.Area.cy as u32) } else { (cw, ch) };
            self.shape = (cw > 0 && ch > 0).then(|| Shape {
                stride: t.GetUINT32(&MF_MT_DEFAULT_STRIDE).ok().filter(|s| (cw..cw * 4).contains(s)).unwrap_or(cw),
                coded_height: ch,
                width: w.min(cw),
                height: h.min(ch),
                // Unmarked HD video is BT.709 by convention.
                bt709: t.GetUINT32(&MF_MT_YUV_MATRIX).map_or(ch.min(cw) >= 720, |m| m == MFVideoTransferMatrix_BT709.0 as u32),
                full_range: t.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE).is_ok_and(|r| r == MFNominalRange_0_255.0 as u32),
            });
            let info = self.mft.GetOutputStreamInfo(0)?;
            self.sample = if info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0 {
                None
            } else {
                let s = MFCreateSample()?;
                s.AddBuffer(&MFCreateMemoryBuffer(info.cbSize)?)?;
                Some(s)
            };
            Ok(())
        }
    }

    /// Feeds one access unit (Annex B) and hands out every picture that is ready.
    pub fn decode(&mut self, data: &[u8], mut on_frame: impl FnMut(&Nv12)) -> Result<()> {
        unsafe {
            let buf = MFCreateMemoryBuffer(data.len() as u32)?;
            let mut p = std::ptr::null_mut();
            buf.Lock(&mut p, None, None)?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
            buf.Unlock()?;
            buf.SetCurrentLength(data.len() as u32)?;
            let s = MFCreateSample()?;
            s.AddBuffer(&buf)?;
            s.SetSampleTime(self.clock)?;
            s.SetSampleDuration(333_333)?;
            self.clock += 333_333;
            match self.mft.ProcessInput(0, &s, 0) {
                Err(e) if e.code() == MF_E_NOTACCEPTING => {
                    self.drain(&mut on_frame)?;
                    self.mft.ProcessInput(0, &s, 0)?;
                }
                r => r?,
            }
            self.drain(&mut on_frame)
        }
    }

    unsafe fn drain(&mut self, on_frame: &mut impl FnMut(&Nv12)) -> Result<()> {
        loop {
            if let Some(s) = &self.sample {
                // The decoder adds to what the buffer holds, and fails when that is a whole picture already.
                unsafe { s.GetBufferByIndex(0)?.SetCurrentLength(0)? };
            }
            let mut out = [MFT_OUTPUT_DATA_BUFFER { pSample: ManuallyDrop::new(self.sample.clone()), ..Default::default() }];
            let mut status = 0;
            let r = unsafe { self.mft.ProcessOutput(0, &mut out, &mut status) };
            let [mut o] = out;
            // SAFETY: each field is taken exactly once.
            let sample = unsafe {
                ManuallyDrop::drop(&mut o.pEvents);
                ManuallyDrop::take(&mut o.pSample)
            };
            match r {
                Ok(()) => {
                    if let (Some(s), Some(shape)) = (sample, &self.shape) {
                        unsafe { emit(&s, shape, on_frame)? };
                    }
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => unsafe { self.choose_output()? },
                Err(e) => return Err(e),
            }
        }
    }
}

unsafe fn emit(s: &IMFSample, shape: &Shape, on_frame: &mut impl FnMut(&Nv12)) -> Result<()> {
    unsafe {
        let b = s.ConvertToContiguousBuffer()?;
        let (mut p, mut len) = (std::ptr::null_mut(), 0);
        b.Lock(&mut p, None, Some(&mut len))?;
        on_frame(&Nv12 {
            data: std::slice::from_raw_parts(p, len as usize),
            width: shape.width,
            height: shape.height,
            stride: shape.stride,
            uv_offset: shape.stride * shape.coded_height,
            bt709: shape.bt709,
            full_range: shape.full_range,
        });
        b.Unlock()
    }
}

fn gpu_manager() -> Result<IMFDXGIDeviceManager> {
    unsafe {
        let mut dev = None;
        D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_VIDEO_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut dev), None, None)?;
        let dev: ID3D11Device = dev.ok_or_else(Error::empty)?;
        // The decoder uses the device from its own threads.
        let _ = dev.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
        let (mut token, mut m) = (0, None);
        MFCreateDXGIDeviceManager(&mut token, &mut m)?;
        let m: IMFDXGIDeviceManager = m.ok_or_else(Error::empty)?;
        m.ResetDevice(&dev, token)?;
        Ok(m)
    }
}
