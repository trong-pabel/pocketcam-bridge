# Test report

Version 0.1.0, 28 and 29 December 2026. Test PC: Windows 11 Home, Core i7-12700H, Iris Xe, USB headset. The "phone" is headless
Microsoft Edge 159 with a fake camera and microphone, on the same PC. **Edge is not Safari.** What was seen with a real iPhone is in the last column.

The app was called OmniCam Replay until 29 December 2026. Results from before the rename, including the benchmarks and the 60-minute run, come from that
build. After it, the unit tests and all end-to-end suites but `outputs` ran again and passed; the installer was built but not run under the new name.

## Acceptance tests

| # | Test | Automated, with Edge | With an iPhone |
| --- | --- | --- | --- |
| 1 | Connect from the QR address | Passed | Passed: iPhone, iOS 18, over WebRTC on Wi-Fi (29 December, user screenshot) |
| 2 | Front and rear camera | Not covered: Edge has one fake camera | **PENDING** |
| 3 | Portrait and landscape | Passed for the camera output (real 9:16, 720x1280) | **PENDING**: turning the phone |
| 4 | Camera in Zoom | Passed in a 64- and 32-bit DirectShow test program | Picture arrives in a Zoom meeting (29 December), but Zoom crops it when upright; whole picture in Zoom, OBS, Discord, Meet **PENDING** |
| 5 | Microphone in Zoom through VB-CABLE | Passed as far as decoding; VB-CABLE is not installed here | **PENDING** |
| 6 | PC audio on the phone | Passed, low latency and stable | **PENDING** |
| 7 | All three together | Passed | **PENDING** |
| 8 | Wi-Fi drops and comes back | Passed by cutting the connection | **PENDING** with real Wi-Fi |
| 9 | Mute each direction | Passed on the phone page | **PENDING** |
| 10 | Switch output devices | Passed | Not needed |
| 11 | No feedback loop | Passed: capturing a cable is refused by name (unit test) | **PENDING** as heard in a call |
| 12 | Works without internet | The program opens no outside connection; not tried with the internet cut | **PENDING** |
| 13 | Invalid, used and expired codes refused | Passed; expiry as a unit test | Not needed |
| 14 | Clean install and uninstall | Installed by the user on Windows 11 under the old name (29 December); uninstall and the renamed installer **PENDING** | Not needed |
| 15 | 60 minutes | Passed, see below | **PENDING** |
| 16 | Windows 10 22H2, i3-9100F, Quadro K620 | **PENDING** | **PENDING** |

## Release packages

Checked without installing them: the installer's program is the built one (3 bytes differ, where the bundler marks the package type), both camera DLLs are
identical to the build, Microsoft Defender finds no threats, and the program needs no Visual C++ runtime. The desktop checks passed on the program
unpacked from the portable zip. The build no longer contains the folder names, and so the Windows user name, of the PC it was built on.

All test servers listened on 127.0.0.1 only, confirmed by watching their sockets.

Also passed: approval dialog (allow and decline), camera switched on from the PC, 720p to 1080p while running, a frozen camera reopened, a
page reload keeping the session, closing to the tray and reopening, a second start showing the same window, start with Windows off by
default, speakers silenced and given back after a crash, no codes or secrets in the log.

Totals: 20 unit tests and 66 end-to-end checks, all passed (`scripts/test.ps1`).

60-minute run, all three directions, simulated phone, final engine: memory 52.0 MB at the start and 53.0 MB at the end, 2 of 3600 seconds below the
mark, no audio dropped, and it came back after all 5 connection cuts. The fake camera delivered about 20 fps, and no other program read the
virtual camera during the run, so it does not show the load of a real call.

## Measurements

Same browser, same generated 30 fps picture, same DirectShow reader. Processor time is in percent of **one** core, over 9 seconds. It varied up to
twofold between runs on this laptop (mixed core types, changing clock speed), so ranges are given where there were several runs.

| | PocketCam Bridge | OmniCam (installed version) |
| --- | --- | --- |
| Setup file | 6.4 MB | not measured |
| Window usable after start | 0.5 to 2.0 s | 1.0 to 1.2 s |
| Idle, window open | 2 to 6 %, 195 to 207 MB | 1 to 3 %, 278 to 301 MB |
| Phone connected, in the tray | 0.5 %, 31 MB | not measured |
| Microphone only, in the tray | 0.8 %, 31 MB | not measured |
| PC audio only, in the tray | 1.8 %, 32 MB | does not have it |
| Camera 720p30, in the tray | 18 %, 45 MB | not measured |
| Camera 1080p30, in the tray | 19 to 27 %, 57 to 59 MB | 2 to 4 %, 377 to 379 MB |
| Camera 1080p30, window open | 31 %, 266 MB | 13 to 16 %, 466 to 470 MB |
| All three at 1080p30, in the tray | 36 to 54 %, 57 to 59 MB | does not have it |
| Camera delay, WebRTC (median) | 18 ms | 21 to 27 ms |
| Camera delay, HTTPS fallback (median) | 33 ms | not measured |

Memory is private memory of the program and everything it started. **OmniCam uses less processor time for video**, because Chromium decodes on the
graphics card. The same in this program cost more here (about 50 % against 41 %), so it is off by default; it may pay off on another PC.

| PC audio delay (median) | |
| --- | --- |
| PocketCam Bridge, low latency | 201 ms |
| PocketCam Bridge, stable with 250 ms buffer | 383 ms |
| RustyRelay in a browser, "Low" | 211 ms |
| RustyRelay in a browser, "Stable" | 252 ms |

About 124 ms of each is this USB headset and Windows, before any program gets the sound: that is what the capture alone measured.
RustyRelay's command-line version used 1 to 2 % and 2 MB, without encryption or compression.

Delays leave out Wi-Fi, the iPhone's camera and encoder, and the app showing the picture. **Not measured:** real glass-to-glass delay, sound against
picture, packet loss on Wi-Fi, battery use.

## Found and fixed while testing

- The decoder stopped after one picture (reused buffer).
- Changing camera or microphone restarted PC audio.
- After declining, a quick click could answer for the next phone. Answers now belong to one request.
- The camera ran at up to 40 fps when 30 were promised.
- A frozen camera stayed frozen. It is opened again after 6 seconds.
- Windows' decoder started a spinning thread per core.
- 300 connections that each sent half a request stayed open for ever. They are now dropped after seconds.
- The program contained the Windows user name of the build PC in 1,404 compiler paths. The build removes them.
- The page depended on a WebSocket, which iOS may refuse with a self-signed certificate. Replaced before any iPhone test.

## Manual tests

All are PENDING. The steps are in [MANUAL_TEST_CHECKLIST.md](MANUAL_TEST_CHECKLIST.md).
