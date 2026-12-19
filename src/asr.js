// ASR side channel (control/docs/ASR-SIDECHANNEL.md, M1-M3).
// Per-speaker audio is tapped AFTER downsample (24 kHz mono s16le) and copied
// into bounded in-memory rings. Workers run per speaker or share the Parakeet
// weights while keeping streams isolated. Nothing here blocks, throws into
// the voice path, or writes audio to disk.
import { spawn } from 'node:child_process';
import { createHash, randomUUID } from 'node:crypto';
import { performance } from 'node:perf_hooks';
import { join } from 'node:path';
import { safeChildEnv } from './safe-child-env.js';
import { CaptureTimeline } from './asr-timeline.js';
import { SpeechEvidence } from './speech-evidence.js';
import { PARAKEET_BACKEND, ParakeetPool } from './parakeet.js';
import { StreamingVad } from './streaming-vad.js';
import { NEMOTRON_BACKEND, NEMOTRON_GAP_LIMIT_MS, nemotronArgs, observeNemotronAudio } from './nemotron.js';

export const ASR_RATE = 24000;
export const ASR_RING_MS = 30000;
export const ASR_CHUNK_MS = 160;
export const ASR_FAST_CHUNK_MS = 80;
export const ASR_MAX_STDIN_BYTES = 512 * 1024;
export const ASR_MAX_TRANSCRIPT = 500;
const BYTES_PER_MS = ASR_RATE * 2 / 1000;

// VAD onset is a hint, not proof someone interrupted. Count live input only,
// never padded silence, time spent waiting for packets or a different mic.
// Short words still take the normal final-transcript path.
function confirmInterruption(sp, pcm, mono, onInterruption) {
  const hint = sp.interruptHint;
  if (mono - hint.last > 200 || mono - hint.start > 900) {
    sp.interruptHint = null;
    return;
  }
  hint.last = mono;
  hint.evidence?.push(pcm);
  for (let offset=0; offset+1<pcm.length; offset+=2) {
    const sample=pcm.readInt16LE(offset);
    hint.energy += sample*sample;
    if (++hint.samples < ASR_RATE/50) continue;
    if (hint.energy >= hint.samples*(32768*0.006)**2) {
      hint.voiced += 20;
      hint.quiet = 0;
    } else if ((hint.quiet += 20) >= 100) hint.voiced = 0;
    hint.samples = hint.energy = 0;
    if (hint.voiced >= 200 && !hint.evidence?.noiseOnly()) {
      sp.interruptHint = null;
      if (hint.event) hint.event.confirmed = true;
      try { onInterruption(sp.userId, hint.key, hint.event); } catch {}
      return;
    }
  }
}
const COHERE_FRAME_MS = 20;
const COHERE_GAP_LIMIT_MS = 520;
const COHERE_DRAFT_MAX_REGION_MS = 8000;

function candidateKey(start, end) {
  return Number.isSafeInteger(start) && Number.isSafeInteger(end) && start >= 0 &&
    end > start && end - start <= COHERE_DRAFT_MAX_REGION_MS ? `${start}:${end}` : null;
}

export class AsrHub {
  constructor({ exe, reduxExe = join(process.cwd(),'vendor','transcribe-redux','kiku-redux-asr.exe'), model = 'parakeet-tdt-0.6b-v3:q8_0', device = 'cpu', language = 'en', vad = 'silero-vad', earlyVad = null, fastEndpoint = false, captureTurnAudio = () => false, continuationVadFor = null, cohereFor = null, store, scopeFor = () => '', enabled = () => false, onFinal = null, onCaption = null, onCandidate = null, onSpeechStart = null, onInterruption = null, onDiscarded = null, spawnImpl = spawn, log = console.log, ringMs = ASR_RING_MS, chunkMs, flushAfterMs = 120, maxSpeakers = 8, idleTimeoutMs = 120000, stopTimeoutMs = 3000 } = {}) {
    this.language = language;
    Object.assign(this, { exe, reduxExe, backend:'speech.cpp', model, device, vad, earlyVad, fastEndpoint, captureTurnAudio, continuationVadFor, cohereFor, store, scopeFor, setting: enabled, onFinal, onCaption, onCandidate, onSpeechStart, onInterruption, onDiscarded, spawnImpl, log, ringBytes: ringMs * BYTES_PER_MS, chunkMs, flushAfterMs, maxSpeakers, idleTimeoutMs, stopTimeoutMs });
    this.speakers = new Map();
    this.closed = false;
    this.paused = false;
    this.retiring = new Set();
  }
  // Off by default: nothing is spawned, buffered or transcribed while disabled.
  get enabled() { try { return !this.closed && !this.paused && !!this.setting(); } catch { return false; } }
  get fastEndpointEnabled() { return this.fastEndpoint && this.backend === 'speech.cpp'; }
  get chunkBytes() { return (this.chunkMs ?? (this.fastEndpointEnabled ? ASR_FAST_CHUNK_MS : ASR_CHUNK_MS)) * BYTES_PER_MS; }
  get cpuParakeet() {
    return this.backend === 'speech.cpp' && this.device === 'cpu' &&
      /(?:^|[\\/])parakeet-tdt-0\.6b-v3(?::(?:q8_0|f16)|-(?:q8_0|f16)\.gguf)?$/i.test(this.model);
  }
  cohereConfig(id) {
    if (!this.cpuParakeet) return null;
    try { return this.cohereFor?.(id) ?? null; } catch { return null; }
  }
  prewarmCohere(userId, signal) {
    const id = String(userId ?? '');
    if (!id || !signal || signal.aborted || !this.enabled || this.speakers.has(id) ||
        this.speakers.size >= this.maxSpeakers) return false;
    if (this.backend === PARAKEET_BACKEND) {
      if (!this.parakeet || this.retiring.size) return false;
      return !this.open(id, null, signal).dead;
    }
    if (this.backend === NEMOTRON_BACKEND) {
      if (!this.nemotron || this.speakers.size || this.retiring.size) return false;
      return !this.open(id, null, signal).dead;
    }
    const cohere = this.cohereConfig(id);
    if (!cohere || signal.aborted || !this.enabled) return false;
    this.open(id, cohere, signal);
    return true;
  }
  // Stop every per-speaker worker before freeing models. While paused, audio
  // packets cannot silently create replacement GPU workers in the same call.
  async pause() {
    this.paused = true;
    const speakers = [...this.speakers.values()];
    this.speakers.clear();
    const children = new Set([...this.retiring, ...speakers.flatMap(sp=>[sp.child,sp.earlyVad?.process]).filter(Boolean)]);
    const waits = [...children].map(child => {
      this.trackRetiring(child);
      return new Promise(resolve => {
        if (child.exitCode != null || child.signalCode != null) return resolve(true);
        let done = false;
        const finish = result => {
          if (done) return;
          done = true;
          clearTimeout(timer);
          child.off?.('exit',onExit);
          child.off?.('close',onExit);
          resolve(result);
        };
        const onExit = () => finish(true);
        const timer = setTimeout(()=>finish(false),this.stopTimeoutMs);
        child.once('exit',onExit);
        child.once('close',onExit);
      });
    });
    for (const sp of speakers) this.kill(sp);
    // Retry stopping any previously unconfirmed children without losing handles.
    for (const child of children) { try { child.kill?.(); } catch {} }
    const results = await Promise.all(waits);
    for (const child of children) if (child.exitCode != null || child.signalCode != null) this.retiring.delete(child);
    return {stopped:results.filter(Boolean).length,unconfirmed:results.filter(x=>!x).length};
  }
  resume() { if (!this.closed && this.retiring.size===0) this.paused = false; return !this.paused; }
  tap(userId, pcm, name = '', capture = null) {
    try {
      if (!this.enabled || !Buffer.isBuffer(pcm) || !pcm.length) return;
      const id = String(userId ?? '');
      if (!id) return;
      let sp = this.speakers.get(id);
      if (!sp) {
        // Never start a second copy of the full checkpoint for a group call.
        if (this.backend === NEMOTRON_BACKEND && (this.speakers.size || this.retiring.size)) return;
        if (this.speakers.size >= this.maxSpeakers) return;
        sp = this.open(id);
      }
      if (sp.releasePreparation) {
        sp.releasePreparation();
        sp.releasePreparation = null;
        this.arm(sp);
      }
      if (sp.cohere?.isCurrent?.() === false) {
        this.workerFailed(sp, 'the session changed');
        return;
      }
      if (name) sp.name = String(name).slice(0, 80);
      const mono = Number.isFinite(capture?.monotonicMs) ? capture.monotonicMs : performance.now();
      const wall = Number.isFinite(capture?.utcMs) ? capture.utcMs : Date.now();
      if (!sp.clockAnchor) sp.clockAnchor = {mono, wall};
      if (Math.abs(wall - (sp.clockAnchor.wall + mono - sp.clockAnchor.mono)) > 1000) sp.clockUncertain = true;
      sp.lastAudioAt = Date.now();
      const duration = pcm.length / BYTES_PER_MS;
      const captureStart = sp.clockAnchor.wall + (mono - sp.clockAnchor.mono) - duration;
      if (sp.cohere || sp.nemotron) {
        const stream = sp.cohere ?? sp.nemotron;
        if (stream.lastPacketAt !== null && mono - stream.lastPacketAt >= this.flushAfterMs) {
          this.fillStreamingGap(sp, mono - duration);
        }
        stream.lastPacketAt = mono;
        stream.gapSilenceMs = 0;
        if (sp.nemotron) {
          observeNemotronAudio(stream, pcm, sp.sent + sp.buffered);
          if (stream.candidate && stream.lastVoiceMs > stream.candidate.endMs + 40) this.revokeNative(sp);
        }
      }
      if (sp.interruptHint) confirmInterruption(sp, pcm, performance.now(), this.onInterruption);
      this.buffer(sp, pcm, captureStart);
      this.pump(sp);
      sp.earlyVad?.push(pcm);
      clearTimeout(sp.flushTimer);
      sp.flushTimer = setTimeout(() => this.flushAudio(sp), this.flushAfterMs);
      sp.flushTimer.unref?.();
    } catch { /* the voice path is never affected */ }
  }
  detach(userId) {
    const id = String(userId ?? '');
    const sp = this.speakers.get(id);
    if (!sp) return;
    this.speakers.delete(id);
    this.kill(sp);
  }
  close() {
    this.closed = true;
    for (const sp of [...this.speakers.values()]) this.kill(sp);
    this.speakers.clear();
    for (const child of this.retiring) { try { child.kill?.(); } catch {} }
  }
  open(userId, cohere = this.cohereConfig(userId), preparationSignal = null) {
    const sp = { userId, streamId: randomUUID(), name: '', ring: [], buffered: 0, dropped: 0, sent: 0, flushPending: false, clockAnchor: null, clockUncertain: false, timeline: new CaptureTimeline(), utterances: new Map(), child: null, dead: false, logged: false, lastAudioAt: Date.now(), timer: null, flushTimer: null, seq: 0 };
    if (this.captureTurnAudio()) sp.audio = [];
    this.speakers.set(userId, sp);
    if (preparationSignal) {
      const cancel = () => { if (this.speakers.get(userId) === sp) this.detach(userId); };
      preparationSignal.addEventListener('abort',cancel,{once:true});
      sp.releasePreparation = () => preparationSignal.removeEventListener('abort',cancel);
    }
    this.start(sp, cohere);
    return sp;
  }
  start(sp, cohere = null) {
    const parakeet = this.backend===PARAKEET_BACKEND ||
      (!cohere && this.backend==='speech.cpp' && /parakeet/i.test(this.model));
    sp.evidence = parakeet ? new SpeechEvidence() : null;
    if (this.backend === PARAKEET_BACKEND) {
      try {
        sp.chunkBytes = 80 * BYTES_PER_MS;
        this.parakeetPool ??= new ParakeetPool(this);
        this.parakeetPool.attach(sp);
        this.arm(sp);
      } catch { this.fail(sp,'could not start'); }
      return;
    }
    const redux = this.backend === 'transcribe.cpp';
    const native = this.backend === NEMOTRON_BACKEND;
    let continuationVad;
    if (!cohere && this.cpuParakeet) {
      try { continuationVad = this.continuationVadFor?.(sp.userId); } catch {}
    }
    const exe = native ? this.nemotron?.python : cohere?.python ?? (redux ? this.reduxExe : this.exe);
    if (!exe) { sp.dead = true; return; }
    sp.continuationProfile = !!(native || cohere || continuationVad);
    sp.chunkBytes = native || cohere ? COHERE_FRAME_MS * BYTES_PER_MS :
      continuationVad ? (this.chunkMs ?? ASR_FAST_CHUNK_MS) * BYTES_PER_MS : this.chunkBytes;
    const earlyVad = native || cohere ? null : continuationVad || this.earlyVad;
    if (native) sp.nemotron = { ready:false, lastPacketAt:null, gapSilenceMs:0, lastVoiceMs:0, candidate:null };
    if (cohere) sp.cohere = {audio:[], seen:0, bytes:0, committed:0, pending:new Set(),
      isCurrent:cohere.isCurrent, draft:cohere.draft === true, startedAt:performance.now(), readyAt:null, lastPacketAt:null, gapSilenceMs:0, awaitedItem:null};
    try {
      const args = native ? nemotronArgs(this.nemotron, this.model, this.language) : cohere ? cohere.args : redux ? [this.model] :
        ['asr', this.model, '-', '--rate', String(ASR_RATE), '--vad', this.vad, '--format', 'json', '--device', this.device];
      if (!cohere && (continuationVad || this.fastEndpointEnabled)) {
        args.push('--min-silence-duration-ms', '350', '--speech-pad-ms', continuationVad ? '300' : '90');
      }
      if (continuationVad) args.push('--threads', '2');
      const env = safeChildEnv();
      if (cohere) {
        env.KIKU_COHERE_PRIME_DECODER = sp.releasePreparation ? '1' : '0';
        env.KIKU_COHERE_DIALOG_DRAFT = cohere.draft === true ? '1' : '0';
      }
      const child = this.spawnImpl(exe, args, { stdio: ['pipe', 'pipe', 'pipe'], windowsHide: true, shell: false, env });
      sp.child = child;
      const failed = reason => { if (sp.child === child) this.workerFailed(sp, reason); };
      child.stdin.on('error', () => { if (cohere || native) failed('audio pipe closed'); });
      child.stdin.on('drain', () => { if (sp.child === child) this.pump(sp); });
      child.stdout.setEncoding?.('utf8');
      let tail = '';
      child.stdout.on('data', (d) => {
        try {
          if (sp.child !== child) return;
          tail += String(d);
          let end;
          while ((end = tail.indexOf('\n')) !== -1) {
            const line = tail.slice(0, end).trim();
            tail = tail.slice(end + 1);
            if (line && sp.child === child) this.message(sp, line);
          }
          if (tail.length > 65536) tail = tail.slice(-4096);
        } catch {}
      });
      child.stderr.on('data', () => {});
      child.on('error', () => failed('could not start'));
      child.on('exit', () => failed('stopped'));
      if (cohere) this.armCohere(sp, 10000);
      if (native) this.armCohere(sp, 90000);
      this.arm(sp);
    } catch { this.workerFailed(sp, 'could not start'); }
    if (!sp.dead && earlyVad) {
      try {
        sp.earlyVad = new StreamingVad(earlyVad,this.spawnImpl,() => {
          if (!sp.dead && this.enabled && this.speakers.get(sp.userId) === sp) {
            this.speechHint(sp);
          }
        },() => {
          sp.continuationProfile = false;
          this.log('[ASR] Early voice detection stopped; using ASR speech events.');
        });
      } catch {
        sp.continuationProfile = false;
        this.log('[ASR] Could not start early voice detection; using ASR speech events.');
      }
    }
  }
  buffer(sp, pcm, captureStart = null, elapsedGap = false) {
    const chunk = {data:Buffer.from(pcm), captureStart, elapsedGap};
    sp.ring.push(chunk);
    const cohere = sp.cohere;
    if (cohere) {
      cohere.audio.push({...chunk, offset:cohere.seen});
      cohere.seen += pcm.length;
      cohere.bytes += pcm.length;
      while (cohere.bytes > this.ringBytes) cohere.bytes -= cohere.audio.shift().data.length;
    }
    sp.buffered += pcm.length;
    // Bounded ring: drop the OLDEST audio, never grow past ringMs.
    while (sp.buffered > this.ringBytes) {
      const first = sp.ring[0], over = sp.buffered - this.ringBytes;
      if (first.data.length <= over) { sp.ring.shift(); sp.buffered -= first.data.length; sp.dropped += first.data.length; }
      else { first.data = first.data.subarray(over); if (first.captureStart !== null) first.captureStart += over / BYTES_PER_MS; sp.buffered -= over; sp.dropped += over; }
    }
  }
  take(sp, n) {
    const parts = [];
    let left = n;
    while (left > 0) {
      const first = sp.ring[0], use = Math.min(first.data.length, left);
      parts.push(first.data.subarray(0, use));
      sp.timeline.add(sp.sent + (n-left), use, first.captureStart, sp.dropped > 0 || sp.clockUncertain, first.elapsedGap);
      left -= use;
      if (use === first.data.length) sp.ring.shift(); else { first.data = first.data.subarray(use); if (first.captureStart !== null) first.captureStart += use / BYTES_PER_MS; }
    }
    sp.buffered -= n;
    const data = parts.length === 1 ? parts[0] : Buffer.concat(parts, n);
    if (sp.audio) {
      // Retain offsets in the worker's input stream, including inserted silence.
      sp.audio.push({offset:sp.sent,data});
      const cutoff = sp.sent + n - this.ringBytes;
      while (sp.audio[0].offset + sp.audio[0].data.length <= cutoff) sp.audio.shift();
    }
    return data;
  }
  turnAudio(sp, startMs, endMs) {
    if (!sp.audio?.length || !Number.isFinite(startMs) || !Number.isFinite(endMs)) return null;
    const start = 2 * Math.round(startMs * ASR_RATE / 1000);
    const end = 2 * Math.round(endMs * ASR_RATE / 1000);
    if (start < Math.max(0, sp.sent - this.ringBytes, sp.audio[0].offset) || end > sp.sent || end <= start) return null;
    const parts = [];
    for (const {offset, data} of sp.audio) {
      if (offset >= end) break;
      if (offset + data.length > start) parts.push(data.subarray(Math.max(0,start-offset),end-offset));
    }
    const pcm = Buffer.concat(parts);
    return pcm.length === end - start ? pcm : null;
  }
  sendAudio(sp, size) {
    const data = this.take(sp, size);
    sp.evidence?.push(data);
    if (sp.parakeet) sp.parakeet.write(sp, data);
    else sp.child.stdin.write(data);
    sp.sent += data.length;
  }
  pump(sp) {
    if (sp.dead || !sp.child?.stdin?.writable) return;
    const chunkBytes = sp.chunkBytes;
    while (sp.buffered >= chunkBytes) {
      // Child is behind: keep the audio in the bounded ring and let it drop.
      if (sp.child.stdin.writableLength > ASR_MAX_STDIN_BYTES) return;
      try { this.sendAudio(sp, chunkBytes); } catch { return; }
    }
    if (sp.flushPending && sp.buffered && sp.child.stdin.writableLength <= ASR_MAX_STDIN_BYTES) {
      try { this.sendAudio(sp, sp.buffered); } catch { return; }
    }
    if (!sp.buffered) sp.flushPending = false;
  }
  fillCohereGap(sp, through) { this.fillStreamingGap(sp, through); }
  fillStreamingGap(sp, through) {
    const stream = sp.cohere ?? sp.nemotron;
    const {lastPacketAt, gapSilenceMs} = stream;
    // Fractional monotonic timestamps can subtract to 99.999999999 ms at
    // an exact frame boundary. Only tolerate a nanosecond of round-off.
    const elapsed = Math.floor((through - lastPacketAt + 1e-6) / COHERE_FRAME_MS) * COHERE_FRAME_MS;
    const quiet = Math.min(sp.nemotron ? NEMOTRON_GAP_LIMIT_MS : COHERE_GAP_LIMIT_MS, elapsed);
    if (quiet <= gapSilenceMs) return;
    stream.gapSilenceMs = quiet;
    this.buffer(sp, Buffer.alloc((quiet - gapSilenceMs) * BYTES_PER_MS), null, true);
    this.pump(sp);
  }
  flushAudio(sp) {
    if (sp.dead || !this.enabled || this.speakers.get(sp.userId) !== sp) return;
    if (sp.cohere || sp.nemotron) {
      const stream = sp.cohere ?? sp.nemotron;
      if (stream.lastPacketAt === null) return;
      // Leave one frame for the next arrival. Feeding the entire tail now
      // would tell Silero that more silence had elapsed than on the call.
      this.fillStreamingGap(sp, performance.now() - COHERE_FRAME_MS);
      const limit = sp.nemotron ? NEMOTRON_GAP_LIMIT_MS : COHERE_GAP_LIMIT_MS;
      if ((sp.cohere ?? sp.nemotron) === stream && stream.gapSilenceMs < limit) {
        const nextAt = stream.lastPacketAt + stream.gapSilenceMs + 2 * COHERE_FRAME_MS;
        sp.flushTimer = setTimeout(() => this.flushAudio(sp), Math.max(1, nextAt - performance.now()));
        sp.flushTimer.unref?.();
      }
      return;
    }
    sp.earlyVad?.endUtterance();
    // speech.cpp's VAD needs a short silence tail after Discord stops sending
    // packets. Redux is an offline fixed-frame adapter, so complete its frame.
    const frame = 5000 * BYTES_PER_MS;
    const pending = sp.sent + sp.buffered;
    const silence = this.backend === 'transcribe.cpp'
      ? (frame - pending % frame) % frame
      : 800 * BYTES_PER_MS;
    if (silence) this.buffer(sp, Buffer.alloc(silence));
    sp.flushPending = true;
    this.pump(sp);
  }
  message(sp, line) {
    if (sp.dead || !this.enabled) return;
    if (sp.cohere?.isCurrent?.() === false) {
      this.workerFailed(sp, 'the session changed');
      return;
    }
    let msg;
    try { msg = JSON.parse(line); } catch { return; }
    if (msg.error || msg.type === 'error') { this.workerFailed(sp, 'reported an error'); return; }
    const type = String(msg.type ?? msg.event ?? '');
    if (sp.nemotron && type === 'ready') {
      sp.nemotron.ready = true;
      clearTimeout(sp.cohereTimer);
      return;
    }
    if (sp.cohere && type === 'ready') {
      sp.cohere.readyAt ??= performance.now();
      clearTimeout(sp.cohereTimer);
      return;
    }
    if (type === 'transcription.candidate' || type === 'transcription.candidate_revoked') {
      const key = candidateKey(msg.audio_start_ms, msg.audio_end_ms);
      if (sp.nemotron) {
        const state = sp.nemotron;
        if (type === 'transcription.candidate_revoked') {
          if (state.candidate?.key === key) this.revokeNative(sp);
          return;
        }
        if (!key || !state.ready || msg.item_id !== state.item || sp.dropped ||
            typeof msg.text !== 'string' || !msg.text.trim() || msg.text.length > ASR_MAX_TRANSCRIPT ||
            msg.audio_end_ms > sp.sent / BYTES_PER_MS || state.lastVoiceMs > msg.audio_end_ms + 40) return;
        this.revokeNative(sp);
        state.candidate = {key, text:msg.text, endMs:msg.audio_end_ms};
        this.reportCandidate(sp, key, msg.text);
        return;
      }
      if (sp.cohere?.draft && key) {
        const text = type === 'transcription.candidate' && typeof msg.text === 'string'
          ? msg.text.slice(-ASR_MAX_TRANSCRIPT) : '';
        this.reportCandidate(sp, key, text);
      }
      return;
    }
    const key = typeof msg.item_id === 'string' && msg.item_id ? msg.item_id.slice(0,200) : '__legacy__';
    if (sp.nemotron) {
      const state = sp.nemotron;
      if (!state.ready || key === '__legacy__') return;
      if (type === 'speech_started') {
        this.revokeNative(sp);
        state.item = key;
      } else if (type === 'transcription.completed' && key === state.item) {
        state.item = null;
        const end = msg.audio_end_ms;
        if (!Number.isSafeInteger(end) || !Number.isSafeInteger(msg.audio_start_ms) ||
            msg.audio_start_ms < 0 || msg.audio_start_ms >= end ||
            end + 520 > sp.sent / BYTES_PER_MS || state.lastVoiceMs > end + 40 ||
            !msg.text?.trim?.() || msg.text.length > ASR_MAX_TRANSCRIPT) {
          this.revokeNative(sp);
          sp.utterances.delete(key);
          return;
        }
        const candidate = state.candidate;
        if (candidate && candidate.text === msg.text && candidate.key === candidateKey(msg.audio_start_ms, end)) {
          state.candidate = null;
        } else this.revokeNative(sp);
      } else return;
    }
    let segment = sp.utterances.get(key);
    if (!segment) { segment = {text:'', startMs:null, endMs:null}; sp.utterances.set(key, segment); }
    // Bound incomplete or malformed worker events; never mix different IDs.
    if (sp.utterances.size > 64) sp.utterances.delete(sp.utterances.keys().next().value);
    if (type === 'speech_started' || type.endsWith('.speech_started')) { segment.text = ''; if(Number.isFinite(msg.audio_start_ms))segment.startMs=msg.audio_start_ms; this.speechHint(sp, key); this.arm(sp); return; }
    const stopped = type === 'speech_stopped' || type.endsWith('.speech_stopped');
    if (stopped && (sp.interruptHint?.key === key || sp.interruptHint?.key === undefined)) sp.interruptHint = null;
    if (stopped && Number.isFinite(msg.audio_end_ms)) {
      segment.endMs=msg.audio_end_ms;
      if (sp.cohere) {
        sp.cohere.pending.add(key);
        if (sp.cohere.pending.size === 1) this.armCohere(sp, 4500);
      }
    }
    const delta = /delta/.test(type) || typeof msg.delta === 'string';
    const text = typeof msg.text === 'string' ? msg.text : typeof msg.transcript === 'string' ? msg.transcript : typeof msg.delta === 'string' ? msg.delta : typeof msg.partial === 'string' ? msg.partial : typeof msg.completed === 'string' ? msg.completed : '';
    if (text) {
      if (delta) segment.text = (segment.text + text).slice(-ASR_MAX_TRANSCRIPT);
      else segment.text = (text || segment.text).slice(-ASR_MAX_TRANSCRIPT);
    }
    const final = msg.final === true || msg.is_final === true || typeof msg.completed === 'string' || /completed|final/.test(type) || (!!text && /committed|stopped/.test(type));
    if (!final && text && !sp.evidence?.reject(segment.text,segment.startMs,sp.sent/BYTES_PER_MS)) {
      try { this.onCaption?.({userId:sp.userId,streamId:sp.streamId,name:sp.name,itemKey:key,text:segment.text}); } catch {}
    }
    if (final) {
      if (sp.cohere || sp.nemotron || sp.audio || sp.evidence) {
        if (Number.isFinite(msg.audio_start_ms)) segment.startMs=msg.audio_start_ms;
        if (Number.isFinite(msg.audio_end_ms)) segment.endMs=msg.audio_end_ms;
      }
      if (sp.cohere) {
        const cohere = sp.cohere;
        if (Number.isFinite(msg.audio_end_ms)) {
          cohere.committed=Math.max(cohere.committed, Math.round(msg.audio_end_ms * BYTES_PER_MS));
        }
        cohere.pending.delete(key);
        if (cohere.pending.size === 0) clearTimeout(sp.cohereTimer);
      }
      this.flush(sp, key);
    }
    this.arm(sp);
  }
  speechHint(sp, key) {
    try { this.onSpeechStart?.(sp.userId, key); } catch {}
    if (!this.onInterruption) return;
    // Native streaming recognizers have their own pause/resume protocol.
    if (sp.nemotron || sp.cohere) {
      try { this.onInterruption(sp.userId, key); } catch {}
      return;
    }
    const now = performance.now();
    // The early detector and the recognizer can report the same onset.
    // Bind both to one object, even if the early hint was already confirmed.
    let event;
    if (sp.evidence) {
      const item = sp.utterances.get(key);
      const early = sp.earlyInterruption;
      const match = item && early && now - early.at < 900;
      event = item?.interruption ?? (match ? early : {userId:sp.userId,streamId:sp.streamId,at:now});
      sp.earlyInterruption = item ? null : event;
      if (item) {
        item.interruption = event;
        if (event.confirmed) return;
      }
    }
    if (sp.interruptHint && sp.interruptHint.key === undefined && key !== undefined) {
      sp.interruptHint.key = key;
      return;
    }
    sp.interruptHint = {key, event, evidence:sp.evidence ? new SpeechEvidence(45) : null, start:now, last:now, samples:0, energy:0, voiced:0, quiet:0};
  }
  flush(sp, key = '__legacy__') {
    const segment = sp.utterances.get(key);
    sp.utterances.delete(key);
    if (sp.interruptHint?.key === key || sp.interruptHint?.key === undefined) sp.interruptHint = null;
    if (!segment) return;
    const cleaned = segment.text.replace(/\s+/g, ' ').trim().slice(0, ASR_MAX_TRANSCRIPT);
    const said = sp.evidence?.reject(cleaned,segment.startMs,segment.endMs) || /^(?:[\[(](?:noise|barking|dog bark(?:ing)?|hundegebell|bellen|geräusch|silence|music)[\])]|[.?!…\s]+)$/iu.test(cleaned) ? '' : cleaned;
    const cohere = sp.cohere;
    const wasAwaited = cohere?.awaitedItem === key;
    // Use sample offsets and active frames, never network or decoder time,
    // to distinguish a short interjection from sustained speech with pauses.
    let parakeet;
    if (sp.evidence) {
      const {startMs:start,endMs:end}=segment;
      const bounded=Number.isFinite(start) && Number.isFinite(end) && start>=0 &&
        end>start && end-start<=1400 && end<=sp.sent/BYTES_PER_MS && !sp.dropped;
      const voiced=bounded ? sp.evidence.voiced(start,end).length*20 : 0;
      parakeet={event:segment.interruption,short:bounded && voiced>0 && voiced<=900 && !sp.utterances.size};
    }
    if (!said && !wasAwaited) {
      if (parakeet?.event) {
        try { this.onDiscarded?.(parakeet); } catch {}
      }
      try { this.onCaption?.({userId:sp.userId,streamId:sp.streamId,itemKey:key,emptyFinal:true}); } catch {}
      return;
    }
    if (key !== '__legacy__') {
      // Some workers reuse an item ID for a corrected final. Only suppress a
      // replay of the same (stream, item, words), without retaining raw speech.
      const recent = sp.completedItems ??= new Set();
      const signature = createHash('sha256').update(JSON.stringify([key,said])).digest('base64');
      if (recent.has(signature)) return;
      recent.add(signature);
      if (recent.size > 256) recent.delete(recent.values().next().value);
    }
    let followingSpeech;
    if (cohere) {
      // The decoder can finish an older region after Silero reports the
      // next speech onset. Keep the two items in their original order.
      for (const [id, next] of sp.utterances) {
        if (!Number.isFinite(segment.endMs) || !Number.isFinite(next.startMs) || next.startMs < segment.endMs) continue;
        const gapMs = next.startMs - segment.endMs;
        if (!followingSpeech || gapMs < followingSpeech.gapMs) followingSpeech = {id, gapMs};
      }
      cohere.awaitedItem = followingSpeech?.id ?? null;
    }
    // A finalized segment carries an immutable per-session external id so the
    // brain ingest is idempotent. Callbacks run in try/catch: the voice path
    // and this side channel are never affected by their consumers.
    const seq = ++sp.seq;
    const finalizedAt = Date.now();
    const times = sp.timeline.interval(segment.startMs, segment.endMs);
    const asrAudioDurationMs = Number.isFinite(segment.startMs) && Number.isFinite(segment.endMs)
      && segment.endMs >= segment.startMs ? segment.endMs - segment.startMs : null;
    const endMono=times?.quality==='arrival_estimate' && sp.clockAnchor ? sp.clockAnchor.mono + (times.endedAt - sp.clockAnchor.wall) : null;
    const elapsed=endMono===null ? null : performance.now()-endMono;
    const audioEndToTranscriptMs=Number.isFinite(elapsed) && elapsed>=0 ? Math.round(elapsed) : null;
    try {
      const result = this.onFinal?.({
        userId:sp.userId, name:sp.name, text:said, at:times?.startedAt ?? finalizedAt,
        startedAt:times?.startedAt ?? null, endedAt:times?.endedAt ?? null, finalizedAt,
        timeQuality:times?.quality ?? 'finalized_only', audioEndToTranscriptMs,
        streamId:sp.streamId, itemKey:key, continuationProfile:sp.continuationProfile,
        ...(key!=='__legacy__' ? {moderationId:`${sp.streamId}:${key}`} : {}),
        ...(parakeet ? {parakeet} : {}),
        ...(cohere ? {asrItemId:key,asrAudioDurationMs,followingSpeech} : {}),
        ...(cohere?.draft || sp.nemotron ? {asrDraftKey:candidateKey(segment.startMs,segment.endMs)} : {}),
        ...(sp.nemotron ? {nativeStream:true} : {}),
        ...(sp.audio && said && this.captureTurnAudio() ? {audioPcm:this.turnAudio(sp,segment.startMs,segment.endMs)} : {}),
        seq, externalId: `asr:${sp.userId}:${sp.streamId}:${seq}`,
      });
      if (result?.integration) return;
    } catch {}
    // The consent-aware Brain ingest above owns voice evidence. Keep only
    // speaker presence in the legacy roster, once per recognition stream.
    if (!said || !this.store || sp.personNoted) return;
    try {
      const scope=this.scopeFor(sp.userId);
      if(!scope || this.store.profileRevoked?.(scope,sp.userId))return;
      this.store.notePerson(scope, {userId:sp.userId,name:sp.name,transcript:null});
      sp.personNoted=true;
    } catch {}
  }
  reportCandidate(sp, key, text) {
    try { this.onCandidate?.({userId:sp.userId, name:sp.name, streamId:sp.streamId, key, text}); } catch {}
  }
  revokeNative(sp) {
    const candidate = sp.nemotron?.candidate;
    if (!candidate) return;
    sp.nemotron.candidate = null;
    this.reportCandidate(sp, candidate.key, '');
  }

  arm(sp) {
    clearTimeout(sp.timer);
    if (sp.dead || sp.releasePreparation) return;
    sp.timer = setTimeout(() => {
      if (sp.dead) return;
      if (Date.now() - (sp.lastAudioAt ?? 0) > this.idleTimeoutMs) {
        if (sp.parakeet && this.speakers.get(sp.userId) === sp) this.detach(sp.userId);
        else this.fail(sp, 'timed out');
      }
      else this.arm(sp);
    }, this.idleTimeoutMs);
    sp.timer.unref?.();
  }
  armCohere(sp, timeoutMs) {
    clearTimeout(sp.cohereTimer);
    sp.cohereTimer = setTimeout(()=>this.workerFailed(sp, 'timed out'),timeoutMs);
    sp.cohereTimer.unref?.();
  }

  workerFailed(sp, reason) {
    if (!sp.cohere || sp.dead || !this.enabled || this.speakers.get(sp.userId) !== sp) {
      this.fail(sp, reason);
      return;
    }
    if (sp.cohere.draft) this.reportCandidate(sp, null, '');
    const { audio, committed, isCurrent } = sp.cohere;
    const retained = isCurrent?.() === false ? [] : audio;
    clearTimeout(sp.cohereTimer);
    this.trackRetiring(sp.child);
    const previous = sp.child;
    sp.child = null;
    try { previous?.kill(); } catch {}
    sp.cohere = null;
    sp.utterances.clear();
    sp.streamId = randomUUID();
    sp.completedItems?.clear();
    sp.timeline = new CaptureTimeline();
    sp.sent = 0;
    if (sp.audio) sp.audio.length = 0;
    sp.dropped = 0;
    sp.ring = retained.flatMap(({data, captureStart, elapsedGap, offset}) => {
      const skip = Math.max(0, committed - offset);
      return skip >= data.length ? [] : [{
        data:data.subarray(skip), captureStart:captureStart === null ? null : captureStart + skip / BYTES_PER_MS, elapsedGap,
      }];
    });
    sp.buffered = sp.ring.reduce((total, entry)=>total+entry.data.length,0);
    this.log(`[ASR] Cohere Nano stopped (${reason}); continuing with Parakeet.`);
    this.start(sp);
    this.pump(sp);
  }

  fail(sp, reason) {
    if (sp.dead) return;
    this.revokeNative(sp);
    if (sp.nemotron) this.trackRetiring(sp.child);
    sp.dead = true;
    clearTimeout(sp.timer);
    clearTimeout(sp.flushTimer);
    clearTimeout(sp.cohereTimer);
    this.stopEarlyVad(sp);
    sp.parakeet?.detach(sp);
    if (sp.cohere) {
      this.trackRetiring(sp.child);
      sp.cohere = null;
    }
    try { sp.child?.kill?.(); } catch {}
    if (!sp.logged) { sp.logged = true; this.log(`[ASR] Transcription for one speaker is off (${reason}); the call continues.`); }
  }
  kill(sp) {
    this.revokeNative(sp);
    if (sp.nemotron) this.trackRetiring(sp.child);
    if (sp.cohere?.draft) this.reportCandidate(sp, null, '');
    clearTimeout(sp.timer);
    clearTimeout(sp.flushTimer);
    clearTimeout(sp.cohereTimer);
    sp.releasePreparation?.();
    sp.releasePreparation = null;
    sp.dead = true;
    this.stopEarlyVad(sp);
    sp.parakeet?.detach(sp);
    if (sp.cohere) {
      this.trackRetiring(sp.child);
      sp.cohere = null;
    }
    try { sp.child?.stdin?.end?.(); } catch {}
    try { sp.child?.kill?.(); } catch {}
    sp.child = null;
  }

  stopEarlyVad(sp) {
    this.trackRetiring(sp.earlyVad?.process);
    sp.earlyVad?.close();
  }

  trackRetiring(worker) {
    if (!worker || worker.exitCode != null || worker.signalCode != null || this.retiring.has(worker)) return;
    this.retiring.add(worker);
    const stopped = () => this.retiring.delete(worker);
    worker.once('exit',stopped);
    worker.once('close',stopped);
  }
}
