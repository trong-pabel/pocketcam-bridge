// End-to-end checks: the real engine and phone page, with headless Edge standing in for the iPhone.
// Development only. node tests/e2e.mjs <folder with headless.exe and tone.exe> [filter]
// The desktop suite also needs APP (pocketcam-bridge.exe), and VCAM_READ (folder with x64 and x86 vcam_read.exe)
// to check the camera, which it (and the continuity suite) then adds for this Windows user and removes again. SHOTS saves pictures there.
// Edge is not Safari: passing here says nothing about iOS itself.
import tls from 'node:tls';
import { execFile, spawn } from 'node:child_process';
import https from 'node:https';
import { join, normalize } from 'node:path';
import { attach, check, engine, failed, finish, phone, request, sleep, timeLimit, track, until } from './lib.mjs';

const [bin, filter = ''] = process.argv.slice(2);

timeLimit(9);

const suites = {
  async security() {
    const e = await engine(bin, 28601, { port: 28601 });
    const u = new URL(e.url);
    const token = u.searchParams.get('t');
    const pair = (t, origin = u.origin, extra = {}) => request(`${u.origin}/api/pair`, { method: 'POST', headers: { 'content-type': 'application/json', origin, ...extra }, body: JSON.stringify({ token: t, device: 'test' }) });
    const home = await request(u.origin);
    check('page is served with a strict CSP', home.status === 200 && /default-src 'none'/.test(home.headers['content-security-policy']) && !/unsafe/.test(home.headers['content-security-policy']));
    check('unknown Host refused (DNS rebinding)', (await request(u.origin, { headers: { host: 'evil.example' } })).status === 421);
    check('wrong pairing token refused', (await pair('x'.repeat(43))).status === 403);
    check('foreign Origin refused', (await pair(token, 'https://evil.example')).status === 403);
    check('oversized body refused', (await request(`${u.origin}/api/pair`, { method: 'POST', headers: { 'content-type': 'application/json', origin: u.origin }, body: JSON.stringify({ token, device: 'x'.repeat(20000) }) })).status === 413);
    const ok = await pair(token);
    check('right token accepted once', ok.status === 200 && JSON.parse(ok.body).session.length >= 40);
    check('used token refused', (await pair(token)).status === 403);
    const codes = [];
    for (let i = 0; i < 12; i++) codes.push((await pair('nope')).status);
    check('too many attempts are limited', codes.at(-1) === 429, codes.join(' '));
    const session = JSON.parse(ok.body).session;
    const post = (path, headers, body = '{}') => request(`${u.origin}${path}`, { method: 'POST', headers: { origin: u.origin, ...headers }, body });
    check('channel from a foreign page refused', (await post('/api/down', { origin: 'https://evil.example', 'x-session': session })).status === 403);
    check('channel without a session refused', (await post('/api/down', {})).status === 403 && (await post('/api/down', { 'x-session': 'x'.repeat(43) })).status === 403);
    check('upload without a session refused', (await post('/api/up', { 'x-link': '1' }, 'x'.repeat(100000))).status === 403);
    check('upload without a channel refused', (await post('/api/up', { 'x-session': session, 'x-link': '999' })).status === 410);
    // 300 strangers that each send half a request.
    let open = 0;
    const stalled = Array.from({ length: 300 }, () => {
      const s = tls.connect({ host: u.hostname, port: u.port, rejectUnauthorized: false }, () => { open++; s.write(`POST /api/pair HTTP/1.1\r\nHost: ${u.host}\r\nContent-Type: application/json\r\nContent-Length: 100\r\n\r\n{`); });
      s.on('error', () => {}).on('close', () => open--).resume();
      return s;
    });
    await until('stalled connections', () => open === 300, 8000);
    check('still answers among 300 stalled connections', open > 250 && (await request(u.origin)).status === 200, `${open} open`);
    check('and drops them', await until('dropped', () => open === 0, 12000), `${open} left`);
    for (const s of stalled) s.destroy();
    const text = e.log + JSON.stringify(e.snap);
    check('no token or session secret in the log', !text.includes(token) && !text.includes(session));
    e.p.kill();
  },

  async webrtc() {
    const e = await engine(bin, 28602, { port: 28602 });
    const b = await phone('rtc');
    check('phone pairs from the QR address', await b.pair(e.url));
    check('WebRTC connects', await until('rtc', () => b.js(`pcs.at(-1)?.connectionState === 'connected'`)));
    check('nothing runs before it is switched on', !e.snap.peer?.camera && !e.snap.peer?.mic && !e.snap.audio.active && !e.snap.camera.source_width);

    await b.toggle('#listen', true);
    let s = await e.when('PC audio', (x) => x.audio.active && x.audio.kbps > 5);
    const a = await b.js('inbound()');
    await sleep(2500);
    const z = await b.js('inbound()');
    check('PC audio plays on the phone (Opus)', s && z.energy > a.energy && z.bytes > a.bytes, `${Math.round(s?.audio.kbps)} kbit/s, ${z.lost} lost`);
    check('audio only: no video decoder', !e.snap.camera.source_width);
    await b.click('#listen-mute');
    await sleep(1500);
    const m1 = await b.js('inbound()'); await sleep(1500); const m2 = await b.js('inbound()');
    check('PC audio mute silences it', m2.energy - m1.energy < 1e-6, m2.energy - m1.energy);
    await b.click('#listen-mute');

    await b.toggle('#mic', true);
    s = await e.when('mic', (x) => x.peer?.mic && x.mic.level > 0.01 && x.mic.kbps > 5);
    check('microphone reaches the PC (Opus)', s, s && `level ${s.mic.level.toFixed(2)}, ${Math.round(s.mic.kbps)} kbit/s`);
    await b.click('#mic-mute');
    await sleep(1500);
    s = await e.when('mic silent', (x) => x.mic.level < 0.001, 5000);
    check('microphone mute', s);
    await b.click('#mic-mute');

    await b.toggle('#cam', true);
    s = await e.when('camera', (x) => x.camera.source_width === 1280 && x.camera.fps > 15, 15000);
    check('camera decodes at 720p', s, s && `${s.camera.fps.toFixed(1)} fps, ${Math.round(s.camera.kbps)} kbit/s, decode ${s.camera.decode_ms.toFixed(2)} ms, convert ${s.camera.convert_ms.toFixed(2)} ms`);
    s = await e.when('all three', (x) => x.camera.fps > 15 && x.mic.level > 0.01 && x.audio.kbps > 5);
    check('camera, microphone and PC audio together', s, s && `cpu ${s.process.cpu_pct.toFixed(1)} %, ram ${s.process.ram_mb.toFixed(0)} MB, rtt ${s.network.rtt_ms.toFixed(1)} ms`);
    if (process.env.SHOT) await b.shot(process.env.SHOT);

    await b.js(`(() => { const p = document.querySelector('#preset'); p.value = '1080p'; p.dispatchEvent(new Event('change')); })()`);
    s = await e.when('1080p', (x) => x.camera.source_width === 1920 && x.camera.fps > 15, 25000);
    check('resolution change to 1080p', s, s && `${s.camera.fps.toFixed(1)} fps, decode ${s.camera.decode_ms.toFixed(2)} ms`);
    await e.send({ orientation: 'portrait' });
    s = await e.when('portrait', (x) => x.camera.height > x.camera.width);
    check('portrait output is a real 9:16 picture', s && s.camera.width * 16 === s.camera.height * 9, s && `${s.camera.width}x${s.camera.height}`);

    await b.toggle('#cam', false);
    s = await e.when('camera off', (x) => !x.peer?.camera && x.camera.fps === 0);
    check('camera off leaves the audio running', s && (await e.when('audio', (x) => x.mic.level > 0.01 && x.audio.kbps > 5)));

    await e.send({ command: { camera: true } });
    check('the PC can switch the camera on', await e.when('camera by command', (x) => x.peer?.camera && x.camera.fps > 10, 20000));

    // The socket dies: the page has to come back by itself, with everything still on.
    const before = e.snap.peer.seconds;
    await b.js(`sockets.at(-1).close()`);
    await e.when('new connection', (x) => x.peer && x.peer.seconds < before, 10000);
    s = await e.when('back', (x) => x.peer && x.peer.camera && x.peer.mic && x.camera.fps > 10 && x.mic.level > 0.01 && x.audio.kbps > 5, 30000);
    check('reconnects by itself after the network drops', s, `was up ${before} s, now ${e.snap.peer?.seconds} s`);

    await b.js(`location.reload()`);
    check('a page reload keeps the session', await until('reload', () => b.js(`!document.querySelector('#controls').hidden && document.querySelector('#status').dataset.state === 'live'`)));
    await e.send({ do: 'disconnect' });
    check('the PC can disconnect the phone', await until('bye', () => b.js(`!document.querySelector('#welcome').hidden`)) && await e.when('gone', (x) => !x.peer));
    await b.open(new URL(e.url).origin);
    check('the ended session does not work again', await b.js(`document.querySelector('#controls').hidden`));
    // One 403 is expected: the ended session was just refused.
    check('no script errors on the page', b.errors.filter((x) => !/status of 403/.test(x)).length === 0 && b.errors.length <= 1, b.errors.join(' | ').slice(0, 400));
    check('no panic in the engine', !/panicked/.test(e.log), e.log.split('\n').filter((l) => /panicked|ERROR/.test(l)).join(' | '));
    if (process.env.LOG) console.log(e.log);
    b.p.kill(); e.p.kill();
  },

  /** The camera must stay open, and the page must hold still, whatever else happens. */
  async camera() {
    const e = await engine(bin, 28606, { port: 28606 });
    const b = await phone('camera');
    // Safari before spring 2026 counts no frames of a live camera (WebKit bug 310007): always zero.
    await b.cdp('Page.addScriptToEvaluateOnNewDocument', { source: `HTMLVideoElement.prototype.getVideoPlaybackQuality = () => ({ totalVideoFrames: 0, droppedVideoFrames: 0 });` });
    await b.pair(e.url);
    await until('rtc', () => b.js(`pcs.at(-1)?.connectionState === 'connected'`));
    await b.toggle('#cam', true);
    const live = (x) => x.peer?.camera && x.camera.fps > 12;
    check('camera: runs', await e.when('camera', live, 20000));
    const box = `JSON.stringify([...document.querySelectorAll('#stage, #flip, #preset, #mic')].map((x) => { const r = x.getBoundingClientRect(); return [r.top + scrollY, r.height].map(Math.round); }))`;
    // Every layout seen from here on, sampled each animation frame.
    await b.js(`(() => { window.layouts = new Set(); const f = () => { layouts.add(${box}); requestAnimationFrame(f); }; f(); })()`);
    const opened = () => b.js(`opened.video`);
    const before = await opened();
    await sleep(22000); // the old check opened the camera again after 6 s, then every 15 s
    check('camera: stays open on a Safari that counts no frames', (await opened()) === before, `opened ${(await opened()) - before} times more in 22 s`);
    check('camera: the preview element keeps its stream', (await b.js(`opened.srcObject`)) === 1, `${await b.js(`opened.srcObject`)} assignments`);

    const same = e.snap.settings;
    for (let i = 0; i < 5; i++) await e.send({ mic_volume: same.mic_volume, mirror: same.mirror, audio_buffer_ms: same.audio_buffer_ms });
    for (const patch of [{ mic_volume: 0.7 }, { audio_volume: 0.6 }, { mirror: true }, { fill: true }, { theme: 'dark' }, { audio_buffer_ms: 300 }, { command: { preset: '720p' } }, { command: { camera: true } }]) await e.send(patch);
    await b.toggle('#mic', true); await sleep(1500); await b.toggle('#listen', true); await sleep(2500);
    await b.toggle('#mic', false); await sleep(1000); await b.toggle('#listen', false); await sleep(2000);
    check('camera: settings, microphone and PC audio leave it alone', (await opened()) === before && live(e.snap), `opened ${(await opened()) - before} times more, ${e.snap.camera.fps.toFixed(0)} fps`);
    // Panels of microphone and PC audio open below the camera: nothing above them may move.
    const tops = await b.js(`JSON.stringify([...new Set([...layouts].map((x) => JSON.stringify(JSON.parse(x).slice(0, 3))))])`);
    check('camera: the page holds still', JSON.parse(tops).length === 1, tops);

    await b.js(`layouts.clear()`);
    await b.js(`(() => { const p = document.querySelector('#preset'); p.value = '1080p'; p.dispatchEvent(new Event('change')); })()`);
    check('camera: 1080p', await e.when('1080p', (x) => x.camera.source_width === 1920 && live(x), 20000));
    await b.click('#flip');
    await sleep(3000);
    check('camera: switching cameras', await e.when('flip', live, 20000));
    const after = JSON.parse(await b.js(`JSON.stringify([...new Set([...layouts].map((x) => JSON.stringify(JSON.parse(x)[0])))])`));
    check('camera: the preview keeps its size meanwhile', after.length === 1, after.join(' '));

    const n = await opened();
    await b.js(`(() => { const c = document.querySelector('#cam'); for (let i = 0; i < 7; i++) c.click(); })()`);
    await sleep(6000);
    const tracks = await b.js(`document.querySelector('#preview').srcObject?.getVideoTracks().filter((t) => t.readyState === 'live').length ?? 0`);
    const on = await b.js(`document.querySelector('#cam').checked`);
    check('camera: rapid switching ends in one clear state', tracks === (on ? 1 : 0) && !!e.snap.peer.camera === on, `on ${on}, ${tracks} live tracks, opened ${(await opened()) - n} times`);
    await b.toggle('#cam', true);
    await e.when('on again', live, 15000);

    const m = await opened();
    for (let i = 0; i < 2; i++) { await b.js(`sockets.at(-1).close()`); await sleep(1500); await e.when('back', live, 20000); }
    check('camera: a network cut does not reopen it', (await opened()) === m && live(e.snap), `opened ${(await opened()) - m} times more`);

    // iOS takes the camera away for a while, for a call or Siri.
    await b.js(`(() => { const t = document.querySelector('#preview').srcObject.getVideoTracks()[0]; Object.defineProperty(t, 'muted', { value: true, configurable: true }); t.dispatchEvent(new Event('mute')); })()`);
    check('camera: says so when the iPhone pauses it', await until('paused', () => b.js(`/Paused/.test(document.querySelector('#cam-info').textContent)`), 4000));
    check('camera: a lasting pause shows the placeholder', await e.when('placeholder', (x) => x.camera.placeholder, 9000));
    await b.js(`(() => { const t = document.querySelector('#preview').srcObject.getVideoTracks()[0]; delete t.muted; t.dispatchEvent(new Event('unmute')); })()`);
    check('camera: and goes on without opening it', (await e.when('unmuted', (x) => live(x) && !x.camera.placeholder, 8000)) && (await opened()) === m);

    // A camera that really froze: neither the preview nor the encoder moves any more.
    await b.js(`(() => { document.querySelector('#preview').requestVideoFrameCallback = () => 0; const p = pcs.at(-1); p.getStats = async () => new Map([['v', { type: 'outbound-rtp', kind: 'video', framesEncoded: 7 }]]); })()`);
    check('camera: one that froze is opened again', await until('reopened', async () => (await opened()) === m + 1, 16000));
    await sleep(20000);
    check('camera: but not over and over', (await opened()) === m + 1, `opened ${(await opened()) - m} times`);
    check('camera: restarts are in the log with their reason', /phone: camera: reopening, no new pictures/.test(e.log) && /phone: camera: opened/.test(e.log));
    check('camera: no script errors', b.errors.length === 0, b.errors.join(' | ').slice(0, 400));
    if (process.env.LOG) console.log(e.log);
    b.p.kill(); e.p.kill();
  },

  async tls() {
    const e = await engine(bin, 28603, { port: 28603 });
    const b = await phone('tls');
    check('TLS path: phone pairs', await b.pair(`${e.url}&link=1`));
    await b.toggle('#listen', true);
    let s = await e.when('PC audio', (x) => x.audio.active && x.audio.kbps > 500);
    check('TLS path: PC audio arrives (PCM)', s, s && `${Math.round(s.audio.kbps)} kbit/s`);
    await b.toggle('#mic', true);
    s = await e.when('mic', (x) => x.mic.level > 0.01 && x.mic.kbps > 100);
    check('TLS path: microphone', s, s && `${Math.round(s.mic.kbps)} kbit/s`);
    await b.toggle('#cam', true);
    s = await e.when('camera', (x) => x.camera.source_width === 1280 && x.camera.fps > 15, 25000);
    check('TLS path: camera', s, s && `${s.camera.fps.toFixed(1)} fps, ${s.peer.transport}, cpu ${s.process.cpu_pct.toFixed(1)} %`);
    check('TLS path: no script errors', b.errors.length === 0, b.errors.join(' | ').slice(0, 400));
    check('one capture, not restarted by other switches', e.log.split('pc audio: capturing').length === 2);
    check('TLS path: no panic', !/panicked/.test(e.log));
    if (process.env.LOG) console.log(e.log);
    b.p.kill(); e.p.kill();
  },

  async stable() {
    const e = await engine(bin, 28604, { port: 28604, audio_mode: 'stable', audio_buffer_ms: 400 });
    const b = await phone('stable');
    await b.pair(e.url);
    await until('rtc', () => b.js(`pcs.at(-1)?.connectionState === 'connected'`));
    await b.toggle('#listen', true);
    const s = await e.when('PC audio', (x) => x.peer?.listen === 'link' && x.audio.kbps > 500);
    check('stable mode: PCM with a buffer', s, s && `${Math.round(s.audio.kbps)} kbit/s, video would use ${s.peer.transport}`);
    await e.send({ audio_mode: 'low' });
    check('switching to low latency moves to Opus', await e.when('opus', (x) => x.peer?.listen === 'rtc' && x.audio.kbps > 5 && x.audio.kbps < 400));
    b.p.kill(); e.p.kill();
  },

  /** Mutes the default output of this PC for a few seconds. */
  async outputs() {
    let e = await engine(bin, 28605, { port: 28605 });
    const b = await phone('outputs');
    await b.pair(e.url);
    await until('rtc', () => b.js(`pcs.at(-1)?.connectionState === 'connected'`));
    await e.send({ do: 'devices' });
    const real = e.devices.outputs.filter((d) => !d.cable);
    const main = real.find((d) => d.default);
    const other = real.find((d) => !d.default);
    await b.toggle('#listen', true);
    check('follows the Windows default output', await e.when('default', (x) => x.audio.device === main.name && x.audio.kbps > 5), main.name);
    if (other) {
      await e.send({ audio_device: other.id });
      check('switches to another output', await e.when('other', (x) => x.audio.device === other.name && !x.audio.error), other.name);
      await e.send({ audio_device: '' });
      check('and back, still playing', await e.when('back', (x) => x.audio.device === main.name && x.audio.kbps > 5));
    }
    await e.send({ mute_speakers: true });
    const muted = await e.when('muted', (x) => x.settings.muted_device === main.id, 6000);
    await sleep(1500);
    check('silencing the speakers leaves the phone playing', muted && (await e.when('playing', (x) => x.audio.kbps > 5 && x.audio.level > 0.001)));
    e.p.kill(); // a crash
    await sleep(500);
    e = await engine(bin, 28605, { port: 28605, mute_speakers: false });
    check('speakers come back after a crash', await e.when('restored', (x) => x.settings.muted_device === '', 6000));
    check('and the phone reconnects only with a new code', await until('denied', () => b.js(`!document.querySelector('#welcome').hidden`), 15000));
    b.p.kill(); e.p.kill();
  },
};

if (process.env.APP) {
  suites.desktop = async () => {
    const shots = process.env.SHOTS;
    const args = { env: { ...process.env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=9334' } };
    const t0 = Date.now();
    const app = track(spawn(process.env.APP, [], args));
    let w = await attach(9334, app);
    await until('window', () => w.js(`document.querySelector('#address').textContent.startsWith('https')`));
    console.log(`      window ready after ${Date.now() - t0} ms, with the debugging port`);
    const snap = () => w.js(`window.__TAURI__.core.invoke('snapshot')`);
    const when = (what, f, ms) => until(what, async () => { const x = await snap(); return f(x) && x; }, ms);
    const set = (patch) => w.js(`window.__TAURI__.core.invoke('update', { patch: ${JSON.stringify(patch)} })`);
    const shot = (n) => shots && w.shot(join(shots, `${n}.png`));
    const before = (await snap()).settings;
    let b;
    try {
      check('desktop: start with Windows is off by default', !(await snap()).autostart);
      check('desktop: approval is on by default', before.require_approval);
      await until('QR', () => w.js(`document.querySelector('#qr').naturalWidth > 0`));
      await shot('1-pairing');
      b = await phone('desk');
      await b.open(await w.js(`document.querySelector('#address').textContent`));
      await b.click('#connect');
      check('desktop: asks before a phone may connect', await until('dialog', () => w.js(`document.querySelector('#ask').open`)));
      await shot('2-approval');
      await w.click('#deny');
      check('desktop: declining keeps the phone out', await until('declined', () => b.js(`/did not allow/.test(document.querySelector('#welcome-text').textContent)`)));
      await b.click('#connect');
      await until('dialog', () => w.js(`document.querySelector('#ask').open`));
      await w.click('#allow');
      check('desktop: allowing lets it in', await until('in', () => b.js(`!document.querySelector('#controls').hidden`)) && await when('peer', (x) => x.peer));
      await until('rtc', () => b.js(`pcs.at(-1)?.connectionState === 'connected'`));
      await w.click('[data-cap=camera]');
      await sleep(500);
      await w.click('[data-cap=mic]');
      await b.toggle('#listen', true);
      check('desktop: Start buttons switch the phone on', await when('all', (x) => x.camera.fps > 15 && x.mic.level > 0.01 && x.audio.kbps > 5, 20000));
      check('desktop: preview shows the picture', await until('preview', () => w.js(`(() => { const c = document.querySelector('#preview'); if (c.hidden || !c.width) return false; const d = c.getContext('2d').getImageData(0, 0, c.width, c.height).data; let m = 0; for (let i = 1; i < d.length; i += 400) m = Math.max(m, d[i]); return m > 60; })()`)));
      if (process.env.VCAM_READ) {
        await w.js(`window.__TAURI__.core.invoke('register_camera', { on: true })`);
        check('desktop: adds the camera for this user', await when('registered', (x) => x.camera.registered));
        const read = (a) => new Promise((r) => execFile(join(process.env.VCAM_READ, a, 'Release', 'vcam_read.exe'), ['3'], { timeout: 20000 }, (err, out) => r({ ok: !err, out: out.trim().split('\n').at(-1) })));
        for (const a of ['x64', 'x86']) { const x = await read(a); check(`desktop: phone picture reaches a ${a} DirectShow app`, x.ok, x.out); }
      }
      await sleep(1200);
      await shot('3-streaming');
      if (shots) {
        for (const p of ['camera', 'microphone', 'audio', 'network', 'security', 'performance', 'startup', 'about']) { await w.click(`nav [data-page=${p}]`); await sleep(500); await shot(`4-${p}`); }
        await set({ theme: 'dark' }); await w.click('nav [data-page=dashboard]'); await sleep(900); await shot('5-dark');
        await set({ theme: 'light' }); await sleep(600); await shot('5-light');
      }
      check('desktop: no script errors', w.errors.length === 0, w.errors.join(' | ').slice(0, 300));
      // Closing the window leaves the stream running and frees WebView2.
      // CloseMainWindow is the X button.
      await new Promise((r) => execFile('powershell', ['-NoProfile', '-Command', `(Get-Process -Id ${app.pid}).CloseMainWindow()`], r));
      await sleep(2500);
      const browserGone = !(await fetch('http://127.0.0.1:9334/json').catch(() => null));
      check('desktop: closing to the tray keeps streaming and ends WebView2', browserGone && app.exitCode === null && (await b.js(`pcs.at(-1).connectionState`)) === 'connected');
      spawn(process.env.APP, [], args); // a second start brings the window back
      await sleep(1500);
      w = await attach(9334, app);
      check('desktop: starting it again reopens the same instance', await when('same phone', (x) => x.peer?.camera && x.camera.fps > 15));
    } finally {
      b?.p.kill();
      if (process.env.VCAM_READ) {
        await w.js(`window.__TAURI__.core.invoke('register_camera', { on: false })`).catch(() => {});
        check('desktop: removes the camera again', await when('unregistered', (x) => !x.camera.registered));
      }
      await set({ theme: before.theme }).catch(() => {});
      w.js(`window.__TAURI__.core.invoke('quit')`).catch(() => {});
      check('desktop: Quit ends the process', await until('exit', () => app.exitCode !== null, 6000), `exit code ${app.exitCode}`);
      app.kill();
    }
  };
}

/** What an app such as Zoom gets while things change around it. Adds the camera for this Windows user and removes it again. */
if (process.env.APP && process.env.VCAM_READ) suites.continuity = async () => {
  const listed = (on) => Promise.all([['System32', 'x64'], ['SysWOW64', 'x86']].map(([dir, a]) => new Promise((r) => execFile(join(process.env.SystemRoot, dir, 'regsvr32.exe'),
    ['/s', ...(on ? [] : ['/u']), '/n', '/i:user', normalize(join(process.env.APP, '..', 'native', a, 'replay_vcam.dll'))], (err) => r(!err)))));
  const read = (a, seconds) => new Promise((r) => execFile(join(process.env.VCAM_READ, a, 'Release', 'vcam_read.exe'), [String(seconds)], { timeout: (seconds + 20) * 1000 }, (err, out) => {
    const m = /gap (\d+) ms, level (\d+) to (\d+), (\d+) time/.exec(out)?.slice(1).map(Number) ?? [];
    r({ ok: !err && !!m.length, gap: m[0], dark: m[1], bright: m[2], stamps: m[3], out: out.trim().split('\n').slice(-2).join(', ') });
  }));
  // The fake picture changes little in brightness. A darkened frame or the placeholder falls far below it.
  const steady = (x) => x.ok && x.gap < 250 && x.stamps === 0 && x.dark > x.bright * 0.6;
  const e = await engine(bin, 28607, { port: 28607, fill: true });
  const b = await phone('continuity');
  try {
    await listed(true);
    await b.pair(e.url);
    await until('rtc', () => b.js(`pcs.at(-1)?.connectionState === 'connected'`));
    await b.toggle('#cam', true);
    const live = (x) => x.peer?.camera && x.camera.fps > 12;
    await e.when('camera', live, 20000);
    await sleep(2500);

    let reading = read('x64', 24);
    await e.when('reader', (x) => x.camera.in_use, 6000);
    // Filled, so that turning it adds no black bars. A picture turned upright must not restart the output, whatever setting changes after.
    for (const patch of [{ mic_volume: 0.7 }, { rotation: 90 }, { mic_volume: 0.8 }, { rotation: 0 }, { output_fps: 60 }, { output_fps: 30 }, { audio_volume: 0.5 }]) { await e.send(patch); await sleep(300); }
    await b.toggle('#mic', true); await sleep(1000); await b.toggle('#listen', true); await sleep(1500);
    await b.toggle('#mic', false); await b.toggle('#listen', false);
    await b.click('#flip'); await sleep(3000);
    await b.js(`(() => { const p = document.querySelector('#preset'); p.value = '1080p'; p.dispatchEvent(new Event('change')); })()`); await sleep(3000);
    await b.js(`sockets.at(-1).close()`);
    let x = await reading;
    check('continuity: settings, sound, camera switch, 1080p and a network cut never darken or stop the picture', steady(x), x.out);

    await e.when('back', live, 20000);
    x = await read('x86', 4);
    check('continuity: a 32-bit app gets the same', steady(x), x.out);

    reading = read('x64', 14);
    await e.when('reader', (s) => s.camera.in_use, 6000);
    await sleep(1000);
    b.p.kill(); // the phone is gone for good
    check('continuity: a phone that is gone gives way to the placeholder', await e.when('placeholder', (s) => s.camera.placeholder, 20000));
    x = await reading;
    check('continuity: which arrives as steadily', x.ok && x.gap < 250 && x.stamps === 0, x.out);
    if (process.env.LOG) console.log(e.log);
  } finally {
    b.p.kill(); e.p.kill();
    check('continuity: camera removed again', (await listed(false)).every(Boolean));
  }
};

const tone = track(spawn(join(bin, 'tone.exe'), ['600'], { stdio: 'inherit' }));
try {
  // Independent: each has its own engine, port and browser.
  // Edge's fake camera gives 20 fps.
  const run = Object.entries(suites).filter(([n]) => n.includes(filter));
  // One program at a time can feed the virtual camera, so the suites that look at it go last, one by one.
  const alone = ['camera', 'continuity', 'desktop'];
  for (const group of [run.filter(([n]) => !alone.includes(n)), ...alone.map((a) => run.filter(([n]) => n === a))]) {
    await Promise.all(group.map(([n, f]) => f().catch((x) => check(`${n} suite`, false, x.stack))));
  }
} finally {
  await finish(tone);
}
console.log(failed ? `${failed} FAILED` : 'all passed');
process.exit(failed ? 1 : 0);
