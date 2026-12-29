# Working on PocketCam Bridge

Rust workspace: `crates/core` (engine), `crates/vcam` (FFI to `native`), `app` (Tauri window). Read ARCHITECTURE.md first, PROGRESS.md for the
current state, PLAN.md for what comes next.

## Commands

- Build all: `scripts/build.ps1`. Test all: `scripts/test.ps1`. Set `REPLAY_BUILD=D:\omnicam-replay-target`: drive E: has little space.
- After changing dependencies: `python scripts/notices.py`.
- One suite: `node tests/e2e.mjs <release/examples folder> security|webrtc|tls|stable|outputs|camera|continuity|desktop`. Long run: `tests/soak.mjs`. Speed: `tests/bench.mjs`.
- `examples/headless.rs` is the engine without a window; it approves every phone, so never ship it.

## Rules

- `references/` holds the original projects: read only, never edit.
- No push, release or publication without the user's explicit approval.
- Never mark an iPhone, Zoom, OBS or Windows 10 test as passed unless someone did it. Edge is not Safari.
- Never bundle VB-CABLE, change the default playback device, or play the microphone into a real speaker.
- Never log pairing codes, session secrets or SDP. No outside connections.
- Update PROGRESS.md after each milestone and TEST_REPORT.md after each test.
- Keep the copyright notices of code taken from OmniCam, RustyRelay, softcam and libyuv.
- `shortcut:` comments mark deliberate limits and when to lift them.

## Traps

- Only one program at a time can feed the camera. A running headless engine or soak test spoils camera tests and benchmarks.
- That includes unit tests: every engine and `Camera` takes the same shared memory. Run `continuity`, `camera` and the soak alone.
- Safari before spring 2026 reports 0 in `getVideoPlaybackQuality()` for a live camera (WebKit bug 310007). A counter that never moves proves nothing.
- Never restart the camera output (`Camera::start` with another size) while an app reads it: softcam shows it a darkened picture.
- Do not use WebSockets on the phone page (iOS and self-signed certificates).
- Safari starts sound only from a tap, so `play()` and `resume()` must run inside the click handler.
- Media Foundation appends to a reused output buffer: reset its length first.
- Native code links the static CRT; the CMake generator is pinned to VS 2022.
- `REPLAY_LOCAL_ONLY` keeps the server on 127.0.0.1 and the app's settings in a `test` subfolder. Tests set it; keep it that way.
- The `outputs` suite mutes the default speakers for a few seconds. An interrupted desktop run can leave the camera registered for the user.
- The console code page may not be UTF-8: use `PYTHONUTF8=1`.
