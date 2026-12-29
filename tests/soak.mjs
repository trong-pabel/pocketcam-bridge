// The long run: camera, microphone and PC audio together, with the connection cut every ten minutes.
// node tests/soak.mjs <folder with headless.exe and tone.exe> [minutes]
import { spawn } from 'node:child_process';
import { join } from 'node:path';
import { check, engine, failed, finish, phone, sleep, timeLimit, track, until } from './lib.mjs';

const [bin, minutes = '60'] = process.argv.slice(2);
const total = Number(minutes);
timeLimit(total + 10);
const tone = track(spawn(join(bin, 'tone.exe'), [String(total * 60 + 120)]));
const e = await engine(bin, 28620, { port: 28620 }, total * 60 + 120);
const b = await phone('soak');
// An iPhone before 2026: its frame counter for a live camera stays at zero.
await b.cdp('Page.addScriptToEvaluateOnNewDocument', { source: `HTMLVideoElement.prototype.getVideoPlaybackQuality = () => ({ totalVideoFrames: 0 });` });
await b.pair(e.url);
await until('rtc', () => b.js(`pcs.at(-1)?.connectionState === 'connected'`));
for (const t of ['#cam', '#mic', '#listen']) await b.toggle(t, true);
const good = (x) => x.peer?.camera && x.peer.mic && x.camera.fps > 12 && x.mic.level > 0.001 && x.audio.kbps > 5;
check('all three run', await e.when('all', good, 20000));
await sleep(5000);
const first = e.snap;
let seconds = 0;
let bad = 0;
let cuts = 0;
let back = 0;
let ram = [];
let placeholders = 0;
for (let m = 1; m <= total; m++) {
  for (let i = 0; i < 60; i++) {
    await sleep(1000);
    seconds++;
    // The fake microphone beeps once a second, so a level of zero in one snapshot is normal.
    const x = e.snap;
    if (!(x.peer?.camera && x.camera.fps > 12 && x.mic.kbps > 5 && x.audio.kbps > 5)) bad++;
    if (x.camera.placeholder) placeholders++;
  }
  ram.push(e.snap.process.ram_mb);
  console.log(`${m} min: ${e.snap.camera.fps.toFixed(1)} fps, ${e.snap.process.ram_mb.toFixed(1)} MB, cpu ${e.snap.process.cpu_pct.toFixed(2)} %, loss ${e.snap.network.loss_pct} %, skipped ${e.snap.camera.dropped}, audio dropped ${e.snap.audio.dropped}, bad seconds ${bad}`);
  if (m % 10 === 0 && m < total) {
    cuts++;
    await b.js(`sockets.at(-1).close()`);
    await sleep(1500);
    if (await e.when('back', good, 20000)) back++;
  }
}
check('comes back after every cut', cuts === back, `${back} of ${cuts}`);
check('streams nearly all the time', bad <= cuts * 5 + total / 6, `${bad} of ${seconds} s below the mark`);
const [early, late] = [ram[Math.min(4, ram.length - 1)], ram.at(-1)];
const opened = await b.js(`opened.video`);
check('the camera was opened once and never again', opened === 1, `${opened} times`);
check('the virtual camera never fell back to the placeholder', placeholders === 0, `${placeholders} s`);
check('memory does not grow', late < early * 1.15 + 5, `${first.process.ram_mb.toFixed(1)} MB at first, ${early.toFixed(1)} MB after 5 min, ${late.toFixed(1)} MB at the end`);
check('engine alive, no panic', e.p.exitCode === null && !/panicked/.test(e.log));
await finish(tone, b.p, e.p);
process.exit(failed ? 1 : 0);
