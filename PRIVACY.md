# Privacy

PocketCam Bridge has no accounts, telemetry, advertising, crash uploads or update checks. Picture and sound go straight between the
phone and the PC, are never stored, and never leave your network.

**Stored on the PC**, in `%LOCALAPPDATA%\local.pocketcam-bridge`: settings, this PC's certificate and key, a log of technical events of the PC and the phone page (up to
about 1 MB before it is replaced at the next start), and WebView2's cache. The uninstaller offers to delete it.

**Stored on the phone:** a session secret, until the tab closes.

**Connections.** The program itself opened no outside connection in an audit of its sockets. Two things around it can:

- The window is drawn by Microsoft's WebView2. While the window was open, WebView2's host process made one connection to a Microsoft 365
  address on the test PC, even with its network features switched off. Close the window to the tray and WebView2 ends.
- The installer downloads WebView2 from Microsoft if Windows lacks it.

The link to VB-CABLE opens your browser only when you press it.
