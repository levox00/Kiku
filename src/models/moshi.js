// moshi.cpp 0.8.0 backend: Kyutai Moshi / NVIDIA PersonaPlex, full duplex.
// The Windows binaries only open SDL audio devices. SDL's disk driver accepts a
// named pipe, so mic PCM is written into a capture pipe and the reply is read
// from a playback pipe. Everything stays 24 kHz mono and in memory.
import { spawn } from 'node:child_process';
import { createServer } from 'node:net';
import { EventEmitter } from 'node:events';
import { PassThrough, Writable } from 'node:stream';
import { randomBytes } from 'node:crypto';
import { existsSync } from 'node:fs';
import { mkdtemp, writeFile, rm, statfs } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { performance } from 'node:perf_hooks';
import { ensure, UserError } from '../store.js';
import { gpuSampler } from './gpu.js';
import { friendshipTone, languageDirective } from '../brain.js';

export const RATE = 24000;
const BLOCK = 1920;              // 80 ms, moshi's 12.5 frames per second
const BLOCK_MS = 80;
const F32_BLOCK = BLOCK * 4;
const S16_BLOCK = BLOCK * 2;
const OUT_CHUNK = 6400;          // same chunk size live.js already consumes
const sleep = (ms) => new Promise((ok) => setTimeout(ok, ms));
const bad = (message) => new UserError(message);

// Device audio is f32le; the rest of the bot speaks s16le mono at 24 kHz.
function toS16(f32, out) {
  const n = f32.length >> 2;
  for (let i = 0, j = 0; i < n; i++, j += 2) {
    let v = f32.readFloatLE(i * 4);
    if (!Number.isFinite(v)) v = 0;
    v = v < -1 ? -1 : v > 1 ? 1 : v;
    out.writeInt16LE(Math.round(v * 32767), j);
  }
  return out;
}
function toF32(s16, out) {
  const n = s16.length >> 1;
  for (let i = 0; i < n; i++) out.writeFloatLE(s16.readInt16LE(i * 2) / 32768, i * 4);
  return out;
}
function wavFromPcm(pcm) {
  const h = Buffer.alloc(44);
  h.write('RIFF', 0); h.writeUInt32LE(36 + pcm.length, 4); h.write('WAVEfmt ', 8);
  h.writeUInt32LE(16, 16); h.writeUInt16LE(1, 20); h.writeUInt16LE(1, 22);
  h.writeUInt32LE(RATE, 24); h.writeUInt32LE(RATE * 2, 28); h.writeUInt16LE(2, 32); h.writeUInt16LE(16, 34);
  h.write('data', 36); h.writeUInt32LE(pcm.length, 40);
  return Buffer.concat([h, pcm]);
}
const percentile = (xs, p) => { if (!xs.length) return null; const s = [...xs].sort((a, b) => a - b); return +s[Math.min(s.length - 1, Math.floor(p * (s.length - 1)))].toFixed(1); };
const rms = (pcm) => { let sum = 0; for (let i = 0; i < pcm.length; i += 2) { const n = pcm.readInt16LE(i) / 32768; sum += n * n; } return Math.sqrt(sum / (pcm.length / 2)); };
const gpuPeak = (samples) => samples.length ? { usedMax: Math.max(...samples.map((s) => s.used)), utilMax: Math.max(...samples.map((s) => s.util)), total: samples[0].total } : null;
function listen(name) {
  return new Promise((ok, no) => { const srv = createServer(); srv.once('error', no); srv.listen(name, () => ok(srv)); });
}

export class MoshiWorker {
  constructor({ exe, modelDir, modelRoot, tool = 'personaplex', device = 'Vulkan0', context = 1000, env = process.env, log = console.log, spawnImpl = spawn, label = 'Model', languages = ['en'], voiceCloning = false, quantize = null }) {
    Object.assign(this, { exe, modelDir, modelRoot, tool, device, context, env, log, spawnImpl, label, languages, voiceCloning, quantize });
    this.kind = 'moshi';
    this.info = null;
    this.active = false;
    this.dead = false;
    this.running = false;
    this.frames = 0;
    this.underruns = 0;
    this.dropped = 0;
    this.inputDrops = 0;
    this.text = '';
    this.onText = null;
  }

  // A conversation runs until /leave; a fresh process per conversation keeps the
  // model context free of the previous call and applies prompt/voice changes.
  async session({ card = {}, voice = {}, bytes = null, personality = {}, preview = false, botName = '' } = {}) {
    const language = card?.language ?? 'en';
    ensure(this.languages.includes(language), `${this.label} speaks ${this.languages.map((l) => l.toUpperCase()).join('/')} only. Select a matching character or switch back to another model.`);
    ensure(!this.active, 'Model is busy.');
    const prompt = this.systemPrompt({ ...card, name: card.name || botName }, personality, preview);
    let voicePath = null, dir = null;
    if (this.voiceCloning && Buffer.isBuffer(bytes) && bytes.length) {
      dir = await mkdtemp(join(tmpdir(), 'haru-moshi-reference-'));
      voicePath = join(dir, 'reference.wav');
      await writeFile(voicePath, bytes, { mode: 0o600 });
    }
    try {
      await this.start({ prompt, voicePath });
    } catch (e) {
      if (dir) await rm(dir, { recursive: true, force: true }).catch(() => {});
      throw e;
    }
    // moshi reads the reference while loading; the temp file can go afterwards.
    if (dir) await rm(dir, { recursive: true, force: true }).catch(() => {});
    this.active = true;
    this.outBuf = Buffer.alloc(0);
    this.inputBuf = Buffer.alloc(0);
    this.underruns = 0; this.dropped = 0; this.frames = 0;
    const bridge = new EventEmitter();
    bridge.stdout = new PassThrough(); bridge.stderr = new PassThrough();
    bridge.exitCode = null; bridge.signalCode = null;
    bridge.stdout.on('error', () => {}); bridge.stderr.on('error', () => {});
    let closed = false, first = false;
    const finish = (code) => {
      if (closed) return;
      closed = true;
      this.active = false;
      bridge.exitCode = code;
      bridge.stdin.destroy();
      bridge.stdout.end();
      bridge.stderr.end();
      bridge.emit('exit', code);
      this.finishOk?.();
    };
    this.finishOk = () => finish(0);
    bridge.stdin = new Writable({ write: (chunk, _enc, cb) => {
      try {
        ensure(!closed && chunk.length % 2 === 0, 'Model input closed.');
        this.inputBuf = Buffer.concat([this.inputBuf, chunk]);
        // Never carry more than 320 ms of unspoken input; drop the oldest audio.
        if (this.inputBuf.length > S16_BLOCK * 4) { this.inputDrops++; this.inputBuf = this.inputBuf.subarray(this.inputBuf.length - S16_BLOCK * 2); }
        cb();
      } catch (e) { cb(e); this.close(); }
    } });
    bridge.stdin.on('error', () => {});
    bridge.kill = () => { if (closed) return; this.close(); };
    bridge.hangUp = () => { if (closed) return; this.close(); };
    bridge.finished = new Promise((ok) => { this.finishWaiters ??= []; this.finishWaiters.push(() => { if (!closed) finish(0); ok(); }); });
    bridge.finished.catch(() => {});
    this.bridge = bridge;
    this.bridgeFirst = () => { if (!first) { first = true; bridge.stderr.write('HARU_LIVE_READY\n'); } };
    return { bridge };
  }

  async start({ prompt = '', voicePath = null } = {}) {
    await this.stopProcess();
    const cache = this.quantize && join(this.modelDir, `model.safetensors.${this.quantize}.gguf`);
    const converting = cache && !existsSync(cache);
    if (converting) {
      const disk = await statfs(this.modelDir).catch(() => null);
      ensure(!disk || disk.bavail * disk.bsize >= 5_000_000_000, `${this.label} needs about 5 GB of free disk space for its local GGUF cache.`);
    }
    const tag = randomBytes(4).toString('hex');
    const inName = `\\\\.\\pipe\\haru-moshi-${process.pid}-${tag}-in`;
    const outName = `\\\\.\\pipe\\haru-moshi-${process.pid}-${tag}-out`;
    this.inSrv = await listen(inName);
    this.outSrv = await listen(outName);
    this.inSock = null;
    this.inSrv.on('connection', (s) => {
      this.inSock = s;
      s.on('error', () => {});
      // Two silence frames start the duplex loop so the first reply can begin.
      for (let i = 0; i < 2; i++) s.write(Buffer.alloc(F32_BLOCK));
    });
    this.outSrv.on('connection', (s) => {
      let carry = Buffer.alloc(0);
      s.on('error', () => {});
      s.on('data', (d) => {
        carry = carry.length ? Buffer.concat([carry, d]) : d;
        while (carry.length >= F32_BLOCK) { this.receiveBlock(carry.subarray(0, F32_BLOCK)); carry = carry.subarray(F32_BLOCK); }
      });
    });
    const childEnv = { ...this.env, SDL_AUDIODRIVER: 'disk', SDL_DISKAUDIOFILEIN: inName, SDL_DISKAUDIOFILE: outName };
    for (const k of Object.keys(childEnv)) if (/(?:token|secret|password|api_key)/i.test(k)) delete childEnv[k];
    const args = ['-r', this.modelRoot, '-m', this.modelDir, '-c', String(this.context), '-d', this.device];
    if (this.quantize) args.push('-q', this.quantize, '-g');
    if (this.tool === 'personaplex') {
      if (voicePath) args.push('-v', voicePath);
      if (prompt) args.push('-p', prompt);
    }
    this.log(`[${this.label}] starting ${this.tool} on ${this.device}`);
    const t0 = performance.now();
    this.p = this.spawnImpl(this.exe, args, { env: childEnv, windowsHide: true, shell: false });
    this.tail = ''; this.text = '';
    this.exited = new Promise((ok) => this.p.once('exit', (code, signal) => ok({ code, signal })));
    this.readySignal = new Promise((ok, no) => { this.readyOk = ok; this.readyNo = no; });
    this.readySignal.catch(() => {});
    this.dead = false;
    this.readyDone = false;
    this.p.stdout.setEncoding('utf8');
    this.p.stdout.on('data', (d) => { try { this.consume(d); } catch (e) { this.fail(e); } });
    this.p.stderr.on('data', (d) => { if (process.env.HARU_DEBUG_MOSHI) this.log('[moshi stderr] ' + String(d).trim().slice(0, 400)); });
    this.p.on('error', () => this.fail(bad(`Could not launch ${this.tool}.exe.`)));
    this.p.on('exit', () => { if (!this.stopping) this.fail(bad(`${this.label} stopped. Start the bot again.`)); });
    const timeoutMessage = converting
      ? `${this.label} did not finish its first load. Check free disk space and system memory for conversion, and GPU memory for inference.`
      : `${this.label} did not become ready. Check GPU memory and driver.`;
    const timer = setTimeout(() => this.fail(bad(timeoutMessage)), converting ? 15 * 60_000 : 180_000);
    timer.unref?.();
    try {
      await this.readySignal;
    } catch (error) {
      await this.stopProcess();
      if (converting) await rm(cache, { force: true }).catch(() => {});
      throw error;
    } finally { clearTimeout(timer); }
    this.loadMs = Math.round(performance.now() - t0);
    this.running = true;
    this.startClock();
  }

  consume(data) {
    this.tail += data;
    let end;
    while ((end = this.tail.indexOf('\n')) !== -1) {
      const line = this.tail.slice(0, end).trim();
      this.tail = this.tail.slice(end + 1);
      if (!line) continue;
      if (line === 'ready') {
        this.setInfo();
        continue;
      }
      const mem = /free memory: (\d+) MiB/.exec(line);
      if (mem) { this.freeMb = Number(mem[1]); continue; }
      if (/^(loading|found model path|using audio prompt|using system prompt|using voice embedding|seed:|context:|auto adjusting|done loading|device memory delta|run frames|run time|frame rate)/.test(line)) continue;
      if (/^[\w.-]+\.(?:dll|exe)$/i.test(line)) continue;
      // Remaining stdout is generated text, one fragment per frame.
      this.text = (this.text + ' ' + line).slice(-4000);
      this.onText?.(line);
    }
  }

  setInfo() {
    this.info ??= { architecture: this.tool === 'personaplex' ? 'personaplex' : 'moshi', task: 'dialogue', sample_rate: RATE, frame_samples: BLOCK, device: this.device, backend: 'moshi.cpp', weight_type: 'q4_k' };
  }

  startClock() {
    this.sentFrames = 0;
    this.t0 = performance.now();
    this.inputBuf = Buffer.alloc(0);
    this.lastInputAt = 0;
    const tick = () => {
      if (this.dead || !this.running) return;
      if (this.inSock && this.inSock.writable) {
        const now = performance.now();
        const target = Math.floor((now - this.t0) / BLOCK_MS);
        if (target > this.sentFrames) {
          const skip = Math.min(target - this.sentFrames, 4);
          if (skip > 1) this.dropped += skip - 1;
          this.sentFrames = target;
        }
        if (this.inputBuf.length >= S16_BLOCK) {
          this.inSock.write(toF32(this.inputBuf.subarray(0, S16_BLOCK), Buffer.alloc(F32_BLOCK)));
          this.inputBuf = this.inputBuf.subarray(S16_BLOCK);
        } else {
          if (this.active && this.lastInputAt && now - this.lastInputAt > 400) this.underruns++;
          this.inSock.write(Buffer.alloc(F32_BLOCK));
        }
        this.frames++;
        if (this.inputBuf.length) this.lastInputAt = now;
      }
      const next = this.t0 + this.sentFrames * BLOCK_MS;
      this.timer = setTimeout(tick, Math.max(5, Math.min(BLOCK_MS, next - performance.now())));
      this.timer.unref?.();
    };
    tick();
  }

  receiveBlock(f32) {
    // The child's stdout is block buffered, so the first reply frame is the
    // reliable readiness signal; the "ready" line may arrive much later.
    if (!this.readyDone) { this.readyDone = true; this.setInfo(); this.readyOk?.({ ready: true, ...this.info }); }
    if (!this.active || !this.bridge) return;
    const s16 = toS16(f32, Buffer.alloc(S16_BLOCK));
    this.outBuf = this.outBuf.length ? Buffer.concat([this.outBuf, s16]) : s16;
    while (this.outBuf.length >= OUT_CHUNK) {
      this.bridge.stdout.write(this.outBuf.subarray(0, OUT_CHUNK));
      this.outBuf = this.outBuf.subarray(OUT_CHUNK);
      this.bridgeFirst?.();
    }
  }

  // PersonaPlex takes one short natural-language system prompt, not a card.
  systemPrompt(card = {}, personality = {}, preview = false) {
    const name = String(card.name ?? '').trim().slice(0, 40);
    const persona = String([card.persona, card.description].filter(Boolean).join(' ')).replace(/\s+/g, ' ').trim();
    const traits = String(personality.stable?.traits || personality.traits || '').replace(/\s+/g, ' ').trim();
    const mood = String(personality.mood?.label || '').replace(/\s+/g, ' ').trim();
    const intro = preview ? 'Greet the other person first and say a short sentence.' : 'Talk naturally with the other person. Keep every reply short.';
    const who = name ? `You are ${name}, a voice companion in a live voice chat.` : 'You are a voice companion in a live voice chat.';
    const memory = String(personality.memoryBrief ?? '').replace(/\s+/g, ' ').trim().slice(0, 300);
    const tone = friendshipTone({bond:personality.bond, banter:personality.banter, group:personality.group});
    const parts = [`${who} ${intro}`, languageDirective(personality.languageMode ?? 'auto', card?.language ?? 'en'), tone, memory ? `Relevant memories: ${memory}` : '', persona.slice(0, 380), traits ? `Traits: ${traits.slice(0, 160)}` : '', mood ? `Current mood: ${mood.slice(0, 80)}` : ''];
    return parts.filter(Boolean).join(' ').replace(/\s+/g, ' ').slice(0, 900).trim();
  }

  async preview({ character, personality, voice, reference, seconds = 12, botName = '' } = {}) {
    ensure(Number.isInteger(seconds) && seconds >= 4 && seconds <= 20, 'Preview duration must be 4-20 seconds.');
    const { bridge } = await this.session({ card: character, personality, bytes: reference, preview: true, botName });
    const chunks = []; let total = 0;
    const onData = (pcm) => { chunks.push(pcm); total += pcm.length; };
    bridge.stdout.on('data', onData);
    try { await sleep(seconds * 1000); } finally { bridge.stdout.off('data', onData); bridge.kill(); }
    const pcm = Buffer.concat(chunks, total);
    ensure(pcm.length >= RATE * 2 && rms(pcm) > 0.003, 'The model did not speak audibly. Try another voice or preview again.');
    return { wav: wavFromPcm(pcm), played: false };
  }

  // The honest measure for a duplex model is a live feed, not the -b mode:
  // -b reported 7.6-18.6 frames/s on the same build while the live loop held
  // 12.4 frames/s for 90 s. Feed real speech at the 12.5 fps clock and count
  // the frames that actually come back.
  async benchmark({ bytes, seconds = 20 } = {}) {
    ensure(Buffer.isBuffer(bytes) && bytes.length > 44, 'A reference recording is required for benchmarking.');
    ensure(!this.active, 'A live conversation is active.');
    ensure(Number.isFinite(seconds) && seconds >= 10 && seconds <= 120, 'Benchmark length must be 10-120 seconds.');
    const pcm = bytes.subarray(44, 44 + (bytes.length - 44) - ((bytes.length - 44) % S16_BLOCK));
    ensure(pcm.length >= S16_BLOCK * 25, 'The reference recording is too short to benchmark.');
    const sampler = gpuSampler(500);
    sampler.start();
    const started = performance.now();
    let bridge = null;
    try {
      ({ bridge } = await this.session({ card: { name: 'Haru', language: this.languages[0] }, bytes, personality: {} }));
      let outBytes = 0, blocks = 0, firstAt = 0;
      bridge.stdout.on('data', (d) => { outBytes += d.length; blocks += d.length / S16_BLOCK; if (!firstAt) { firstAt = performance.now(); t0 = firstAt; } });
      let off = 0, t0 = 0;
      const feed = setInterval(() => {
        if (off + S16_BLOCK > pcm.length) off = 0;
        try { bridge.stdin.write(pcm.subarray(off, off + S16_BLOCK)); } catch {}
        off += S16_BLOCK;
      }, BLOCK_MS);
      const until = performance.now() + seconds * 1000;
      while (performance.now() < until) await sleep(250);
      clearInterval(feed);
      // Measure from the first returned frame: model load time is reported
      // separately and must not be folded into duplex throughput.
      ensure(t0 > 0, 'The model never produced audio.');
      const wallSec = (performance.now() - t0) / 1000;
      const audioSec = blocks * (BLOCK_MS / 1000);
      ensure(blocks >= seconds * 12.5 * 0.9, `${this.label} produced ${blocks.toFixed(0)} of ${(seconds * 12.5).toFixed(0)} expected frames; it cannot sustain a live call.`);
      return {
        backend: 'moshi.cpp', weight: 'q4_k', device: this.device, mode: 'live-duplex',
        frames: Math.round(blocks), blocks: Math.round(blocks),
        audioSec: +audioSec.toFixed(2), wallSec: +wallSec.toFixed(2), rtf: +(wallSec / audioSec).toFixed(3),
        firstAudioMs: firstAt ? Math.round(firstAt - started) : null,
        frameMs: { p50: BLOCK_MS, p95: BLOCK_MS, p99: BLOCK_MS },
        throughputFps: +(blocks / wallSec).toFixed(2), realTime: blocks / wallSec >= 12.4,
        underruns: this.underruns, inputDrops: this.inputDrops,
        gpuPeak: gpuPeak(sampler.samples), gpuSamples: sampler.samples.length,
        loadMs: this.loadMs ?? null,
      };
    } finally {
      bridge?.kill?.();
      await sleep(400);
      await sampler.stop();
    }
  }

  // Load once at activation so a broken runtime or model fails before a call.
  async warm() {
    if (!this.running || this.dead) await this.start({});
    return this.ready();
  }

  ready() {
    ensure(!this.dead && this.running, `${this.label} is not loaded.`);
    return { ready: true, ...(this.info ?? {}) };
  }

  fail(e) {
    if (this.dead) return;
    this.dead = true;
    this.active = false;
    this.readyNo?.(e);
    for (const fn of this.finishWaiters ?? []) { try { fn(); } catch {} }
    this.finishWaiters = [];
    this.log(`[${this.label}] ` + (e instanceof UserError ? e.message : 'Worker failed.'));
  }

  close() {
    this.active = false;
    this.finishOk?.();
    this.stopProcess().catch(() => {});
  }

  async stopProcess() {
    const p = this.p;
    this.p = null;
    this.stopping = true;
    this.running = false;
    clearTimeout(this.timer);
    try { this.inSock?.destroy(); this.outSock?.destroy(); } catch {}
    try { this.inSrv?.close(); this.outSrv?.close(); } catch {}
    this.inSock = null;
    if (p) {
      try { p.kill(); } catch {}
      await Promise.race([new Promise((ok) => p.once('exit', ok)), sleep(4000)]);
    }
    this.stopping = false;
  }

  async unload() {
    this.dead = true;
    await this.stopProcess();
  }
  closeNow() { this.unload().catch(() => {}); }
}
