// The phone side. No framework, no build step, nothing loaded from elsewhere.
// Camera handling and the TLS video path follow OmniCam's phone page (MIT, (c) 2026 Orest Zogju).
const $ = (id) => document.getElementById(id);
const PRESETS = {
  '480p': [848, 480, 30], '720p': [1280, 720, 30], '720p60': [1280, 720, 60], '1080p': [1920, 1080, 30], '4k': [3840, 2160, 30],
};
const params = new URLSearchParams(location.search);
const token = params.get('t') ?? '';
/** `link=1` skips WebRTC, for testing the TLS path. */
let useLink = params.get('link') === '1';

let session = '';
try { session = sessionStorage.getItem('session') ?? ''; } catch { /* storage is off */ }
const saveSession = (s) => {
  session = s;
  try { s ? sessionStorage.setItem('session', s) : sessionStorage.removeItem('session'); } catch { /* storage is off */ }
};

let ws = null; // the Channel to the PC
let wanted = false; // stay connected
let retries = 0;
let pc = null;
let senders = {};
let rtcTimer = 0;
let rtcTries = 0;
let idle = false;
let config = { camera: true, echo: 'auto', audioMode: 'low', bufferMs: 250 };

let camStream = null;
let facing = 'user';
let torchOn = false;
let micTrack = null;
let micMuted = false;
let listening = false;
let listenMuted = false;
let ctx = null; // audio: the mic meter and the TLS path
let worklets = null;
let player = null;
let capture = null;
let meterNode = null;
let wakeLock = null;

const camTrack = () => camStream?.getVideoTracks()[0] ?? null;
const send = (m) => { if (ws?.readyState === WebSocket.OPEN) ws.send(JSON.stringify(m)); };

/** Lines for the PC's log, so both sides can be read together. Kept while the PC is away. Never codes or addresses. */
const lines = [];
function log(text) {
  console.info(text);
  lines.push({ at: Date.now(), text });
  if (lines.length > 50) lines.shift();
  sendLog();
}
function sendLog() {
  if (ws?.readyState !== WebSocket.OPEN) return;
  for (const l of lines.splice(0)) send({ t: 'log', text: l.text, ago: Date.now() - l.at });
}

// --- what the user sees -----------------------------------------------------------------------

function status(text, state = 'off') {
  $('status').textContent = text;
  $('status').dataset.state = state;
}
let noticeTimer = 0;
function notice(text, stay = false) {
  $('notice').textContent = text;
  $('notice').hidden = !text;
  clearTimeout(noticeTimer);
  if (text && !stay) noticeTimer = setTimeout(() => ($('notice').hidden = true), 12000);
}
function welcome(text, canConnect = true) {
  $('welcome').hidden = false;
  $('controls').hidden = true;
  $('welcome-text').textContent = text;
  $('connect').hidden = !canConnect;
  $('connect').disabled = false;
}
const press = (el, on) => el.setAttribute('aria-pressed', String(on));

function deviceName() {
  const ua = navigator.userAgent;
  const os = /iPhone OS (\d+)_(\d+)/.exec(ua);
  // Newer iPhones no longer name their iOS version there, but still name Safari's.
  const v = /Version\/(\d+)/.exec(ua);
  if (/iPhone/.test(ua)) return `iPhone (iOS ${os && +os[1] > 18 ? os[1] : v ? v[1] : os?.[1] ?? '?'})`;
  if (/iPad|Macintosh/.test(ua) && navigator.maxTouchPoints > 1) return 'iPad';
  return /Android/.test(ua) ? 'Android phone' : 'Browser';
}

function mediaError(what, err) {
  const why = {
    NotAllowedError: `Safari did not allow the ${what}. Tap the page menu in the address bar, open Website Settings, set it to Allow, then try again.`,
    NotFoundError: `This phone has no ${what} the browser can use.`,
    NotReadableError: `Another app is using the ${what}. Close it, then try again.`,
  }[err.name] ?? `The ${what} did not start (${err.name || err}). Try again.`;
  notice(why);
  send({ t: 'problem', what, reason: String(err.name || err) });
}

/** One at a time: switching the camera while it is still opening leaves iOS with a dead track. */
let queue = Promise.resolve();
const inOrder = (task) => (queue = queue.then(task).catch((e) => console.warn(e)));

// --- pairing and the channel -----------------------------------------------------------------------

/**
 * Looks like a WebSocket, but is made of ordinary HTTPS requests: iOS Safari may refuse wss: on a self-signed
 * certificate even after the user accepted it for the page. The PC talks through one response that never
 * ends; everything sent goes up in requests, one at a time, with whatever queued meanwhile.
 */
class Channel {
  readyState = WebSocket.CONNECTING;
  bufferedAmount = 0;
  #queue = [];
  #sending = false;
  #id = '';
  #stop = new AbortController();
  #heard = Date.now();
  // The PC says something every two seconds. A dead connection can take a minute to say so itself.
  #watch = setInterval(() => { if (Date.now() - this.#heard > 9000) this.#end(); }, 1000);

  async open() {
    try {
      const res = await fetch('/api/down', { method: 'POST', headers: { 'x-session': session }, body: JSON.stringify({ device: deviceName() }), signal: this.#stop.signal });
      if (res.status === 403) this.onmessage({ data: '{"t":"denied"}' });
      if (!res.ok) return this.#end();
      this.#id = res.headers.get('x-link');
      this.readyState = WebSocket.OPEN;
      const reader = res.body.getReader();
      let have = new Uint8Array(0);
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        this.#heard = Date.now();
        const all = new Uint8Array(have.length + value.length);
        all.set(have); all.set(value, have.length);
        let at = 0;
        while (all.length - at >= 5) {
          const len = new DataView(all.buffer, at + 1).getUint32(0);
          if (all.length - at - 5 < len) break;
          const body = all.slice(at + 5, at + 5 + len);
          at += 5 + len;
          this.onmessage({ data: all[at - 5 - len] ? body.buffer : new TextDecoder().decode(body) });
        }
        have = all.slice(at);
      }
    } catch { /* ended below */ }
    this.#end();
  }
  send(data) {
    const body = typeof data === 'string' ? new TextEncoder().encode(data) : new Uint8Array(data.buffer ?? data);
    const head = new Uint8Array(5);
    head[0] = typeof data === 'string' ? 0 : 1;
    new DataView(head.buffer).setUint32(1, body.length);
    this.#queue.push(head, body);
    this.bufferedAmount += body.length;
    this.#pump();
  }
  async #pump() {
    if (this.#sending) return;
    this.#sending = true;
    try {
      while (this.#queue.length) {
        const parts = this.#queue.splice(0);
        const res = await fetch('/api/up', { method: 'POST', headers: { 'x-session': session, 'x-link': this.#id }, body: new Blob(parts) });
        this.bufferedAmount = this.#queue.reduce((n, p) => n + p.length, 0);
        if (!res.ok) throw new Error(`refused: ${res.status}`);
      }
    } catch { this.#end(); }
    this.#sending = false;
  }
  #end() {
    if (this.readyState === WebSocket.CLOSED) return;
    this.close();
    this.onclose?.();
  }
  /** What was sent already still goes out. */
  close() {
    this.readyState = WebSocket.CLOSED;
    clearInterval(this.#watch);
    this.#stop.abort();
  }
}

async function connect() {
  wanted = true;
  $('connect').disabled = true;
  if (!session) {
    if (!token) return welcome('Scan the QR code in PocketCam Bridge on your PC to open this page.', false);
    status('Waiting for the PC', 'wait');
    $('welcome-text').textContent = 'Choose Allow on the PC.';
    let res, body;
    try {
      res = await fetch('/api/pair', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ token, device: deviceName() }) });
      body = await res.json();
    } catch {
      status('Not connected');
      return welcome('The PC did not answer. Check that both are on the same network, then try again.');
    }
    if (!res.ok) {
      status('Not connected');
      if (body.error === 'bad-token') return welcome('This code has expired or was already used. Scan the new one on the PC.', false);
      if (body.error === 'declined') return welcome('The PC did not allow this phone.');
      return welcome('Another phone is waiting, or there were too many tries. Wait a minute, then try again.');
    }
    saveSession(body.session);
  }
  openSocket();
}

function openSocket() {
  if (ws || !wanted) return;
  status(retries ? 'Reconnecting' : 'Connecting', 'wait');
  const s = (ws = new Channel());
  s.onmessage = ({ data }) => (typeof data === 'string' ? onMessage(JSON.parse(data)) : player?.port.postMessage(data, [data]));
  s.onclose = () => {
    if (ws !== s) return;
    ws = null;
    closeRtc();
    if (!wanted) return;
    retries++;
    status('Reconnecting', 'wait');
    setTimeout(openSocket, Math.min(5000, 400 * 1.6 ** Math.min(retries, 6)));
  };
  s.open();
}

function onMessage(m) {
  switch (m.t) {
    case 'settings': {
      const first = !retries && $('controls').hidden;
      const back = retries > 0;
      const old = config;
      config = m;
      retries = 0;
      sendLog();
      status(m.pc ? `Connected to ${m.pc}` : 'Connected', 'live');
      $('welcome').hidden = true;
      $('controls').hidden = false;
      $('cam').disabled = !m.camera;
      if (first || back || !pc && !useLink) {
        rtcTries = 0;
        startMedia();
        tellSources();
        keepAwake();
      }
      if (old.audioMode !== m.audioMode || old.bufferMs !== m.bufferMs) tellListen();
      if (old.echo !== m.echo) refreshMic();
      break;
    }
    case 'answer':
      pc?.setRemoteDescription({ type: 'answer', sdp: m.sdp }).catch((e) => fallBack(String(e)));
      break;
    case 'useLink': fallBack('no address WebRTC could use'); break;
    case 'rtcDown': if (pc) retryRtc(); break;
    case 'idle': idle = m.on; tuneVideo(); break;
    case 'keyframe': link.forceKey = true; break;
    case 'ping': send({ t: 'pong', at: m.at }); break;
    case 'cmd': inOrder(() => command(m)); break;
    case 'denied':
      saveSession('');
      stop();
      welcome(token ? 'The PC has ended this session. Scan the new QR code on the PC.' : 'Scan the QR code on the PC.', false);
      break;
    case 'bye':
      stop();
      saveSession('');
      welcome('Disconnected by the PC. Scan the QR code again to reconnect.', false);
      break;
  }
}

function stop() {
  wanted = false;
  const s = ws;
  ws = null;
  if (s) { s.onclose = null; s.close(); }
  closeRtc();
  stopCamera();
  stopMic();
  setListening(false);
  wakeLock?.release().catch(() => {});
  wakeLock = null;
  retries = 0;
  $('cam').checked = $('mic').checked = $('listen').checked = false;
  $('start-listening').hidden = true;
  status('Not connected');
}

async function command(m) {
  if ('camera' in m) await setCamera(m.camera);
  if ('mic' in m) await setMic(m.mic);
  if ('listen' in m) {
    // Safari starts sound only from a tap, unless sound is running already.
    if (m.listen && ctx?.state !== 'running') $('start-listening').hidden = false;
    else await setListening(m.listen);
  }
  if (m.preset in PRESETS && m.preset !== $('preset').value) { $('preset').value = m.preset; await applyPreset(); }
  if ((m.facing === 'user' || m.facing === 'environment') && m.facing !== facing) { facing = m.facing; await reopenCamera('other camera, from the PC'); }
  if ('torch' in m) await setTorch(m.torch);
  if (typeof m.zoom === 'number') await setZoom(m.zoom);
}

function tellSources() {
  send({ t: 'sources', camera: !!camTrack(), mic: !!micTrack });
  tellTrack();
  tellListen();
  send({ t: 'volume', v: listenMuted ? 0 : +$('volume').value });
}

// --- WebRTC -------------------------------------------------------------------------------------------

function startMedia() {
  if (useLink) startLink();
  else startRtc().catch((e) => fallBack(String(e)));
}

function closeRtc() {
  clearTimeout(rtcTimer);
  if (pc) { pc.onconnectionstatechange = null; pc.close(); }
  pc = null;
  senders = {};
  link.stop();
}

function retryRtc() {
  closeRtc();
  if (!ws) return;
  if (++rtcTries > 3) return fallBack('WebRTC keeps failing');
  setTimeout(() => { if (ws && !pc && !useLink) startMedia(); }, 500 * rtcTries);
}

/** WebRTC cannot get through here: send the media over the page's own connection instead. */
function fallBack(why) {
  log(`transport: HTTPS instead of WebRTC, ${why}`);
  closeRtc();
  useLink = true;
  startLink();
}

async function startRtc() {
  closeRtc();
  const p = (pc = new RTCPeerConnection({ iceServers: [], bundlePolicy: 'max-bundle' }));
  // All three directions are agreed on once; switching one on later only swaps its track.
  const v = p.addTransceiver('video', { direction: 'sendonly' });
  const a = p.addTransceiver('audio', { direction: 'sendonly' });
  const l = p.addTransceiver('audio', { direction: 'recvonly' });
  preferH264(v);
  senders = { video: v.sender, audio: a.sender, listen: l.receiver };
  p.ontrack = (e) => {
    if (e.transceiver === l) { $('speaker').srcObject = new MediaStream([e.track]); if (listening) playSpeaker(); }
  };
  p.onconnectionstatechange = () => {
    if (pc !== p) return;
    log(`transport: WebRTC ${p.connectionState}`);
    if (p.connectionState === 'connected') {
      clearTimeout(rtcTimer);
      rtcTries = 0;
      tuneVideo();
      tellListen();
    } else if (p.connectionState === 'failed') {
      retryRtc();
    }
  };
  await Promise.all([v.sender.replaceTrack(camTrack()?.muted ? null : camTrack()), a.sender.replaceTrack(micTrack)]);
  const offer = await p.createOffer();
  // Without this Safari decodes the PC's sound in mono.
  const opus = /a=rtpmap:(\d+) opus\/48000\/2/i.exec(offer.sdp)?.[1];
  const sdp = opus ? offer.sdp.replaceAll(new RegExp(`(a=fmtp:${opus} [^\\r\\n]*)`, 'g'), '$1;stereo=1;sprop-stereo=1') : offer.sdp;
  await p.setLocalDescription({ type: 'offer', sdp });
  await gathered(p);
  if (pc !== p) return;
  send({ t: 'offer', sdp: p.localDescription.sdp });
  rtcTimer = setTimeout(() => { if (pc === p && p.connectionState !== 'connected') fallBack('no WebRTC connection after 8 s'); }, 8000);
}

const gathered = (p) => new Promise((done) => {
  if (p.iceGatheringState === 'complete') return done();
  p.addEventListener('icegatheringstatechange', () => p.iceGatheringState === 'complete' && done());
  setTimeout(done, 1500);
});

function preferH264(t) {
  const codecs = RTCRtpSender.getCapabilities?.('video')?.codecs ?? [];
  const rank = (c) => {
    if (!/h264/i.test(c.mimeType)) return 9;
    // High profile only on Apple's hardware encoder; Chrome's software one stalls on it (OmniCam's finding).
    const high = /profile-level-id=64/i.test(c.sdpFmtpLine ?? '') === /iPhone|iPad|Macintosh/.test(navigator.userAgent);
    return (high ? 0 : 2) + (/packetization-mode=1/.test(c.sdpFmtpLine ?? '') ? 0 : 1);
  };
  try { t.setCodecPreferences([...codecs].sort((x, y) => rank(x) - rank(y))); } catch { /* the default order works too */ }
}

/** Enough for clean motion on a home network. */
function bitrate(w, h, fps) {
  const px = w * h;
  const base = px >= 3840 * 2160 ? 30e6 : px >= 1920 * 1080 ? 10e6 : px >= 1280 * 720 ? 5e6 : 2.5e6;
  return fps > 40 ? base * 1.5 : base;
}

async function tuneVideo() {
  const s = senders.video;
  if (!s || !camTrack()) return;
  const { width = 1280, height = 720, frameRate = 30 } = camTrack().getSettings();
  try {
    const p = s.getParameters();
    if (!p.encodings?.length) return;
    p.encodings[0].maxBitrate = bitrate(width, height, frameRate);
    p.encodings[0].maxFramerate = idle ? 5 : 60;
    p.degradationPreference = 'maintain-resolution';
    await s.setParameters(p);
  } catch { /* the defaults work too */ }
}

// --- camera -------------------------------------------------------------------------------------------

async function openCamera() {
  const [w, h, fps] = PRESETS[$('preset').value];
  const size = { width: { ideal: w }, height: { ideal: h } };
  const get = (video) => navigator.mediaDevices.getUserMedia({ video: { facingMode: { ideal: facing }, ...video }, audio: false });
  // Off the sender first: Safari sends black pictures for a track that has ended.
  await senders.video?.replaceTrack(null);
  camStream?.getTracks().forEach((t) => t.stop());
  camStream = null;
  if (fps > 30) {
    // iOS agrees to 60 fps and then may run at 30: ask strictly, and check.
    try {
      const s = await get({ ...size, frameRate: { min: fps - 5, ideal: fps } });
      if ((s.getVideoTracks()[0].getSettings().frameRate ?? 0) >= fps - 5) return s;
      s.getTracks().forEach((t) => t.stop());
      notice('This camera does not run at 60 fps. Using 30 fps.');
    } catch { notice('This camera does not run at 60 fps. Using 30 fps.'); }
    return get({ ...size, frameRate: { ideal: 30 } });
  }
  return get({ ...size, frameRate: { ideal: fps } });
}

async function startCamera() {
  camStream = await openCamera();
  const t = camTrack();
  try { t.contentHint = 'motion'; } catch { /* only a hint */ }
  t.onended = () => { log('camera: track ended'); if (!document.hidden) recoverCamera(t, 'its track ended'); };
  // iOS takes the camera away for a call or Siri, and gives it back by itself.
  t.onmute = t.onunmute = () => inOrder(() => pauseCamera(t));
  torchOn = false;
  const actual = t.getSettings().facingMode;
  if (actual === 'user' || actual === 'environment') facing = actual;
  if ($('cam-panel').hidden && !matchMedia('(orientation: portrait)').matches) shape(16, 9);
  $('preview').srcObject = camStream;
  $('preview').classList.toggle('mirror', facing === 'user');
  $('cam-panel').hidden = false;
  pictures = { shown: 0, sent: 0, seen: -1, at: Date.now(), wait: pictures.wait };
  countPictures();
  await senders.video?.replaceTrack(t);
  await tuneVideo();
  tellTrack();
  const s = t.getSettings();
  log(`camera: opened, ${s.width}x${s.height} at ${Math.round(s.frameRate ?? 0)} fps`);
  if (useLink) link.video(true);
}

/** Black filler that Safari sends for a paused camera must not reach the PC: send nothing instead. */
async function pauseCamera(t) {
  if (camTrack() !== t) return;
  log(`camera: ${t.muted ? 'paused' : 'resumed'} by the phone`);
  await senders.video?.replaceTrack(t.muted ? null : t);
  if (t.muted) $('cam-info').textContent = 'Paused by the phone';
  else { await tuneVideo(); tellTrack(); }
}

function stopCamera() {
  const old = camStream;
  camStream = null;
  old?.getTracks().forEach((t) => t.stop());
  $('preview').srcObject = null;
}

/** The frame around the preview keeps its shape while there is no picture, so the page does not jump. */
function shape(w, h) {
  if (!w || !h) return;
  $('stage').style.setProperty('--w', w);
  $('stage').style.setProperty('--h', h);
}
// iOS may pause it together with other sound or video on the page.
$('preview').onpause = () => { if (camTrack() && !document.hidden) $('preview').play().catch(() => {}); };
$('preview').onresize = () => shape($('preview').videoWidth, $('preview').videoHeight);

async function setCamera(on) {
  if (on === !!camTrack()) return;
  if (on && !config.camera) return;
  $('cam-info').textContent = on ? 'Starting' : 'Off';
  try {
    if (on) await startCamera();
  } catch (e) {
    stopCamera();
    on = false;
    $('cam-info').textContent = 'Off';
    mediaError('camera', e);
  }
  if (!on) {
    await senders.video?.replaceTrack(null);
    if (camTrack()) log('camera: closed');
    stopCamera();
    link.video(false);
    $('cam-panel').hidden = true;
  }
  $('cam').checked = on;
  tellSources();
}

/** Closes and opens the camera. Interrupts the picture, so only for what cannot be done while it runs. */
async function reopenCamera(why) {
  if (!camStream) return;
  log(`camera: reopening, ${why}`);
  $('cam-info').textContent = 'Restarting';
  try { await startCamera(); } catch (e) {
    mediaError('camera', e);
    await setCamera(false);
  }
}

/** Several signs of one failure ask for one restart: later ones find another track. */
function recoverCamera(t, why) {
  inOrder(async () => {
    if (!t || camTrack() !== t) return;
    send({ t: 'problem', what: 'camera', reason: 'stopped, opened again' });
    pictures.wait = 30000; // give it time before trying again
    await reopenCamera(why);
  });
}

/** Changes the size of the running camera where the browser can; Safari often cannot (OmniCam's finding). */
async function applyPreset() {
  const t = camTrack();
  if (!t) return;
  const [w, h, fps] = PRESETS[$('preset').value];
  const near = (a, b) => Math.abs(a - b) < 64;
  try {
    await t.applyConstraints({ width: { ideal: w }, height: { ideal: h }, frameRate: { ideal: fps } });
    const s = t.getSettings();
    if (near(Math.max(s.width, s.height), w) && near(Math.min(s.width, s.height), h) && Math.abs((s.frameRate ?? 0) - fps) < 5) {
      log(`camera: resized to ${s.width}x${s.height}`);
      await tuneVideo();
      return tellTrack();
    }
  } catch { /* open it anew */ }
  await reopenCamera('another resolution');
}

function tellTrack() {
  const t = camTrack();
  if (!t) return;
  const s = t.getSettings();
  const c = t.getCapabilities?.() ?? {};
  // Only what this camera really has is offered, here and on the PC.
  const zoom = c.zoom?.max > 1 ? { min: c.zoom.min, max: c.zoom.max, now: s.zoom ?? 1 } : null;
  $('torch').hidden = !c.torch;
  press($('torch'), torchOn);
  const steps = zoom ? [...(zoom.min < 1 ? [zoom.min] : []), 1, 2, 3].filter((z) => z >= zoom.min && z <= zoom.max) : [];
  $('zoom').hidden = steps.length < 2;
  $('zoom').replaceChildren(...steps.map((z) => {
    const b = document.createElement('button');
    b.textContent = `${+z.toFixed(1)}×`;
    press(b, Math.abs(z - zoom.now) < 0.05);
    b.onclick = () => inOrder(() => setZoom(z));
    return b;
  }));
  $('cam-info').textContent = `${s.width}×${s.height}, ${Math.round(s.frameRate ?? 0)} fps`;
  send({ t: 'track', width: s.width, height: s.height, fps: Math.round(s.frameRate ?? 0), facing: s.facingMode ?? facing, preset: $('preset').value });
  send({ t: 'caps', torch: !!c.torch, torchOn, zoom, zoomSteps: steps });
}

async function setTorch(on) {
  const t = camTrack();
  if (!t?.getCapabilities?.().torch) return;
  try { await t.applyConstraints({ advanced: [{ torch: on }] }); torchOn = on; } catch { notice('The light did not switch.'); }
  tellTrack();
}

async function setZoom(z) {
  const t = camTrack();
  const c = t?.getCapabilities?.().zoom;
  if (!c) return;
  await t.applyConstraints({ advanced: [{ zoom: Math.min(c.max, Math.max(c.min, z)) }] }).catch(() => {});
  tellTrack();
}

// --- microphone -----------------------------------------------------------------------------------------

/** The phone cancels echo only when it plays the PC's sound; otherwise Zoom gets the raw microphone. */
const wantEcho = () => (config.echo === 'auto' ? listening : config.echo === 'on');

async function startMic() {
  const e = wantEcho();
  const s = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: e, noiseSuppression: e, autoGainControl: e, channelCount: 1 } });
  micTrack = s.getAudioTracks()[0];
  micTrack.enabled = !micMuted;
  const mine = micTrack;
  mine.echo = e;
  mine.onended = () => { if (micTrack === mine && !document.hidden) refreshMic(true); };
  await senders.audio?.replaceTrack(mine);
  await audioReady();
  meterNode?.source.disconnect();
  const source = ctx.createMediaStreamSource(new MediaStream([mine]));
  const analyser = ctx.createAnalyser();
  analyser.fftSize = 1024;
  source.connect(analyser);
  meterNode = { source, analyser };
  if (useLink) link.audio();
}

function stopMic() {
  micTrack?.stop();
  micTrack = null;
  meterNode?.source.disconnect();
  meterNode = null;
  capture?.disconnect();
  capture = null;
}

async function setMic(on) {
  if (on === !!micTrack) return;
  try {
    if (on) await startMic();
  } catch (e) {
    on = false;
    mediaError('microphone', e);
  }
  if (!on) {
    stopMic();
    await senders.audio?.replaceTrack(null);
  }
  $('mic').checked = on;
  $('mic-panel').hidden = !on;
  $('mic-info').textContent = on ? (micMuted ? 'Muted' : 'On') : 'Off';
  tellSources();
}

/** Opens the microphone again when the echo setting has changed, or it died. */
function refreshMic(force = false) {
  if (micTrack && (force || micTrack.echo !== wantEcho())) {
    inOrder(async () => { stopMic(); await setMic(true); });
  }
}

setInterval(() => {
  if (!meterNode || document.hidden) return;
  const d = new Float32Array(meterNode.analyser.fftSize);
  meterNode.analyser.getFloatTimeDomainData(d);
  $('mic-level').value = micMuted ? 0 : Math.min(1, d.reduce((m, x) => Math.max(m, Math.abs(x)), 0));
}, 100);

// --- PC audio ---------------------------------------------------------------------------------------------

/** One AudioContext for the page. Safari lets it run only once it was resumed from a tap. */
async function audioReady() {
  if (!ctx) {
    ctx = new AudioContext({ sampleRate: 48000, latencyHint: 'interactive' });
    // A phone call pauses it, and iOS leaves it paused unless asked.
    ctx.onstatechange = () => { if (ctx.state !== 'running' && (listening || micTrack) && !document.hidden) ctx.resume().catch(() => {}); };
  }
  if (ctx.state !== 'running') await Promise.race([ctx.resume(), new Promise((r) => setTimeout(r, 800))]);
}
const loadWorklets = () => (worklets ??= ctx.audioWorklet.addModule('worklets.js'));

async function playSpeaker() {
  try { await $('speaker').play(); $('start-listening').hidden = true; } catch { $('start-listening').hidden = false; }
}

const listenVia = () => (useLink || config.audioMode === 'stable' ? 'link' : 'rtc');

async function setListening(on) {
  listening = on;
  $('listen').checked = on;
  $('listen-panel').hidden = !on;
  $('listen-info').textContent = on ? 'Starting' : 'Off';
  if (on) {
    await audioReady();
    if ('mediaSession' in navigator) navigator.mediaSession.metadata = new MediaMetadata({ title: 'PC audio', artist: 'PocketCam Bridge' });
  }
  await tellListen();
  refreshMic(); // echo cancellation follows
}

async function tellListen() {
  const via = listenVia();
  const speaker = $('speaker');
  if (listening && via === 'link') {
    speaker.muted = true;
    await loadWorklets();
    if (!player) {
      player = new AudioWorkletNode(ctx, 'player', { numberOfInputs: 0, outputChannelCount: [2] });
      player.connect(ctx.destination);
    }
    player.port.postMessage({ bufferMs: config.bufferMs });
    $('start-listening').hidden = ctx.state === 'running';
  } else {
    player?.disconnect();
    player = null;
    speaker.muted = !listening;
    if (listening) {
      // Not every Safari has this; without it WebRTC picks its own, short buffer.
      if (senders.listen && 'jitterBufferTarget' in senders.listen) senders.listen.jitterBufferTarget = 20;
      if (speaker.srcObject) await playSpeaker();
    } else {
      speaker.pause();
    }
  }
  if (listening) $('listen-info').textContent = via === 'rtc' ? 'Low latency' : `Stable, ${config.bufferMs} ms buffer`;
  send({ t: 'listen', on: listening, via });
}

// --- the TLS path: H.264 from WebCodecs and PCM, on the channel ------------------------------------------

const link = {
  on: false, forceKey: true, encoder: null, key: '', rate: 0, lastKey: 0, lastFrame: 0, lastSkip: 0, lastRate: 0, handle: 0,
  canvas: document.createElement('canvas'),

  stop() {
    this.video(false);
    capture?.disconnect();
    capture = null;
  },
  video(on) {
    this.on = on;
    $('preview').cancelVideoFrameCallback?.(this.handle);
    if (!on) {
      if (this.encoder && this.encoder.state !== 'closed') this.encoder.close();
      this.encoder = null;
      this.key = '';
      return;
    }
    if (typeof VideoEncoder === 'undefined') return notice('This browser cannot send video without WebRTC. Update iOS, or connect both devices to the same Wi-Fi.', true);
    this.forceKey = true;
    this.next();
  },
  next() {
    this.handle = $('preview').requestVideoFrameCallback(() => {
      if (!this.on) return;
      this.next();
      try { this.frame(); } catch (e) { console.warn(e); this.key = ''; }
    });
  },
  frame() {
    const v = $('preview');
    const now = performance.now();
    if (!ws || ws.readyState !== WebSocket.OPEN || (idle && now - this.lastFrame < 200)) return;
    // The element's size is upright however the phone is held; the camera's own frames are not.
    const w = v.videoWidth & ~1;
    const h = v.videoHeight & ~1;
    if (!w || !h) return;
    const fps = camTrack()?.getSettings().frameRate ?? 30;
    if (this.key !== `${w}x${h}`) {
      if (this.encoder && this.encoder.state !== 'closed') this.encoder.close();
      this.key = `${w}x${h}`;
      this.rate = bitrate(w, h, fps);
      log(`encoder: ${this.key}`);
      this.encoder = new VideoEncoder({ output: (c) => this.chunk(c), error: (e) => { log(`encoder: failed, ${e.name}`); this.key = ''; } });
      this.configure(w, h, fps);
    }
    if (this.encoder.state !== 'configured' || this.encoder.encodeQueueSize > 2) return;
    // Skip before the encoder, never after it, and send less while the network cannot keep up.
    const slow = ws.bufferedAmount > Math.max(128 * 1024, this.rate / 64);
    if (slow) {
      this.lastSkip = now;
      if (now - this.lastRate > 2000 && this.rate > 1e6) { this.rate = Math.max(1e6, this.rate * 0.7); this.lastRate = now; this.configure(w, h, fps); }
      return;
    }
    if (this.rate < bitrate(w, h, fps) && now - this.lastSkip > 5000 && now - this.lastRate > 5000) {
      this.rate = Math.min(bitrate(w, h, fps), this.rate * 1.15);
      this.lastRate = now;
      this.configure(w, h, fps);
    }
    this.lastFrame = now;
    if (this.canvas.width !== w || this.canvas.height !== h) { this.canvas.width = w; this.canvas.height = h; }
    this.canvas.getContext('2d', { alpha: false }).drawImage(v, 0, 0, w, h);
    const f = new VideoFrame(this.canvas, { timestamp: Math.round(now * 1000), alpha: 'discard' });
    const keyFrame = this.forceKey || now - this.lastKey > 4000;
    if (keyFrame) { this.forceKey = false; this.lastKey = now; }
    this.encoder.encode(f, { keyFrame });
    f.close();
  },
  configure(width, height, framerate) {
    const rate = width * height * framerate;
    const level = rate <= 1920 * 1080 * 31 ? '28' : rate <= 1920 * 1080 * 61 ? '2a' : '33';
    this.encoder.configure({ codec: `avc1.4200${level}`, width, height, framerate, bitrate: Math.round(this.rate), latencyMode: 'realtime', avc: { format: 'annexb' } });
    this.forceKey = true;
  },
  chunk(c) {
    const b = new Uint8Array(9 + c.byteLength);
    b[0] = c.type === 'key' ? 1 : 0;
    new DataView(b.buffer).setFloat64(1, c.timestamp);
    c.copyTo(b.subarray(9));
    if (ws?.readyState === WebSocket.OPEN) ws.send(b);
  },
  async audio() {
    capture?.disconnect();
    capture = null;
    if (!micTrack || !meterNode) return;
    await audioReady();
    await loadWorklets();
    if (!meterNode) return;
    capture = new AudioWorkletNode(ctx, 'capture');
    capture.port.onmessage = ({ data }) => {
      if (!ws || ws.readyState !== WebSocket.OPEN || ws.bufferedAmount > 512 * 1024) return;
      const b = new Uint8Array(9 + data.byteLength);
      b[0] = 2;
      new DataView(b.buffer).setFloat64(1, ctx.sampleRate);
      b.set(new Uint8Array(data), 9);
      ws.send(b);
    };
    // Silent output: Safari does not run a node that leads nowhere.
    const mute = ctx.createGain();
    mute.gain.value = 0;
    meterNode.source.connect(capture).connect(mute).connect(ctx.destination);
  },
};

function startLink() {
  if (camTrack()) link.video(true);
  if (micTrack) link.audio();
  tellListen();
}

// --- staying alive --------------------------------------------------------------------------------------------

async function keepAwake() {
  try {
    if (!wakeLock || wakeLock.released) wakeLock = await navigator.wakeLock?.request('screen');
  } catch { /* low power mode refuses it */ }
}

document.addEventListener('visibilitychange', () => {
  if (wanted) log(`page: ${document.visibilityState}`);
  if (document.hidden || !wanted) return;
  keepAwake();
  if (listening || micTrack) ctx?.resume().catch(() => {});
  if (listening) playSpeaker();
  // iOS ends the tracks while the page is away.
  if (camTrack()?.readyState === 'ended') recoverCamera(camTrack(), 'it ended while the page was away');
  if (camTrack()) $('preview').play().catch(() => {});
  if (micTrack && micTrack.readyState !== 'live') refreshMic(true);
  if (!ws) openSocket();
});

// A camera can stop delivering pictures while its track still says "live". Reopening it interrupts the picture, so
// that takes proof: neither the preview nor the encoder moves, and one of them did move before. A counter that never
// moves proves nothing: Safari before 2026 reports no frames at all in getVideoPlaybackQuality() for a live camera.
let pictures = { shown: 0, sent: 0, seen: -1, at: 0, wait: 8000 };
let counting = 0;
function countPictures() {
  const v = $('preview');
  v.cancelVideoFrameCallback?.(counting);
  counting = v.requestVideoFrameCallback?.(() => { pictures.shown++; countPictures(); }) ?? 0;
}
setInterval(() => {
  const t = camTrack();
  const n = pictures.shown + pictures.sent;
  // Paused by iOS: normally it comes back by itself.
  const wait = t?.muted ? 30000 : pictures.wait;
  if (!t || document.hidden || !t.muted && n !== pictures.seen) {
    pictures.seen = n;
    pictures.at = Date.now();
  } else if (n > 0 && Date.now() - pictures.at > wait) {
    pictures.at = Date.now();
    recoverCamera(t, t.muted ? 'paused for 30 s' : `no new pictures for ${wait / 1000} s`);
  }
}, 1000);

let last = null;
setInterval(async () => {
  if (!pc || pc.connectionState !== 'connected') return;
  const now = { pc, at: performance.now(), frames: 0, bytes: 0, jitter: 0, n: 0 };
  let limited = '';
  (await pc.getStats()).forEach((r) => {
    if (r.type === 'outbound-rtp' && r.kind === 'video') { now.frames = r.framesEncoded ?? 0; now.bytes = r.bytesSent ?? 0; limited = r.qualityLimitationReason ?? ''; }
    if (r.type === 'inbound-rtp' && r.kind === 'audio') { now.jitter = r.jitterBufferDelay ?? 0; now.n = r.jitterBufferEmittedCount ?? 0; }
  });
  if (last?.pc === pc) {
    const s = (now.at - last.at) / 1000;
    pictures.sent += Math.max(0, now.frames - last.frames);
    const n = now.n - last.n;
    send({
      t: 'stats', fps: Math.round((now.frames - last.frames) / s), kbps: Math.round(((now.bytes - last.bytes) * 8) / s / 1000), limited,
      audioBufferMs: n > 0 ? Math.round(((now.jitter - last.jitter) / n) * 1000) : null,
    });
  }
  last = now;
}, 2000);

// --- buttons -----------------------------------------------------------------------------------------------------

$('connect').onclick = connect;
$('disconnect').onclick = () => {
  send({ t: 'bye' });
  stop();
  welcome('Disconnected. Tap Connect to come back.');
};
$('cam').onchange = (e) => inOrder(() => setCamera(e.target.checked));
$('mic').onchange = (e) => { const on = e.target.checked; if (on) audioReady(); inOrder(() => setMic(on)); };
$('listen').onchange = (e) => { const on = e.target.checked; if (on) { audioReady(); primeSpeaker(); } inOrder(() => setListening(on)); };
$('start-listening').onclick = () => { audioReady(); primeSpeaker(); inOrder(() => setListening(true)); };
/** Must run inside the tap itself: Safari then lets the element play later as well. */
function primeSpeaker() {
  $('speaker').muted = false;
  $('speaker').play().then(() => ($('start-listening').hidden = true), () => {});
}
$('flip').onclick = () => inOrder(() => { facing = facing === 'user' ? 'environment' : 'user'; return reopenCamera('other camera'); });
$('torch').onclick = () => inOrder(() => setTorch(!torchOn));
$('preset').onchange = () => inOrder(applyPreset);
$('mic-mute').onclick = () => {
  micMuted = !micMuted;
  if (micTrack) micTrack.enabled = !micMuted;
  press($('mic-mute'), micMuted);
  $('mic-info').textContent = micMuted ? 'Muted' : 'On';
};
$('listen-mute').onclick = () => {
  listenMuted = !listenMuted;
  press($('listen-mute'), listenMuted);
  send({ t: 'volume', v: listenMuted ? 0 : +$('volume').value });
};
$('volume').oninput = () => { if (!listenMuted) send({ t: 'volume', v: +$('volume').value }); };

if (!navigator.mediaDevices) welcome('This browser cannot use the camera here. Open the page in Safari.', false);
else if (session) connect(); // a reload: the PC still knows us
else if (!token) welcome('Scan the QR code in PocketCam Bridge on your PC to open this page.', false);
