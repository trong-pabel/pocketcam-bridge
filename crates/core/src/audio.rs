//! WASAPI: device list, loopback capture, playback into a virtual cable, speaker mute.
//! Windows converts to and from 48 kHz float for us (AUTOCONVERTPCM), so there is one format in the app.
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use serde::Serialize;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{HSTRING, PWSTR, Result, w};

pub const RATE: u32 = 48_000;

#[derive(Clone, Debug, Serialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub default: bool,
    /// The playback side of a virtual cable, whose other end apps can use as a microphone.
    pub cable: bool,
}

/// COM for the current thread, for as long as the value lives.
pub struct Com(bool);
#[allow(clippy::new_without_default)] // it does something; a Default would hide that
impl Com {
    pub fn new() -> Self {
        // A failure (RPC_E_CHANGED_MODE) means someone else initialised this thread, and will undo it.
        Com(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() }
        }
    }
}

/// VB-CABLE (all variants) and Virtual Audio Cable; the names OmniCam's audio-sink.ts recognises.
pub fn is_cable(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.contains("(virtual audio cable)")
        || n.find("cable").is_some_and(|i| {
            let rest = &n[i + 5..];
            let rest = rest.strip_prefix('-').and_then(|r| r.get(1..)).unwrap_or(rest);
            rest.starts_with(" input") || rest.starts_with(" in 16")
        })
}

fn enumerator() -> Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

fn take_string(p: PWSTR) -> String {
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as _));
        s
    }
}

fn describe(d: &IMMDevice) -> Result<(String, String)> {
    unsafe {
        let id = take_string(d.GetId()?);
        let name = d.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string();
        Ok((id, name))
    }
}

/// Playback devices. Needs COM on this thread.
pub fn outputs() -> Result<Vec<Device>> {
    let e = enumerator()?;
    let default = default_output(&e).unwrap_or_default();
    let list = unsafe { e.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)? };
    let mut out = Vec::new();
    for i in 0..unsafe { list.GetCount()? } {
        // A device can vanish while we look; leave it out.
        if let Ok((id, name)) = unsafe { list.Item(i) }.and_then(|d| describe(&d)) {
            out.push(Device { default: id == default, cable: is_cable(&name), id, name });
        }
    }
    Ok(out)
}

fn default_output(e: &IMMDeviceEnumerator) -> Result<String> {
    unsafe { Ok(take_string(e.GetDefaultAudioEndpoint(eRender, eConsole)?.GetId()?)) }
}

struct Event(HANDLE);
impl Drop for Event {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

struct Stream {
    client: IAudioClient,
    event: Event,
}

impl Stream {
    fn open(device: &IMMDevice, flags: u32, channels: u16, buffer: Duration) -> Result<Self> {
        let align = channels * 4;
        let format = WAVEFORMATEX {
            wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
            nChannels: channels,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * align as u32,
            nBlockAlign: align,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let flags = flags | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, (buffer.as_nanos() / 100) as i64, 0, &format, None)?;
            let event = Event(CreateEventW(None, false, false, w!(""))?);
            client.SetEventHandle(event.0)?;
            Ok(Self { client, event })
        }
    }

    fn wait(&self, ms: u32) {
        unsafe { WaitForSingleObject(self.event.0, ms) };
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

/// Captures what `device_id` plays (empty: the Windows default, followed when it changes) as 48 kHz
/// stereo until `stop`. `opened` learns which device it is; an error from it ends the capture.
/// Returns Ok to be called again (the device changed) or when stopped.
pub fn capture_loopback(
    device_id: &str,
    stop: &AtomicBool,
    opened: impl FnOnce(&str, &str) -> std::result::Result<(), String>,
    mut on_audio: impl FnMut(&[f32]),
) -> std::result::Result<(), String> {
    let run = || -> Result<std::result::Result<(), String>> {
        let e = enumerator()?;
        let device = unsafe {
            if device_id.is_empty() { e.GetDefaultAudioEndpoint(eRender, eConsole)? } else { e.GetDevice(&HSTRING::from(device_id))? }
        };
        let (id, name) = describe(&device)?;
        if let Err(why) = opened(&id, &name) {
            return Ok(Err(why));
        }
        let s = Stream::open(&device, AUDCLNT_STREAMFLAGS_LOOPBACK, 2, Duration::from_millis(100))?;
        let cap: IAudioCaptureClient = unsafe { s.client.GetService()? };
        unsafe { s.client.Start()? };
        let mut checked = std::time::Instant::now();
        while !stop.load(Ordering::Relaxed) {
            s.wait(50); // silence brings no events
            loop {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                unsafe {
                    if cap.GetNextPacketSize()? == 0 {
                        break;
                    }
                    cap.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                    let n = frames as usize * 2;
                    if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                        on_audio(&vec![0.0; n]);
                    } else if n > 0 {
                        on_audio(std::slice::from_raw_parts(data.cast::<f32>(), n));
                    }
                    cap.ReleaseBuffer(frames)?;
                }
            }
            if device_id.is_empty() && checked.elapsed() > Duration::from_secs(1) {
                checked = std::time::Instant::now();
                if default_output(&e).is_ok_and(|now| now != id) {
                    return Ok(Ok(()));
                }
            }
        }
        Ok(Ok(()))
    };
    run().unwrap_or_else(|e| Err(format!("audio device: {}", e.message())))
}

/// Plays mono 48 kHz audio from `fill` on `device_id` until `stop`.
pub fn play(device_id: &str, stop: &AtomicBool, mut fill: impl FnMut(&mut [f32])) -> Result<()> {
    let device = unsafe { enumerator()?.GetDevice(&HSTRING::from(device_id))? };
    let s = Stream::open(&device, 0, 1, Duration::from_millis(30))?;
    unsafe {
        let render: IAudioRenderClient = s.client.GetService()?;
        let size = s.client.GetBufferSize()?;
        s.client.Start()?;
        while !stop.load(Ordering::Relaxed) {
            s.wait(200);
            let free = size - s.client.GetCurrentPadding()?;
            if free > 0 {
                let p = render.GetBuffer(free)?;
                fill(std::slice::from_raw_parts_mut(p.cast::<f32>(), free as usize));
                render.ReleaseBuffer(free, 0)?;
            }
        }
    }
    Ok(())
}

pub fn is_muted(device_id: &str) -> Result<bool> {
    unsafe {
        let v: IAudioEndpointVolume = enumerator()?.GetDevice(&HSTRING::from(device_id))?.Activate(CLSCTX_ALL, None)?;
        Ok(v.GetMute()?.as_bool())
    }
}

/// Mutes or unmutes a playback device; returns whether it was muted before.
pub fn set_muted(device_id: &str, muted: bool) -> Result<bool> {
    unsafe {
        let v: IAudioEndpointVolume = enumerator()?.GetDevice(&HSTRING::from(device_id))?.Activate(CLSCTX_ALL, None)?;
        let before = v.GetMute()?.as_bool();
        v.SetMute(muted, std::ptr::null())?;
        Ok(before)
    }
}

/// Peak level since the last look, 0 to 1.
#[derive(Default)]
pub struct Meter(AtomicU32);
impl Meter {
    pub fn observe(&self, samples: &[f32]) {
        let peak = samples.iter().fold(0f32, |m, s| m.max(s.abs())).min(1.0);
        // Non-negative floats order like their bits.
        self.0.fetch_max(peak.to_bits(), Ordering::Relaxed);
    }
    pub fn take(&self) -> f32 {
        f32::from_bits(self.0.swap(0, Ordering::Relaxed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_playback_side_of_a_cable_is_a_cable() {
        for n in ["CABLE Input (VB-Audio Virtual Cable)", "CABLE-A Input (VB-Audio Cable A)", "Line 1 (Virtual Audio Cable)", "CABLE In 16ch (VB-Audio Virtual Cable)"] {
            assert!(is_cable(n), "{n}");
        }
        for n in ["Speakers (Realtek(R) Audio)", "CABLE Output (VB-Audio Virtual Cable)", "HDMI cable TV", "Cable-"] {
            assert!(!is_cable(n), "{n}");
        }
    }

    #[test]
    fn meter_holds_the_peak_until_read() {
        let m = Meter::default();
        m.observe(&[0.1, -0.5, 0.2]);
        m.observe(&[0.3]);
        assert_eq!(m.take(), 0.5);
        assert_eq!(m.take(), 0.0);
    }
}
