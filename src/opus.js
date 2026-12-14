import { createRequire } from 'node:module';
import OpusScript from 'opusscript';
import createOpusModule from 'opusscript/build/opusscript_native_wasm.js';
const require = createRequire(import.meta.url);
let Native = null;
try { const mod = require('@discordjs/opus'); Native = mod.OpusEncoder ?? null; } catch { Native = null; }
export const opusBackend = Native ? 'native' : 'opusscript';
// The opusscript 0.1.1 handler represents each PCM byte as a uint16.
// Allocate its views at byte offsets, with independent storage per codec.
// The default wrapper indexes a uint16 heap using byte offsets, which can
// corrupt another active encoder/decoder on the shared heap.
export class WasmOpus {
  static Application = { VOIP: 2048 };
  constructor(rate=48000, channels=2) {
    if(rate!==48000 || channels!==2)throw new Error('Expected Discord stereo at 48 kHz.');
    const wasm=this.wasm=createOpusModule();
    this.handler=new wasm.OpusScriptHandler(rate,channels,WasmOpus.Application.VOIP);
    this.channels=channels;
    this.capacity=5760*channels*2; // up to 120 ms of decoded stereo
    this.pcm=wasm._malloc(2*this.capacity);
    this.packet=wasm._malloc(OpusScript.MAX_PACKET_SIZE);
    if(!this.pcm || !this.packet){this.delete();throw new Error('Could not allocate Opus buffers.');}
  }
  encode(bytes,frameSize=960) {
    if(frameSize!==960 || bytes.length!==frameSize*this.channels*2)throw new Error('Expected 20 ms of PCM.');
    new Uint16Array(this.wasm.HEAPU8.buffer,this.pcm,bytes.length).set(bytes);
    const length=this.handler._encode(this.pcm,bytes.length,this.packet,frameSize);
    if(length<0 || length>OpusScript.MAX_PACKET_SIZE)throw new Error('Opus encoding failed.');
    return Buffer.from(this.wasm.HEAPU8.subarray(this.packet,this.packet+length));
  }
  decode(packet) {
    if(!packet.length || packet.length>OpusScript.MAX_PACKET_SIZE)throw new Error('Invalid Opus packet.');
    this.wasm.HEAPU8.set(packet,this.packet);
    const length=this.handler._decode(this.packet,packet.length,this.pcm)*this.channels*2;
    if(length<0 || length>this.capacity)throw new Error('Opus decoding failed.');
    return Buffer.from(new Uint16Array(this.wasm.HEAPU8.buffer,this.pcm,length));
  }
  setBitrate(rate) {
    if(this.handler._encoder_ctl(4002,rate)<0)throw new Error('Invalid Opus bitrate.');
  }
  delete() {
    if(!this.wasm)return;
    this.wasm.OpusScriptHandler.destroy_handler(this.handler);
    this.wasm._free(this.pcm);
    this.wasm._free(this.packet);
    this.wasm=null;
    this.handler=null;
  }
}

// Common surface for native OpusEncoder and OpusScript. Native encode() has no
// frameSize argument; callers always pass 960 samples (20 ms at 48 kHz).
export class Opus {
  static Application = { VOIP: 2048 };
  constructor(rate = 48000, channels = 2) {
    this.native = !!Native;
    this.inner = Native ? new Native(rate, channels) : new WasmOpus(rate, channels);
  }
  encode(pcm, frameSize) { return this.native ? this.inner.encode(pcm) : this.inner.encode(pcm, frameSize); }
  decode(packet) { return this.inner.decode(packet); }
  setBitrate(n) { return this.inner.setBitrate?.(n); }
  delete() { try { this.inner.delete?.(); } catch {} }
}