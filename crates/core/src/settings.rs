//! Local settings, one JSON file. Unknown or missing fields fall back to defaults.
use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub port: u16,
    /// Address shown in the QR code; empty picks the best adapter.
    pub adapter_ip: String,
    pub require_approval: bool,

    pub camera_enabled: bool,
    /// Virtual camera size: 480p, 720p, 1080p or 4k.
    pub output: String,
    /// auto follows the phone while no app reads the camera; landscape or portrait stay fixed.
    pub orientation: String,
    pub output_fps: u32,
    pub rotation: u32,
    pub mirror: bool,
    pub fill: bool,
    pub hardware_decode: bool,

    /// Endpoint id of the virtual cable; empty picks the first one found.
    pub mic_device: String,
    pub mic_volume: f32,
    pub mic_muted: bool,
    /// auto cancels echo only while PC audio plays on the phone; on; off.
    pub mic_echo: String,

    /// Endpoint id of the output device to capture; empty follows the Windows default.
    pub audio_device: String,
    pub audio_volume: f32,
    pub audio_muted: bool,
    /// low: Opus over WebRTC. stable: PCM over TLS with a larger buffer.
    pub audio_mode: String,
    pub audio_buffer_ms: u32,
    pub audio_kbps: u32,
    /// Silence the PC's own speakers while the phone listens.
    pub mute_speakers: bool,
    /// A device muted by us and not yet restored, so a crash cannot leave the PC silent for good.
    pub muted_device: String,

    pub theme: String,
    pub close_to_tray: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            port: 28443,
            adapter_ip: String::new(),
            require_approval: true,
            camera_enabled: true,
            output: "720p".into(),
            orientation: "auto".into(),
            output_fps: 30,
            rotation: 0,
            mirror: false,
            fill: false,
            hardware_decode: false,
            mic_device: String::new(),
            mic_volume: 1.0,
            mic_muted: false,
            mic_echo: "auto".into(),
            audio_device: String::new(),
            audio_volume: 1.0,
            audio_muted: false,
            audio_mode: "low".into(),
            audio_buffer_ms: 250,
            audio_kbps: 128,
            mute_speakers: false,
            muted_device: String::new(),
            theme: "system".into(),
            close_to_tray: true,
        }
    }
}

fn one_of(v: &mut String, allowed: &[&str]) {
    if !allowed.contains(&v.as_str()) {
        *v = allowed[0].into();
    }
}

fn volume(v: &mut f32) {
    *v = if v.is_finite() { v.clamp(0.0, 2.0) } else { 1.0 };
}

impl Settings {
    /// Every value ends up usable, whatever the file or the UI held.
    pub fn sanitized(mut self) -> Self {
        if self.port < 1024 {
            self.port = 28443;
        }
        one_of(&mut self.output, &["720p", "480p", "1080p", "4k"]);
        one_of(&mut self.orientation, &["auto", "landscape", "portrait"]);
        one_of(&mut self.mic_echo, &["auto", "on", "off"]);
        one_of(&mut self.audio_mode, &["low", "stable"]);
        one_of(&mut self.theme, &["system", "light", "dark"]);
        self.output_fps = if self.output_fps > 45 { 60 } else { 30 };
        self.rotation = self.rotation / 90 % 4 * 90;
        volume(&mut self.mic_volume);
        volume(&mut self.audio_volume);
        self.audio_buffer_ms = self.audio_buffer_ms.clamp(40, 1000);
        self.audio_kbps = self.audio_kbps.clamp(32, 320);
        self
    }

    pub fn load(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else { return Self::default() };
        serde_json::from_str::<Self>(&text)
            .unwrap_or_else(|e| {
                tracing::warn!("settings: unreadable, using defaults ({e})");
                Self::default()
            })
            .sanitized()
    }

    /// Written to a side file first: a crash mid-write must not lose the settings.
    pub fn save(&self, path: &Path) {
        let tmp = path.with_extension("tmp");
        let text = serde_json::to_string_pretty(self).expect("settings serialize");
        if let Err(e) = std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, path)) {
            tracing::warn!("settings: not saved ({e})");
        }
    }

    /// Virtual camera size for a picture that is taller than wide, or not.
    pub fn output_size(&self, portrait_source: bool) -> (u32, u32) {
        let (w, h) = match self.output.as_str() {
            "480p" => (848, 480),
            "1080p" => (1920, 1080),
            "4k" => (3840, 2160),
            _ => (1280, 720),
        };
        let portrait = match self.orientation.as_str() {
            "portrait" => true,
            "landscape" => false,
            _ => portrait_source,
        };
        if portrait { (h, w) } else { (w, h) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bad_values_become_usable() {
        let s: Settings = serde_json::from_str(
            r#"{"port":80,"output":"9000p","rotation":450,"mic_volume":-3,"audio_buffer_ms":0,"unknown":1}"#,
        ).unwrap();
        let s = s.sanitized();
        assert_eq!((s.port, s.output.as_str(), s.rotation), (28443, "720p", 90));
        assert_eq!((s.mic_volume, s.audio_buffer_ms), (0.0, 40));
        assert!(s.require_approval);
    }

    #[test]
    fn output_follows_the_phone_only_in_auto() {
        let mut s = Settings { output: "1080p".into(), ..Default::default() };
        assert_eq!(s.output_size(true), (1080, 1920));
        assert_eq!(s.output_size(false), (1920, 1080));
        s.orientation = "landscape".into();
        assert_eq!(s.output_size(true), (1920, 1080));
    }
}
