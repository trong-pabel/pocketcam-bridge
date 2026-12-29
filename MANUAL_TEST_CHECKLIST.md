# Manual test checklist

Everything here is **PENDING**: it needs a person, an administrator prompt, an iPhone or another PC. Tests that ran by themselves are in
[TEST_REPORT.md](TEST_REPORT.md). Tick what passes; for a failure, write down what you saw and the time, so it can be found in the log
(About page, Open the log folder). Allow about an hour, plus one hour for the long test.

- iPhone model and iOS version: ______________________
- Date: ______________

## A. Install (administrator)

You need the PC, the iPhone on the same Wi-Fi or router, headphones, Zoom, and a second person or device for part F.

- [ ] **A1.** Windows Settings, Network, your network: set it to **Private**. The firewall rule does not cover public networks.
- [ ] **A2.** Quit any older version from the tray first. Run `dist\PocketCam-Bridge-setup-x64.exe`. SmartScreen may warn because it is not signed: More info, Run anyway. Accept the
  administrator prompt. To check the file first, run `Get-FileHash` on it; it must match `dist\SHA256SUMS.txt`.
- [ ] **A3.** The app starts and the dashboard shows a QR code. No message says the camera is missing.
- [ ] **A4.** In "Windows Defender Firewall with Advanced Security", Inbound Rules, there is one rule "PocketCam Bridge": profile Private, remote
  address Local subnet.

## B. Connect

- [ ] **B1.** Scan the code with the iPhone camera and open it in Safari. Tap **Show Details**, then **visit this website**.
- [ ] **B2.** Tap **Connect**. The PC asks "Allow this phone?". Choose **Allow**. The phone shows it is connected.
  *Most important test tonight's work could not do: Safari with a certificate it does not know.*
- [ ] **B3.** Scan the same, used code again from a private tab: it is refused.
- [ ] **B4.** Connect again and choose **Don't allow**: the phone stays out.

## C. Camera

- [ ] **C1.** Switch **Camera** on and allow access. The picture appears in the PC dashboard, not rotated, stretched or mirrored by mistake.
- [ ] **C2.** Tap **Switch camera** twice: front and rear both work.
- [ ] **C3.** Try each Resolution. What the phone cannot do must be unavailable or say so. Try **Light** with the rear camera.
- [ ] **C4.** Camera page, Shape: **Follow the phone**. With no other app using the camera, turn the phone: the preview changes between 16:9 and 9:16.
- [ ] **C5.** **Zoom**: Settings, Video, Camera: PocketCam Bridge. The picture is smooth.
  *29 December: the picture from an iPhone (iOS 18) reached a Zoom meeting over WebRTC. Zoom cropped the upright picture to a landscape strip.
  Repeat with Camera page, Shape: Landscape 16:9, and "Fill the frame" off. Smoothness was not reported.*
- [ ] **C5a.** *New in 0.1.1, the fix for the picture that went black.* Camera on at 720p, Zoom showing it. Put the phone down and **do not touch
  it for 10 minutes**. The preview never turns black or shrinks, the buttons do not move, and Zoom never darkens.
  Note the time of anything you see. Version 0.1.0 reopened the camera about every 15 seconds.
- [ ] **C5b.** While Zoom shows the camera: switch microphone and PC audio on and off, move volume sliders on the PC, and scroll the phone page.
  The picture goes on and the page keeps its place.
- [ ] **C5c.** Turn the phone upright and sideways, then change a volume on the PC: Zoom does not darken.
- [ ] **C5d.** Open Siri or take a short call, then return to the page. The phone says "Paused by the phone", Zoom shows the placeholder after about
  5 seconds, and the picture returns without choosing the camera again in Zoom.
- [ ] **C5e.** Open the log (About page): between "camera: opened" and your own actions there is no line "camera: reopening".
- [ ] **C6.** The same in OBS (Video Capture Device), Discord, and Google Meet in a browser. Only one app at a time is needed.

## D. PC audio

- [ ] **D1.** Play music on the PC. Tap **Start listening**. You hear it on the iPhone, in stereo with headphones.
- [ ] **D2.** PC audio page, Mode: **Stable**. It still plays, without clicks, with a longer delay.
- [ ] **D3.** Switch on **Silence this PC's speakers**: the PC goes quiet, the phone does not. Switch PC audio off: the PC is audible again.

## E. Microphone (installs a driver)

- [ ] **E1.** Install [VB-CABLE](https://vb-audio.com/Cable/) as administrator and restart. Check that Windows still plays through your speakers.
- [ ] **E2.** Switch **Microphone** on. The level moves when you talk.
- [ ] **E3.** Zoom, Settings, Audio, Microphone: **CABLE Output**, then Test Mic. Your voice is clear, without crackling.
- [ ] **E4.** Mute and unmute the microphone on the phone, then on the PC.

## F. Everything together

- [ ] **F1.** Camera, microphone and PC audio on, headphones in, in a Zoom call for 5 minutes. All three work.
- [ ] **F2.** The other person talks: they do not hear themselves.
- [ ] **F3.** Lips and voice match for the other person.
- [ ] **F4.** Wi-Fi off on the phone for 15 seconds, then on. Everything returns. Did sound need a tap? ____
- [ ] **F5.** Lock and unlock the phone. Camera and sound return after going back to the page.
- [ ] **F6.** Unplug the router's internet line and reload the page. It still connects.
- [ ] **F7.** One hour with all three on. Memory on the Performance page after 5 minutes: ______ after 60: ______

## G. The other PC (Windows 10 22H2, i3-9100F, Quadro K620)

- [ ] **G1.** A2, B1, B2, C1, C5, D1 and E3 there.
- [ ] **G2.** With 1080p running, note the processor use on the Performance page: ______ With "Decode video on the graphics card" on: ______

## H. Uninstall (administrator)

- [ ] **H1.** Quit the app from the tray. Windows Settings, Apps, PocketCam Bridge, Uninstall.
- [ ] **H2.** Zoom no longer lists the camera, after restarting Zoom.
- [ ] **H3.** The firewall rule from A4 is gone. VB-CABLE and any other cameras are still there.

## If something fails

- The page does not open: check A1, turn off VPN and iCloud Private Relay, avoid guest Wi-Fi, or pick another address on the Network page.
- It opens but does not connect: note the exact message on the phone.
- Try the portable version (`dist\PocketCam-Bridge-portable-x64.zip`) if the installer is the problem.
