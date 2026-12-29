# Progress

Last update: 29 December 2026.

## Done

- Engine: HTTPS server, pairing with approval, WebRTC, HTTPS fallback, H.264 decoding, virtual camera, microphone, PC audio both ways of sending.
- Phone page and desktop window with all settings pages, tray, autostart (off), themes.
- Installer and portable zip in `dist/` (not signed, not published). Build and test scripts.
- Unit, end-to-end, output device and speaker tests pass. Benchmarks against OmniCam and RustyRelay. Security review. All documents.

## Current

- Renamed from OmniCam Replay to PocketCam Bridge, with a new camera ID, so both versions can be installed side by side.
- 0.1.1 fixes the camera that restarted itself and the picture that darkened in Zoom (causes in TEST_REPORT.md). On branch `fix/camera-interruptions`.
  It still has to be confirmed with the iPhone and Zoom: checklist C5a to C5e.
- Waiting for the manual tests. Everything that needs no person is done.

## Remaining

- Install and uninstall test (needs an administrator prompt). PENDING.
- Everything with an iPhone, Zoom, OBS, VB-CABLE and Windows 10: steps in MANUAL_TEST_CHECKLIST.md. All PENDING.

## State of the development PC

- Rust in `%USERPROFILE%\.cargo`, build files in `D:\omnicam-replay-target`. The camera is not registered. VB-CABLE is not installed.
- Git: work on branches, push them to `pocketcam-bridge` on GitHub; the owner merges into `main`. No release was published from here.
