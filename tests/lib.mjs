// Shared by the end-to-end checks, the benchmark and the long run: starts the engine and headless Edge.
import { spawn, spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import https from 'node:https';
import { tmpdir } from 'node:os';
import { join, normalize } from 'node:path';
import { createInterface } from 'node:readline';


const EDGE = process.env.EDGE ?? 'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe';
export const work = mkdtempSync(join(tmpdir(), 'replay-e2e-'));
export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
export let failed = 0;

// Everything under test stays on 127.0.0.1.
process.env.REPLAY_LOCAL_ONLY = '1';

/** Programs to end when a run takes too long. */
const started = [];
export const track = (p) => (started.push(p), p);
/** Ends the whole run, with everything it started, instead of hanging for ever. */
export function timeLimit(minutes) {
  setTimeout(() => {
    console.log(`FAIL  gave up after ${minutes} minutes`);
    for (const p of started) p.kill();
    // The desktop suite may have added the camera for this user.
    if (process.env.APP && process.env.VCAM_READ) {
      for (const [dir, arch] of [['System32', 'x64'], ['SysWOW64', 'x86']]) {
        spawnSync(join(process.env.SystemRoot, dir, 'regsvr32.exe'), ['/s', '/u', '/n', '/i:user', normalize(join(process.env.APP, '..', 'native', arch, 'replay_vcam.dll'))], { timeout: 10000 });
      }
    }
    process.exit(2);
  }, minutes * 60000).unref();
}
export const check = (name, ok, detail = '') => {
  if (!ok) failed++;
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail === '' ? '' : `  (${detail})`}`);
};
export async function until(what, f, ms = 15000) {
  const end = Date.now() + ms;
  let last;
  while (Date.now() < end) {
    try { last = await f(); } catch (e) { last = undefined; }
    if (last) return last;
    await sleep(150);
  }
  console.log(`      timed out: ${what}`);
  return null;
}

/** The engine; each instance has its own data folder and port. */
export async function engine(bin, port, settings = {}, seconds = 600) {
  const p = track(spawn(join(bin, 'headless.exe'), [join(work, `e${port}`), String(seconds), JSON.stringify({ ...settings })], { stdio: ['pipe', 'pipe', 'pipe'] }));
  const e = { p, url: '', snap: null, log: '' };
  p.stderr.on('data', (d) => (e.log += d));
  createInterface({ input: p.stdout }).on('line', (l) => { if (l.startsWith('URL ')) e.url = l.slice(4); else if (l.startsWith('DEVICES ')) e.devices = JSON.parse(l.slice(8)); else e.snap = JSON.parse(l); });
  e.send = async (o) => { const old = e.url; e.url = ''; p.stdin.write(JSON.stringify(o) + '\n'); await until('engine reply', () => e.url); return old; };
  /** The next snapshot that satisfies f. */
  e.when = (what, f, ms) => until(what, () => e.snap && f(e.snap) && e.snap, ms);
  if (!(await until('engine start', () => e.url))) console.log(e.log);
  return e;
}

/** One headless Edge with a fake camera and microphone, driven over the DevTools protocol. */
export async function phone(name, extra = []) {
  const p = track(spawn(EDGE, ['--allow-loopback-in-peer-connection', '--headless=new', '--remote-debugging-port=0', `--user-data-dir=${join(work, name)}`, '--ignore-certificate-errors', '--mute-audio',
    '--use-fake-device-for-media-stream', '--use-fake-ui-for-media-stream', '--no-first-run', '--disable-extensions', '--disable-sync', ...extra, 'about:blank'], { stdio: ['ignore', 'ignore', 'pipe'] }));
  let err = '';
  p.stderr.on('data', (d) => (err += d));
  const port = await until('Edge start', () => /ws:\/\/127\.0\.0\.1:(\d+)/.exec(err)?.[1]);
  const b = await attach(port, p);
  // Keeps every peer connection where the checks can see it.
  await b.cdp('Page.addScriptToEvaluateOnNewDocument', { source: `
    window.pcs = []; window.sockets = []; window.opened = { video: 0, audio: 0, srcObject: 0 };
    const media = navigator.mediaDevices, realOpen = media?.getUserMedia.bind(media);
    if (media) media.getUserMedia = (c) => { for (const k of ['video', 'audio']) if (c[k]) opened[k]++; return realOpen(c); };
    const src = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, 'srcObject');
    Object.defineProperty(HTMLMediaElement.prototype, 'srcObject', { ...src, set(v) { if (this.id === 'preview') opened.srcObject++; src.set.call(this, v); } });
    const realFetch = window.fetch;
    window.fetch = (u, o) => {
      if (u !== '/api/down') return realFetch(u, o);
      const cut = new AbortController(); sockets.push({ close: () => cut.abort() });
      return realFetch(u, { ...o, signal: AbortSignal.any([o.signal, cut.signal]) });
    };
    window.RTCPeerConnection = class extends RTCPeerConnection { constructor(c) { super(c); pcs.push(this); } };
    window.inbound = async () => { let r = null; for (const s of (await pcs.at(-1).getStats()).values()) if (s.type === 'inbound-rtp' && s.kind === 'audio') r = s; return r && { energy: r.totalAudioEnergy, bytes: r.bytesReceived, lost: r.packetsLost, codec: r.codecId }; };
  ` });
  await b.cdp('Emulation.setDeviceMetricsOverride', { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  return b;
}

/** The first page of a browser listening on this debugging port. */
export async function attach(port, p) {
  const page = await until('page', async () => (await (await fetch(`http://127.0.0.1:${port}/json`)).json()).find((t) => t.type === 'page'));
  const ws = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((r) => (ws.onopen = r));
  let id = 0;
  const waiting = new Map();
  ws.onclose = () => { for (const r of waiting.values()) r({}); waiting.clear(); };
  const b = { p, errors: [] };
  ws.onmessage = ({ data }) => {
    const m = JSON.parse(data);
    if (m.id) { waiting.get(m.id)?.(m); waiting.delete(m.id); }
    if (m.method === 'Runtime.exceptionThrown') b.errors.push(m.params.exceptionDetails.exception?.description ?? m.params.exceptionDetails.text);
    if (m.method === 'Log.entryAdded' && m.params.entry.level === 'error') b.errors.push(m.params.entry.text);
  };
  b.cdp = (method, params = {}) => new Promise((r) => { if (ws.readyState !== WebSocket.OPEN) return r({}); waiting.set(++id, r); setTimeout(r, 30000, {}).unref(); ws.send(JSON.stringify({ id, method, params })); });
  b.js = async (expression) => {
    const r = (await b.cdp('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true, userGesture: true })).result;
    if (r?.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? 'js');
    return r?.result?.value;
  };
  b.click = (sel) => b.js(`document.querySelector('${sel}').click()`);
  b.toggle = async (sel, on) => { if ((await b.js(`document.querySelector('${sel}').checked`)) !== on) await b.click(sel); };
  b.open = async (url) => { await b.cdp('Page.navigate', { url }); await until('page load', () => b.js(`document.readyState === 'complete' && !!document.querySelector('#connect')`)); await sleep(300); };
  b.pair = async (url) => { await b.open(url); await b.click('#connect'); return until('paired', () => b.js(`!document.querySelector('#controls').hidden`)); };
  b.shot = async (file) => writeFileSync(file, Buffer.from((await b.cdp('Page.captureScreenshot')).result.data, 'base64'));
  await b.cdp('Runtime.enable');
  await b.cdp('Log.enable');
  await b.cdp('Page.enable');
  return b;
}

export function request(url, { method = 'GET', headers = {}, body } = {}) {
  return new Promise((done, fail) => {
    const r = https.request(url, { method, headers, rejectUnauthorized: false, timeout: 10000 }, (res) => {
      let t = '';
      res.on('data', (d) => (t += d)).on('end', () => done({ status: res.statusCode, headers: res.headers, body: t }));
    });
    r.on('error', fail).on('timeout', () => r.destroy(new Error('no answer')));
    r.end(body);
  });
}

/** Ends everything the caller started and removes the temporary folder. */
export async function finish(...programs) {
  for (const p of programs) p?.kill();
  await sleep(1000);
  try { rmSync(work, { recursive: true, force: true, maxRetries: 5 }); } catch { console.log(`left behind: ${work}`); }
}
