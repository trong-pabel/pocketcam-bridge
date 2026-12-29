# Architecture

```
iPhone Safari                                     Windows PC (one process, pocketcam-bridge.exe)
  camera  --H.264--\                          /--> Media Foundation decoder -> libyuv -> shared memory -> replay_vcam.dll
  mic     --Opus----+== WebRTC, or HTTPS ==--+--> Opus decoder -> DriftBuffer -> WASAPI -> CABLE Input
  speaker <-Opus/PCM/                         \<-- WASAPI loopback <- chosen output device          (loaded by Zoom, OBS...)
```

| Part | Where | What |
| --- | --- | --- |
| Engine | `crates/core` | Everything but the window. `lib.rs` ties it together. |
| Server | `crates/core/src/server.rs` | HTTPS page, pairing, the channel to the phone. |
| WebRTC | `peer.rs` | [str0m](https://github.com/algesten/str0m), one UDP socket on the address the phone used. |
| Video | `video.rs`, `decode.rs` | Windows' own H.264 decoder, on its own thread, only while video arrives. |
| Camera | `native`, `crates/vcam` | OmniCam's C++ picture pipeline and softcam's DirectShow filter, called through FFI. |
| Microphone | `mic.rs` | Opus or PCM into a virtual cable, never into a real speaker. |
| PC audio | `pcaudio.rs`, `audio.rs` | Loopback capture, Opus or PCM out. |
| Phone page | `crates/core/phone` | Plain HTML, CSS and JavaScript, built into the program. |
| Window | `app` | Tauri 2. The page polls `Engine::snapshot`. |

## Decisions

**No browser engine in the media path.** OmniCam decodes in Electron. Here the window can be closed: WebView2 ends
and one process goes on streaming.

**HTTPS requests instead of a WebSocket.** iOS Safari may refuse `wss:` on a self-signed certificate even after the
user accepted it for the page. The channel is a response that never ends (`POST /api/down`) and short uploads
(`POST /api/up`), so it works wherever the page loads.

**WebRTC first, HTTPS as fallback.** If WebRTC is not connected after 8 seconds, video (H.264 from WebCodecs) and sound
(PCM) move to the channel. "Stable" PC audio always uses the channel, because Safari gives no control over WebRTC's
own buffer.

**One WebRTC negotiation.** All three directions are agreed on at the start. Switching one on only swaps its track.

**The address in the QR code decides the route.** The WebRTC candidate is the address the phone connected to, so VPN and
virtual adapters never get in the way. Automatic choice prefers Wi-Fi and Ethernet adapters that have a gateway.

**No feedback loop.** Capturing a virtual cable is refused, so the phone's microphone can never be sent back to it. The
microphone plays only into a cable. The phone cancels echo while it plays PC audio.

**Clock drift.** The phone and the PC count seconds differently. `DriftBuffer` learns the difference and resamples by up to
3 %, so the delay neither grows nor runs dry.

**Fixed camera pace.** DirectShow stamps frames at the nominal rate, so frames leave on a fixed schedule whatever the
phone delivers.

**The camera stays open.** The phone opens it once and reopens it only for another lens, a resolution Safari cannot change in place, an
ended track, or proof that it froze: neither the preview nor the encoder moves although one of them did before. Settings, sound and
reconnecting never touch it. While iOS pauses it, the phone sends nothing instead of Safari's black filler.

**The camera output stays open too.** Restarting it makes softcam show readers a darkened picture, and a new size loses them. While an app
reads it, only the Shape, size and frame rate settings restart it, and the frame rate alone does so without the reader noticing. Without new
pictures the last one stays for 5 seconds, then the placeholder shows; switching the camera off or disconnecting shows it at once.

**One log for both sides.** The phone's camera, transport and encoder events go to the PC's log as `phone: ...`, with their age.

**Software decoding by default, on two threads.** On the test PC the graphics card path cost more processor time, because
every picture has to come back. Windows' decoder would otherwise start one spinning thread per core.

## Channel protocol

Frames both ways: kind byte (0 JSON, 1 binary), big-endian u32 length, payload. Headers: `x-session` (secret), `x-link`
(which stay). JSON messages have a type `t`.

- Phone to PC: `offer`, `sources`, `listen`, `volume`, `track`, `caps`, `stats`, `problem`, `log`, `pong`, `bye`. Binary: kind (0 delta
  frame, 1 key frame, 2 audio), big-endian f64 (time, or sample rate for audio), H.264 Annex B or mono PCM16.
- PC to phone: `settings`, `answer`, `useLink`, `rtcDown`, `cmd`, `idle`, `keyframe`, `ping`, `bye`. Binary: 48 kHz stereo PCM16, 20 ms.
