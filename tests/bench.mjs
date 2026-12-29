// Processor, memory and delay, next to OmniCam and RustyRelay doing the same work.
// node tests/bench.mjs <replay|omnicam|rustyrelay> , with the paths below in the environment.
// The "phone" is headless Edge playing generated footage; its own load is not counted. Everything runs on
// this PC, so there is no Wi-Fi and no iPhone encoder in the delays.
import { execFile, spawn } from 'node:child_process';
import { closeSync, existsSync, mkdirSync, openSync, writeSync } from 'node:fs';
import { join } from 'node:path';
import { attach, finish, phone, sleep, timeLimit, track, until, work } from './lib.mjs';

const { APP, BIN, VCAM_READ, OMNICAM = 'C:/Program Files/OmniCam/OmniCam.exe', RUSTYRELAY, FOOTAGE } = process.env;
const which = process.argv[2];
const reader = join(VCAM_READ, 'x64', 'Release', 'vcam_read.exe');
const run = (exe, args) => new Promise((r) => execFile(exe, args, { maxBuffer: 1 << 24 }, (e, out) => r(out)));

/** 1080p30, one second, scrolling texture: about as hard to compress as a busy camera picture. */
function footage() {
  if (existsSync(FOOTAGE)) return;
  const [w, h] = [1920, 1080];
  const big = Buffer.alloc((w + 64) * (h + 64));
  let seed = 1;
  const rnd = () => (seed = (seed * 48271) % 2147483647) / 2147483647;
  const cell = Array.from({ length: 160 * 100 }, () => 40 + rnd() * 170);
  for (let y = 0; y < h + 64; y++) for (let x = 0; x < w + 64; x++) big[y * (w + 64) + x] = cell[(y >> 4) * 160 + (x >> 4)] + rnd() * 10;
  const fd = openSync(FOOTAGE, 'w');
  writeSync(fd, `YUV4MPEG2 W${w} H${h} F30:1 Ip A1:1 C420jpeg\n`);
  const uv = Buffer.alloc((w * h) / 2, 128);
  for (let f = 0; f < 30; f++) {
    writeSync(fd, 'FRAME\n');
    const o = Math.round(32 + 30 * Math.sin((f / 30) * 2 * Math.PI));
    const y = Buffer.alloc(w * h);
    for (let r = 0; r < h; r++) big.copy(y, r * w, (r + o) * (w + 64) + o, (r + o) * (w + 64) + o + w);
    writeSync(fd, y); writeSync(fd, uv);
  }
  closeSync(fd);
}

/** Processor time and memory of a process and everything it started. */
async function tree(pid) {
  const out = await run('powershell', ['-NoProfile', '-Command', `$all = Get-CimInstance Win32_Process -Property ProcessId,ParentProcessId,KernelModeTime,UserModeTime,PrivatePageCount,WorkingSetSize; $t=[DateTime]::UtcNow.Ticks/10000; $ids=@(${pid}); do { $n=$ids.Count; $ids=@($ids + ($all | ? { $ids -contains $_.ParentProcessId }).ProcessId | ? { $_ } | sort -Unique) } while ($ids.Count -ne $n); $s=$all | ? { $ids -contains $_.ProcessId }; '{0} {1} {2} {3} {4}' -f $t, (($s | measure KernelModeTime -Sum).Sum + ($s | measure UserModeTime -Sum).Sum), ($s | measure PrivatePageCount -Sum).Sum, ($s | measure WorkingSetSize -Sum).Sum, @($s).Count`]);
  const [t, cpu, priv, ws, n] = out.trim().split(' ').map(Number);
  return { t, cpu, priv: priv / 1048576, ws: ws / 1048576, n };
}
async function measure(name, pid, { settle = 6, extra = () => '' } = {}) {
  await sleep(settle * 1000);
  const each = async () => new Map((await run('powershell', ['-NoProfile', '-Command', `Get-CimInstance Win32_Process | ? { $_.Name -in 'pocketcam-bridge.exe','OmniCam.exe' -or $_.CommandLine -match 'local.pocketcam-bridge' } | % { '{0}|{1}|{2}' -f $_.ProcessId, ($_.Name + ' ' + ([regex]'--type=\\S+').Match($_.CommandLine).Value + ' ' + ([regex]'sub-type=\\S+').Match($_.CommandLine).Value), ($_.KernelModeTime + $_.UserModeTime) }`])).trim().split('\n').map((l) => l.split('|')).map(([i, n, c]) => [i, [n, +c]]));
  const e0 = process.env.EACH && (await each());
  const a = await tree(pid);
  await sleep(9000);
  const b = await tree(pid);
  if (e0) for (const [i, [n, c]] of await each()) console.log(`      ${n}: ${((c - (e0.get(i)?.[1] ?? 0)) / 1e5 / 10).toFixed(1)} %`);
  console.log(`${name.padEnd(34)} ${(((b.cpu - a.cpu) / 1e4 / (b.t - a.t)) * 100).toFixed(1).padStart(5)} % of one core  ${b.priv.toFixed(0).padStart(4)} MB private  ${b.ws.toFixed(0).padStart(4)} MB working set  ${b.n} processes  ${await extra()}`);
}

const median = (l) => [...l].sort((x, y) => x - y)[l.length >> 1];
const spread = (l) => (l.length ? `median ${median(l).toFixed(0)} ms, ${Math.min(...l).toFixed(0)} to ${Math.max(...l).toFixed(0)}, ${l.length} samples` : 'no samples');

/** In the page: the camera is a canvas that flips between black and white, noting when. */
const FLIPPER = `
  window.flips = [];
  const gum = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices);
  navigator.mediaDevices.getUserMedia = async (c) => {
    if (!c.video) return gum(c);
    const cv = Object.assign(document.createElement('canvas'), { width: 1280, height: 720 });
    const g = cv.getContext('2d'); let on = false; let next = 0;
    setInterval(() => { const t = performance.now(); if (t > next) { on = !on; next = t + 650; flips.push([Date.now(), on ? 1 : 0]); } g.fillStyle = on ? '#fff' : '#000'; g.fillRect(0, 0, 1280, 720); g.fillStyle = '#888'; g.fillRect(t % 1200, 0, 9, 9); }, 33);
    const s = cv.captureStream(30);
    if (c.audio) (await gum({ audio: c.audio })).getTracks().forEach((t) => s.addTrack(t));
    return s;
  };`;
async function cameraDelay(name, b, camera) {
  await sleep(4000);
  const out = await run(reader, ['14', camera, 'edges']);
  const flips = await b.js('flips');
  const d = [];
  for (const [, t, v] of out.matchAll(/edge (\d+) (\d)/g)) {
    const f = flips.filter((x) => x[1] === Number(v) && x[0] <= Number(t)).at(-1);
    if (f && Number(t) - f[0] < 1200) d.push(Number(t) - f[0]);
  }
  console.log(`${name}: ${spread(d.slice(1))}`);
}

/** In the page: taps whatever reaches the speakers and notes when a beep starts. */
const TAP = `
  const connect = AudioNode.prototype.connect; window.taps = [];
  AudioNode.prototype.connect = function (d, ...a) { if (d instanceof AudioDestinationNode) taps.push(this); return connect.call(this, d, ...a); };
  window.listenFor = () => { window.heard = []; let quiet = 0;
    const el = document.querySelector('#speaker, #keepalive');
    const c = taps[0]?.context ?? new AudioContext(); const an = c.createAnalyser(); an.fftSize = 256;
    if (el?.srcObject && !el.muted) connect.call(c.createMediaStreamSource(el.srcObject), an); else taps.forEach((t) => connect.call(t, an));
    const d = new Float32Array(256);
    setInterval(() => { an.getFloatTimeDomainData(d); const p = d.reduce((m, x) => Math.max(m, Math.abs(x)), 0); if (p > 0.022) { if (quiet > 20) heard.push(Date.now()); quiet = 0; } else quiet++; }, 4); };`;
async function audioDelay(name, b) {
  await b.js('listenFor()');
  const out = await run(join(BIN, 'tone.exe'), ['13', 'pulse']);
  await sleep(700);
  const heard = await b.js('heard');
  const d = [];
  for (const [, t] of out.matchAll(/beep (\d+)/g)) {
    const h = heard.find((x) => x >= Number(t));
    if (h && h - Number(t) < 900) d.push(h - Number(t));
  }
  console.log(`${name}: ${spread(d.slice(1))}`);
}

const file = ['--use-file-for-fake-video-capture=' + FOOTAGE];
mkdirSync(work, { recursive: true });
footage();
timeLimit(6);
const programs = [];
const start = (...a) => { const p = track(spawn(...a)); programs.push(p); return p; };
const ph = async (name, extra) => { const b = await phone(name, extra); programs.push(b.p); return b; };
/** Reads the camera as Zoom would, so every app does its whole job, and reports what arrived. */
const watch = (camera, seconds = 22) => { const r = run(reader, [String(seconds), camera]); return () => r.then((o) => o.trim().split('\n').at(-1)); };

if (which === 'replay') {
  const t0 = Date.now();
  const app = start(APP, [], { env: { ...process.env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=9335' } });
  let w = await attach(9335, app);
  await until('window', () => w.js(`document.querySelector('#address').textContent.startsWith('https')`));
  console.log(`PocketCam Bridge: window usable after ${Date.now() - t0} ms`);
  const ui = (cmd, a = {}) => w.js(`window.__TAURI__.core.invoke('${cmd}', ${JSON.stringify(a)})`);
  const old = (await ui('snapshot')).settings;
  const report = (more) => async () => { const c = (await ui('snapshot')).camera; return `${await more()}  ${c.hardware ? 'GPU' : 'CPU'} decode ${c.decode_ms.toFixed(1)} ms, convert ${c.convert_ms.toFixed(1)} ms, ${(c.kbps / 1000).toFixed(1)} Mbit/s`; };
  try {
    await ui('update', { patch: { require_approval: false, ...JSON.parse(process.env.SETTINGS ?? '{}') } });
    await ui('register_camera', { on: true });
    const url = async () => (await ui('snapshot')).url;
    await measure('idle, window open', app.pid, { settle: 3 });
    const b = await ph('bench', file);
    await b.pair(await url());
    await until('rtc', () => b.js(`pcs.at(-1)?.connectionState === 'connected'`));
    const preset1080 = () => b.js(`(() => { const p = document.querySelector('#preset'); p.value = '1080p'; p.dispatchEvent(new Event('change')); })()`);
    await b.toggle('#cam', true);
    await sleep(1500);
    await preset1080();
    await measure('camera 1080p30, window open', app.pid, { extra: report(watch('PocketCam Bridge')) });
    if (process.env.SHORT) throw new Error('only the first part was asked for');
    await b.toggle('#cam', false);
    await b.js(`document.querySelector('#preset').value = '720p'`);
    await run('powershell', ['-NoProfile', '-Command', `(Get-Process -Id ${app.pid}).CloseMainWindow()`]);
    await sleep(2000);
    await measure('in the tray, phone connected', app.pid, { settle: 1 });
    await b.toggle('#mic', true);
    await measure('microphone only', app.pid, { settle: 2 });
    await b.toggle('#mic', false);
    const tone = start(join(BIN, 'tone.exe'), ['200']);
    await b.toggle('#listen', true);
    await measure('PC audio only', app.pid, { settle: 2 });
    await b.toggle('#listen', false);
    await b.toggle('#cam', true);
    await measure('camera 720p30', app.pid, { extra: watch('PocketCam Bridge') });
    await preset1080();
    await sleep(1500);
    await measure('camera 1080p30', app.pid, { extra: watch('PocketCam Bridge') });
    await b.toggle('#mic', true); await b.toggle('#listen', true);
    await measure('all three, 1080p30', app.pid, { extra: watch('PocketCam Bridge') });
    tone.kill();
    await b.click('#disconnect');
  } finally {
    spawn(APP);
    await sleep(1500);
    w = await attach(9335, app);
    await until('window', () => w.js('!!window.__TAURI__'));
    await ui('register_camera', { on: false });
    await ui('update', { patch: { require_approval: old.require_approval, hardware_decode: old.hardware_decode } });
    w.js(`window.__TAURI__.core.invoke('quit')`).catch(() => {});
    await until('exit', () => app.exitCode !== null, 5000);
  }
} else if (which === 'replay-delay') {
  const app = start(APP, [], { env: { ...process.env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=9335' } });
  const w = await attach(9335, app);
  await until('window', () => w.js(`document.querySelector('#address').textContent.startsWith('https')`));
  const ui = (cmd, a = {}) => w.js(`window.__TAURI__.core.invoke('${cmd}', ${JSON.stringify(a)})`);
  try {
    await ui('update', { patch: { require_approval: false } });
    await ui('register_camera', { on: true });
    for (const [name, q] of [['WebRTC', ''], ['TLS path', '&link=1']]) {
      const b = await ph(`delay${q.length}`);
      await b.cdp('Page.addScriptToEvaluateOnNewDocument', { source: FLIPPER + TAP });
      await b.pair((await ui('snapshot')).url + q);
      if (!q) await until('rtc', () => b.js(`pcs.at(-1)?.connectionState === 'connected'`));
      await b.toggle('#cam', true);
      await cameraDelay(`PocketCam Bridge camera, ${name}`, b, 'PocketCam Bridge');
      await b.toggle('#cam', false);
      await b.toggle('#listen', true);
      await sleep(2500);
      await audioDelay(`PocketCam Bridge PC audio, ${q ? '250 ms buffer over TLS' : 'low latency over WebRTC'}`, b);
      await ui('disconnect');
      b.p.kill();
    }
  } finally {
    await ui('register_camera', { on: false });
    await ui('update', { patch: { require_approval: true } });
    w.js(`window.__TAURI__.core.invoke('quit')`).catch(() => {});
    await until('exit', () => app.exitCode !== null, 5000);
  }
} else if (which === 'omnicam') {
  // Its own profile folder: the installed app's settings stay as they are.
  const t0 = Date.now();
  const app = start(OMNICAM, [`--user-data-dir=${join(work, 'omnicam')}`, '--remote-debugging-port=9336']);
  const w = await attach(9336, app);
  const url = await until('OmniCam address', async () => /https:\/\/[^"]+\?t=[^"&]+/.exec(JSON.stringify(await w.js('window.omnicam.getState()')))?.[0]);
  console.log(`OmniCam: window usable after ${Date.now() - t0} ms`);
  await measure('idle, window open', app.pid, { settle: 3 });
  const go = async (name, res, extra, source) => {
    const b = await ph(name, extra);
    if (source) await b.cdp('Page.addScriptToEvaluateOnNewDocument', { source });
    await b.cdp('Page.navigate', { url });
    await until('page', () => b.js(`!!document.querySelector('#start') && document.readyState === 'complete'`));
    await sleep(500);
    await b.js(`(() => { const r = document.querySelector('#res'); r.value = '${res}'; r.dispatchEvent(new Event('change')); })()`);
    await b.click('#start');
    return b;
  };
  for (const res of ['720p', '1080p']) {
    const b = await go(`omni${res}`, res, file);
    await measure(`camera ${res}30, window open`, app.pid, { extra: watch('OmniCam') });
    if (res === '1080p') {
      await run('powershell', ['-NoProfile', '-Command', `(Get-Process -Id ${app.pid}).CloseMainWindow()`]);
      await measure('camera 1080p30, window closed', app.pid, { settle: 3, extra: watch('OmniCam', 16) });
    }
    b.p.kill();
    await sleep(1500);
  }
  const b = await go('omnidelay', '720p', [], FLIPPER);
  await cameraDelay('OmniCam camera, WebRTC', b, 'OmniCam');
} else if (which === 'rustyrelay') {
  const p = start(RUSTYRELAY, ['serve-web', '--bind', '127.0.0.1', '--port', '28640'], { stdio: 'ignore' });
  const b = await ph('rusty');
  await b.cdp('Page.addScriptToEvaluateOnNewDocument', { source: TAP });
  await sleep(1000);
  await b.cdp('Page.navigate', { url: 'http://127.0.0.1:28640/' });
  await until('page', () => b.js(`!!document.querySelector('#toggle')`));
  const modes = await b.js(`[...document.querySelector('#mode').options].map((o) => [o.value, o.textContent])`);
  await b.click('#toggle');
  const tone = start(join(BIN, 'tone.exe'), ['30']);
  await measure('RustyRelay CLI, PC audio only', p.pid, { settle: 3 });
  tone.kill();
  for (const [v, text] of [modes[0], modes.at(-1)]) {
    await b.js(`(() => { const m = document.querySelector('#mode'); m.value = '${v}'; m.dispatchEvent(new Event('change')); })()`);
    await sleep(2500);
    console.log(`      page says: ${await b.js(`document.querySelector('#status').textContent + ', buffer ' + document.querySelector('#buf').textContent + ', taps ' + taps.length`)}`);
    await audioDelay(`RustyRelay PC audio, "${text.trim()}"`, b);
  }
}
await finish(...programs);
process.exit(0);
