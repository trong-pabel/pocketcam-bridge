# Security

## What protects you

- **Pairing.** The QR code holds a random 256-bit code that works once and expires after 5 minutes. A person at the PC must also
  choose Allow (on by default). The answer is tied to that one request.
- **Session.** The phone then gets a random 256-bit session secret, kept in memory on the PC for up to 12 hours and in the tab's
  session storage on the phone. It travels in a header, never in an address. Disconnect ends it at once. One phone at a time.
- **Encryption.** The page and channel use TLS 1.2 or 1.3, WebRTC uses DTLS-SRTP.
- **Local only.** Requests from addresses outside private ranges are refused. The installer's firewall rule covers private
  networks and the same subnet only. There is no port forwarding, STUN, TURN or relay.
- **Hostile web pages.** The `Host` header must be one of this PC's addresses (against DNS rebinding) and `Origin` must match. A strict
  content security policy allows no inline or outside script.
- **Limits.** 10 pairing attempts per minute per address, 8 KB per request, 6 MB per upload with the session checked before
  reading, bounded queues throughout. A request that stalls is dropped after 5 to 10 seconds.
- **Logs** stay on the PC and hold no codes, secrets or SDP. A test checks this.

## The certificate warning

Safari allows the camera only over HTTPS, and no public authority issues certificates for private addresses. The PC therefore
signs its own, and Safari warns once. The app does not ask you to install a certificate: that would make the phone trust this PC
for every website. To rule out an impostor, compare the fingerprint on the Security page with the one in Safari's certificate
details. The private key is stored in `%LOCALAPPDATA%\local.pocketcam-bridge`, readable by your Windows user.

## Known limits

- If you accept the warning without comparing fingerprints, someone already on your network could pose as the PC.
- Programs running as your Windows user can read the key and the camera picture.
- The server listens on all adapters so that hotspots work; the checks above and the firewall narrow it down.
- With the portable version, Windows' own firewall question decides which networks are allowed. Choose private only.
- The installer and DLLs are not code-signed.
- TLS and WebRTC use no post-quantum key exchange.

## Review of the original projects

**OmniCam** has sound basics: HTTPS, a random code, constant-time comparison, limits on attempts and sizes. Changed here: its code
stays valid as long as the app runs, there is no approval step, `Host` is not checked, and its firewall rule includes public
networks. Its update check and optional usage ping were not taken over.

**RustyRelay**'s browser mode serves plain HTTP and an unencrypted WebSocket, and needs no code: anyone on the network could listen
to the PC. Its UDP mode turns the PIN into a key with a single SHA-256, which can be guessed offline. Neither was taken over, only the
approach to capture and playback. Its GitHub update check was left out as well.

## Reporting

Please report problems privately to the maintainer before publishing them.
