# PocketCam Bridge

Use an iPhone as a webcam and microphone for a Windows PC, and hear the PC's sound on the iPhone. All three work
on their own or together. The iPhone needs no app, only Safari. Everything stays on your own network.

- **iPhone camera** appears in Zoom, OBS, Discord and browsers as a camera called "PocketCam Bridge".
- **iPhone microphone** reaches other apps through VB-CABLE, a free driver you install separately.
- **PC audio** plays on the iPhone, with low latency or with a larger buffer for poor Wi-Fi.

Status: version 0.1.0. Tested on Windows 11 with a browser standing in for the phone. The camera has reached
Zoom from a real iPhone (iOS 18); **most iPhone tests and all of Windows 10 are still open.** [TEST_REPORT.md](TEST_REPORT.md) lists what was and was not tested.

## Install

Run `PocketCam-Bridge-setup-x64.exe`. It asks for administrator rights because it adds the camera for all apps and a
firewall rule for private networks. It is not signed, so SmartScreen may warn: choose More info, then Run anyway.
There is also a portable zip, see the README inside it.

You need Windows 10 22H2 or 11 (64-bit) and iOS 17 or later. N editions of Windows also need Microsoft's Media
Feature Pack. The installer fetches Microsoft's WebView2 only if Windows does not have it.

## Connect the iPhone

1. Put both devices on the same network. The PC may use a cable, and the phone's own hotspot works too.
2. Start PocketCam Bridge and scan the QR code with the iPhone camera.
3. Safari says the connection is not private. Tap **Show Details**, then **visit this website**. This happens once
   per network; see [why](SECURITY.md#the-certificate-warning).
4. Tap **Connect**, then choose **Allow** on the PC.
5. Switch on what you want: Camera, Microphone, PC audio. Safari asks for permission the first time.

Keep the page open and the screen unlocked.

## Use it in Zoom

**Camera:** Settings, Video, Camera: **PocketCam Bridge**. Zoom crops an upright picture to a landscape strip. To show all of it, open the
Camera page in PocketCam Bridge, set Shape to **Landscape 16:9** and leave "Fill the frame" off, or hold the phone sideways.

**Microphone:** install [VB-CABLE](https://vb-audio.com/Cable/) and restart if it asks. Then, in Zoom, Settings,
Audio, Microphone: **CABLE Output**. Check that Windows still plays through your speakers and not through
"CABLE Input"; the app warns you if it does.

**PC audio:** the PC keeps playing as well. "Silence this PC's speakers" on the PC audio page mutes them only while
the phone listens. Your default output device is never changed. Use headphones when the microphone is on too.

## If something does not work

| Problem | Try |
| --- | --- |
| The page does not open | Set the PC's network to **Private** in Windows: the firewall rule does not cover public networks. Avoid guest Wi-Fi, which keeps devices apart. Turn off a VPN or iCloud Private Relay, or choose another address on the Network page. |
| Zoom does not list the camera | Restart Zoom. In the app, the Camera page says whether the camera is installed. |
| No sound on the phone | Tap **Start listening**. Check the ring/silent switch and volume, and that something plays on the chosen PC output. |
| The camera stops | Safari stops it when the phone locks or you switch apps. Come back to the page and it continues. |
| The code does not work | Each code works once, for five minutes. Scan the new one. |

## Limits

- Safari cannot run the camera in the background, and may pause sound when the phone locks.
- Whether zoom, the light, 60 fps and 4K are offered depends on what Safari reports for your iPhone.
- iOS ignores volume set by a web page, so the phone's volume slider changes the volume on the PC side.
- The phone microphone needs a virtual cable. A driver of our own would need a paid signing certificate.
- One phone at a time.
- Video uses more processor time than OmniCam does, and far less memory. See the [measurements](TEST_REPORT.md#measurements).

## Build it

```powershell
$env:REPLAY_BUILD = 'D:\pocketcam-build'   # optional: about 8 GB of build files
powershell -ExecutionPolicy Bypass -File scripts\build.ps1
```

This needs Visual Studio 2022 (C++), CMake, Rust stable (MSVC) and `cargo install tauri-cli --version ^2`. Results
land in `dist\`. `scripts\test.ps1` runs the tests and needs Node.

[Architecture](ARCHITECTURE.md), [Security](SECURITY.md), [Privacy](PRIVACY.md), [MIT license](LICENSE),
[third-party notices](THIRD_PARTY_NOTICES.md). Built on [OmniCam](https://github.com/Orest-Z/OmniCam) and
[RustyRelay](https://github.com/Sujalx77/RustyRelay).
