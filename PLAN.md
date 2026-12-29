# Plan

| Phase | State |
| --- | --- |
| 1. Audit OmniCam and RustyRelay | Done, results in SECURITY.md |
| 2. Workspace, protocol, design | Done, ARCHITECTURE.md |
| 3. PC audio to the phone | Built and tested with Edge |
| 4. iPhone camera and virtual camera | Built and tested with Edge and DirectShow |
| 5. Microphone to VB-CABLE | Built; playing into a real cable is untested |
| 6. One desktop window, one phone page | Built and tested with Edge |
| 7. Security review, benchmarks, long run | Done, TEST_REPORT.md |
| 8. Installer and docs | Built; installing it is untested |

## Next

1. Install on a PC and go through MANUAL_TEST_CHECKLIST.md with an iPhone, Zoom and VB-CABLE.
2. Repeat on Windows 10 22H2 with the i3-9100F and Quadro K620, and compare the graphics card decoder there.
3. Fix what that finds.

## Later, only if wanted

- Code signing for the installer and DLLs.
- An own signed virtual microphone driver, to replace VB-CABLE.
- A publicly trusted certificate through a local name, to get rid of Safari's warning. This would need the internet.
