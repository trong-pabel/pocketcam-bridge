// The TLS path's audio, both ways. Capture follows OmniCam's link-audio-worklet.js (MIT, (c) 2026 Orest Zogju).

/** Microphone to 20 ms chunks of 16-bit PCM. */
class Capture extends AudioWorkletProcessor {
  constructor() {
    super();
    this.chunk = new Int16Array(Math.round(sampleRate / 50));
    this.filled = 0;
  }
  process(inputs) {
    const s = inputs[0]?.[0];
    if (s) {
      for (let i = 0; i < s.length; i++) {
        this.chunk[this.filled++] = Math.max(-1, Math.min(1, s[i])) * 32767;
        if (this.filled === this.chunk.length) {
          const full = this.chunk;
          this.chunk = new Int16Array(full.length);
          this.filled = 0;
          this.port.postMessage(full.buffer, [full.buffer]);
        }
      }
    }
    return true;
  }
}

/** 48 kHz stereo 16-bit PCM to the speaker, holding the buffer near a target despite clock drift. */
class Player extends AudioWorkletProcessor {
  constructor() {
    super();
    this.size = 48000 * 4; // frames; the PC's largest buffer setting is 1 s
    this.ring = new Int16Array(this.size * 2);
    this.write = 0;
    this.read = 0; // fractional
    this.target = 12000;
    this.playing = false;
    this.port.onmessage = ({ data }) => {
      if (data.bufferMs) {
        this.target = data.bufferMs * 48;
        return;
      }
      const s = new Int16Array(data);
      const frames = s.length >> 1;
      for (let i = 0; i < frames; i++) {
        const at = ((this.write + i) % this.size) * 2;
        this.ring[at] = s[i * 2];
        this.ring[at + 1] = s[i * 2 + 1];
      }
      this.write += frames;
      // A burst after a stall: stay near live.
      if (this.write - this.read > Math.min(this.size - 4800, this.target * 2 + 9600)) this.read = this.write - this.target;
    };
  }
  process(_, outputs) {
    const [l, r = l] = outputs[0];
    const have = this.write - this.read;
    if (!this.playing) {
      if (have < this.target) return true;
      this.playing = true;
    }
    const speed = 1 + Math.max(-0.01, Math.min(0.01, ((have - this.target) / this.target) * 0.01));
    const step = (48000 / sampleRate) * speed;
    for (let i = 0; i < l.length; i++) {
      if (this.write - this.read < 2) {
        this.playing = false;
        break;
      }
      const n = Math.floor(this.read);
      const f = this.read - n;
      const a = (n % this.size) * 2;
      const b = ((n + 1) % this.size) * 2;
      l[i] = (this.ring[a] + (this.ring[b] - this.ring[a]) * f) / 32768;
      r[i] = (this.ring[a + 1] + (this.ring[b + 1] - this.ring[a + 1]) * f) / 32768;
      this.read += step;
    }
    return true;
  }
}
registerProcessor('capture', Capture);
registerProcessor('player', Player);
