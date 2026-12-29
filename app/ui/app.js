// The desktop window. It only shows what the engine reports and passes clicks on; no state of its own.
const invoke = window.__TAURI__.core.invoke;
const $ = (id) => document.getElementById(id);
const all = (sel) => document.querySelectorAll(sel);
let s = null; // the latest snapshot
let devices = { outputs: [] };
let shownUrl = '';
let failure = '';
let failureTimer = 0;

async function call(name, args) {
  try { return await invoke(name, args); } catch (e) {
    failure = String(e);
    clearTimeout(failureTimer);
    failureTimer = setTimeout(() => (failure = ''), 10000);
  }
}
const command = (cmd) => call('command', { cmd });

// --- pages and settings --------------------------------------------------------------------------

function go(page) {
  for (const p of all('.page')) p.hidden = p.id !== page;
  for (const b of all('nav button')) b.dataset.page === page ? b.setAttribute('aria-current', 'page') : b.removeAttribute('aria-current');
  loadDevices();
}
for (const b of all('nav button')) b.onclick = () => go(b.dataset.page);

const valueOf = (el) => (el.type === 'checkbox' ? el.checked : el.type === 'range' || 'number' in el.dataset ? Number(el.value) : el.value);
for (const el of all('[data-setting]')) {
  el.addEventListener(el.type === 'range' ? 'input' : 'change', async () => {
    if (!el.checkValidity()) return;
    await call('update', { patch: { [el.dataset.setting]: valueOf(el) } });
  });
}

function fillSettings() {
  for (const el of all('[data-setting]')) {
    if (el === document.activeElement && el.type !== 'checkbox') continue; // the user is on it
    const v = s.settings[el.dataset.setting];
    if (el.type === 'checkbox') el.checked = v;
    else if (el.value !== String(v)) el.value = String(v);
  }
  for (const o of all('output[data-for]')) o.textContent = s.settings[o.dataset.for];
  document.documentElement.dataset.theme = s.settings.theme;
  if ($('autostart') !== document.activeElement) $('autostart').checked = s.autostart;
}

function options(select, list) {
  const key = JSON.stringify(list);
  if (select.dataset.key === key) return;
  select.dataset.key = key;
  select.replaceChildren(...list.map(([value, text]) => new Option(text, value)));
  if (s) select.value = s.settings[select.dataset.setting];
}

async function loadDevices() {
  devices = (await call('devices')) ?? devices;
  const cables = devices.outputs.filter((d) => d.cable);
  const real = devices.outputs.filter((d) => !d.cable);
  options($('mic-device'), [['', cables.length ? 'First one found' : 'None installed'], ...cables.map((d) => [d.id, d.name])]);
  options($('audio-device'), [['', 'Windows default output'], ...real.map((d) => [d.id, d.name])]);
}

// --- the dashboard -----------------------------------------------------------------------------------

const rate = (k) => (k >= 1000 ? `${(k / 1000).toFixed(1)} Mbit/s` : `${Math.round(k)} kbit/s`);

function notices() {
  const list = [];
  const add = (text, label, act) => list.push([text, label, act]);
  if (failure) add(failure);
  if (s.server_error) add(`The phone page could not start: ${s.server_error}`);
  if (!s.url && !s.server_error) add('This PC has no network the phone could reach. Connect it to your router or to the phone\'s hotspot.');
  if (s.settings.camera_enabled && !s.camera.registered) add('Other apps cannot see the camera yet.', 'Add camera', () => call('register_camera', { on: true }));
  if (s.camera.error) add(`The camera could not start: ${s.camera.error}`);
  if (s.camera.decode_error) add(s.camera.decode_error);
  if (s.peer?.mic && s.mic.error) add(s.mic.error, 'Set up', () => go('microphone'));
  if (s.audio.error) add(s.audio.error);
  if (devices.default_is_cable) add('Windows plays all sound into the virtual cable, so others would hear it as your microphone. Choose your speakers as the default output.', 'Sound settings', () => call('open', { what: 'sound' }));
  if (s.rejected) add(`A connection was refused: ${s.rejected}.`);
  const key = JSON.stringify(list.map((n) => n.slice(0, 2)));
  if ($('notices').dataset.key === key) return;
  $('notices').dataset.key = key;
  $('notices').replaceChildren(...list.map(([text, label, act]) => {
    const p = document.createElement('p');
    p.append(Object.assign(document.createElement('span'), { textContent: text }));
    if (label) p.append(Object.assign(document.createElement('button'), { textContent: label, onclick: act }));
    return p;
  }));
}

let asked = {}; // what was requested and when, until the phone reports it
function capabilities() {
  const p = s.peer;
  const on = { camera: !!p?.camera, mic: !!p?.mic, listen: !!p?.listen };
  for (const b of all('.toggle')) {
    const cap = b.dataset.cap;
    if (asked[cap]?.want === on[cap] || Date.now() - (asked[cap]?.at ?? 0) > 6000) delete asked[cap];
    b.disabled = !p || !!asked[cap] || (cap === 'camera' && !s.settings.camera_enabled);
    b.textContent = asked[cap] ? 'Asking the phone' : on[cap] ? 'Stop' : 'Start';
  }
  const c = s.camera;
  $('cam-line').textContent = !s.settings.camera_enabled ? 'Switched off in Camera settings.'
    : on.camera && c.source_width ? `From the phone ${c.source_width}×${c.source_height}, to apps ${c.width}×${c.height}${c.in_use ? ', in use by an app' : ''}`
    : 'Off. Apps show a placeholder picture.';
  $('cam-controls').hidden = !on.camera;
  $('mic-line').textContent = !on.mic ? 'Off' : s.mic.output?.device ? `Playing into ${s.mic.output.device}` : 'Received, but there is no virtual cable to play it into.';
  $('mic-level').value = s.mic.level;
  $('audio-line').textContent = asked.listen?.want ? 'Tap Start listening on the phone. Safari starts sound only from a tap.'
    : on.listen ? `Playing ${s.audio.device} on the phone, ${p.listen === 'rtc' ? 'low latency' : `${s.settings.audio_buffer_ms} ms buffer`}` : 'Off';
  $('audio-level').value = s.audio.level;

  const track = p?.info.track;
  const caps = p?.info.caps;
  if (track && $('preset') !== document.activeElement) $('preset').value = track.preset;
  $('torch').hidden = !caps?.torch;
  $('torch').setAttribute('aria-pressed', !!caps?.torchOn);
  const steps = caps?.zoomSteps?.length > 1 ? caps.zoomSteps : [];
  const key = JSON.stringify([steps, caps?.zoom?.now]);
  if ($('zoom').dataset.key !== key) {
    $('zoom').dataset.key = key;
    $('zoom').replaceChildren(...steps.map((z) => {
      const b = Object.assign(document.createElement('button'), { textContent: `${+z.toFixed(1)}×`, onclick: () => command({ zoom: z }) });
      b.setAttribute('aria-pressed', Math.abs(z - caps.zoom.now) < 0.05);
      return b;
    }));
  }
}

function stats() {
  const p = s.peer;
  const c = s.camera;
  const live = (on, text) => (on ? text : 'none');
  const rows = [
    ['Resolution', live(p?.camera && c.source_width, `${c.source_width}×${c.source_height}`)],
    ['Frames', live(p?.camera, `${c.fps.toFixed(0)} fps`)],
    ['Video', live(p?.camera, rate(c.kbps))],
    ['Microphone', live(p?.mic, rate(s.mic.kbps))],
    ['PC audio', live(p?.listen, rate(s.audio.kbps))],
    ['Round trip', live(p, `${s.network.rtt_ms.toFixed(1)} ms`)],
    ['Packet loss', live(p, `${s.network.loss_pct.toFixed(1)} %`)],
    ['Skipped frames', String(c.dropped)],
    ['Processor', `${s.process.cpu_pct.toFixed(1)} %`],
    ['Memory', `${s.process.ram_mb.toFixed(0)} MB`],
  ];
  const dl = $('stats');
  if (!dl.children.length) {
    dl.replaceChildren(...rows.map(([k]) => {
      const d = document.createElement('div');
      d.append(Object.assign(document.createElement('dt'), { textContent: k }), document.createElement('dd'));
      return d;
    }));
  }
  rows.forEach(([, v], i) => (dl.children[i].lastChild.textContent = v));
}

let asking = 0; // the request the dialog is about
async function pairing() {
  const p = s.peer;
  $('pairing').hidden = !!p;
  $('phone').hidden = !p;
  if (p) {
    $('phone-name').textContent = p.name;
    const min = Math.floor(p.seconds / 60);
    $('phone-info').textContent = `${p.ip}, connected ${min ? `${min} min` : 'just now'}, over ${p.transport}${p.info.problem ? `. The phone reports: ${p.info.problem.what} ${p.info.problem.reason}` : ''}`;
  }
  $('address').textContent = s.url ?? 'No network';
  $('code-left').textContent = s.url ? `Works once, for another ${Math.floor(s.code_seconds / 60)}:${String(s.code_seconds % 60).padStart(2, '0')}` : '';
  if (s.url && s.url !== shownUrl) {
    shownUrl = s.url;
    const svg = await call('qr');
    if (svg) $('qr').src = `data:image/svg+xml,${encodeURIComponent(svg)}`;
  }
  $('qr').hidden = !s.url;

  const ask = $('ask');
  if (s.pending && s.pending.id !== asking) {
    asking = s.pending.id;
    $('ask-text').textContent = `${s.pending.name} at ${s.pending.ip} wants to connect.`;
    if (!ask.open) ask.showModal();
    $('deny').focus();
  } else if (!s.pending && ask.open) {
    ask.close(); // it gave up waiting
  }
}

function details() {
  $('registered').textContent = s.camera.registered ? 'The PocketCam Bridge camera is installed.' : 'The PocketCam Bridge camera is not installed.';
  $('register').hidden = s.camera.registered;
  $('cable-state').textContent = devices.cable_missing ? 'No virtual cable is installed.' : `Installed: ${devices.outputs.filter((d) => d.cable).map((d) => d.name).join(', ')}.`;
  options($('adapter'), [['', 'Automatic'], ...s.adapters.map((a) => [a.ip, `${a.ip}, ${a.name} (${a.kind})`])]);
  $('net-state').textContent = s.url ? `The phone page is at ${new URL(s.url).origin}.` : 'The phone page is not reachable.';
  $('fingerprint').textContent = s.fingerprint;
  $('decoder').textContent = s.peer?.camera ? `Now decoding on the ${s.camera.hardware ? 'graphics card' : 'processor'}: ${s.camera.decode_ms.toFixed(1)} ms per frame, and ${s.camera.convert_ms.toFixed(1)} ms to prepare it for the camera.` : '';
  $('version').textContent = s.version;
}

async function refresh() {
  try {
    s = await invoke('snapshot');
    fillSettings(); notices(); capabilities(); stats(); details();
    await pairing();
  } catch (e) { console.error(e); }
  setTimeout(refresh, document.hidden ? 2000 : 400);
}

/** Pictures only while someone can see them: the engine stops making them two seconds after the last request. */
async function drawPreview() {
  const visible = !document.hidden && !$('dashboard').hidden && s?.peer?.camera;
  if (visible) {
    const b = await invoke('preview').catch(() => null);
    if (b?.byteLength > 8) {
      const [w, h] = new Uint32Array(b, 0, 2);
      const c = $('preview');
      if (c.width !== w || c.height !== h) { c.width = w; c.height = h; }
      c.getContext('2d').putImageData(new ImageData(new Uint8ClampedArray(b, 8), w, h), 0, 0);
      c.hidden = false;
      $('no-picture').hidden = true;
    }
  } else if (!s?.peer?.camera) {
    $('preview').hidden = true;
    $('no-picture').hidden = false;
  }
  setTimeout(drawPreview, visible ? 80 : 500);
}

// --- buttons --------------------------------------------------------------------------------------------

for (const b of all('.toggle')) {
  b.onclick = () => {
    const cap = b.dataset.cap;
    const want = !s.peer?.[cap];
    asked[cap] = { want, at: Date.now() };
    command({ [cap]: want });
    capabilities();
  };
}
$('flip').onclick = () => command({ facing: s.peer?.info.track?.facing === 'user' ? 'environment' : 'user' });
$('torch').onclick = () => command({ torch: !s.peer?.info.caps?.torchOn });
$('preset').onchange = (e) => command({ preset: e.target.value });
$('copy').onclick = async () => { await navigator.clipboard.writeText(s.url); $('copy').textContent = 'Copied'; setTimeout(() => ($('copy').textContent = 'Copy address'), 1500); };
$('new-code').onclick = () => call('new_code');
$('disconnect').onclick = $('revoke').onclick = () => call('disconnect');
const answer = (allow) => { $('ask').close(); call('answer', { id: asking, allow }); };
$('allow').onclick = () => answer(true);
$('deny').onclick = () => answer(false);
$('ask').oncancel = () => answer(false);
$('register').onclick = () => call('register_camera', { on: true });
$('unregister').onclick = () => call('register_camera', { on: false });
$('get-cable').onclick = () => call('open', { what: 'vbcable' });
$('open-sound').onclick = () => call('open', { what: 'sound' });
$('open-logs').onclick = () => call('open', { what: 'logs' });
$('quit').onclick = () => call('quit');
$('autostart').onchange = (e) => call('set_autostart', { on: e.target.checked });

refresh();
drawPreview();
loadDevices();
setInterval(() => { if (!document.hidden) loadDevices(); }, 5000);
