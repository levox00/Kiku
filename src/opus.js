import { createRequire } from 'node:module';
import OpusScript from 'opusscript';
const require = createRequire(import.meta.url);
let Native = null;
try { const mod = require('@discordjs/opus'); Native = mod.OpusEncoder ?? null; } catch { Native = null; }
export const opusBackend = Native ? 'native' : 'opusscript';
// Common surface for native OpusEncoder and OpusScript. Native encode() has no
// frameSize argument; callers always pass 960 samples (20 ms at 48 kHz).
export class Opus {
  static Application = { VOIP: 2048 };
  constructor(rate = 48000, channels = 2) {
    this.native = !!Native;
    this.inner = Native ? new Native(rate, channels) : new OpusScript(rate, channels, OpusScript.Application.VOIP);
  }
  encode(pcm, frameSize) { return this.native ? this.inner.encode(pcm) : this.inner.encode(pcm, frameSize); }
  decode(packet) { return this.inner.decode(packet); }
  setBitrate(n) { return this.inner.setBitrate?.(n); }
  delete() { try { this.inner.delete?.(); } catch {} }
}