// In-memory PCM conversion and jitter queues. Discord: 48k stereo; Haru: 24k mono.
export const FRAME_BYTES=960; // 20ms * 24000 samples/s * 2 bytes
export const SILENCE=Buffer.alloc(FRAME_BYTES);
export function downsample(pcm){
  if(!Buffer.isBuffer(pcm)||pcm.length%8)throw new Error('Invalid stereo PCM.');
  const out=Buffer.allocUnsafe(pcm.length/4);
  for(let i=0,j=0;i<pcm.length;i+=8,j+=2){
    out.writeInt16LE(Math.round((pcm.readInt16LE(i)+pcm.readInt16LE(i+2)+pcm.readInt16LE(i+4)+pcm.readInt16LE(i+6))/4),j);
  }
  return out;
}
export function upsample(pcm){
  if(!Buffer.isBuffer(pcm)||pcm.length%2)throw new Error('Invalid mono PCM.');
  const out=Buffer.allocUnsafe(pcm.length*4);
  // Linear interpolation between adjacent samples (repeat last sample at frame boundary).
  for(let i=0,j=0;i<pcm.length;i+=2,j+=8){
    const a=pcm.readInt16LE(i),b=i+2<pcm.length?pcm.readInt16LE(i+2):a,m=Math.round((a+b)/2);
    out.writeInt16LE(a,j);out.writeInt16LE(a,j+2);out.writeInt16LE(m,j+4);out.writeInt16LE(m,j+6);
  }
  return out;
}
const rms=frame=>{let sum=0;for(let i=0;i<frame.length;i+=2){const n=frame.readInt16LE(i)/32768;sum+=n*n;}return Math.sqrt(sum/(frame.length/2));};
// Adaptive jitter buffer. An underrun is an episode, not every silent pull: after a
// real gap the buffer re-primes instead of emitting chopped partial frames.
export class PcmQueue {
  constructor({maxFrames=40,prebuffer=1,adaptive=false}={}){
    if(!Number.isInteger(maxFrames)||!Number.isInteger(prebuffer)||prebuffer<1||maxFrames<prebuffer)throw new Error('Invalid queue size.');
    this.max=maxFrames*FRAME_BYTES;this.base=prebuffer*FRAME_BYTES;this.prebuffer=this.base;this.adaptive=adaptive;
    this.buffer=Buffer.alloc(0);this.markers=[];this.started=false;this.dropped=0;this.underruns=0;this.pulls=0;this.played=0;this.silent=0;this.loud=0;this.lastRms=0;
  }
  push(bytes,{onPlay}={}){if(!Buffer.isBuffer(bytes))throw new Error('Expected bytes.');if(bytes.length&&typeof onPlay==='function')this.markers.push({offset:this.buffer.length,onPlay});this.buffer=Buffer.concat([this.buffer,bytes]);if(this.buffer.length>this.max){const drop=Math.ceil((this.buffer.length-this.max)/FRAME_BYTES)*FRAME_BYTES;this.buffer=this.buffer.subarray(drop);this.markers=this.markers.filter(m=>m.offset>=drop).map(m=>({...m,offset:m.offset-drop}));this.dropped+=drop/FRAME_BYTES;}}
  takeFrame(){
    this.pulls++;
    if(!this.started){if(this.buffer.length<this.prebuffer)return {frame:SILENCE,kind:'prefill'};this.started=true;}
    if(this.buffer.length<FRAME_BYTES){
      this.underruns++;
      // Keep the episode single-counted, then re-prime to the adaptive target.
      if(this.adaptive)this.prebuffer=Math.min(this.max,30*FRAME_BYTES,this.prebuffer+3*FRAME_BYTES);
      this.started=false;
      return {frame:SILENCE,kind:'underrun'};
    }
    const frame=this.buffer.subarray(0,FRAME_BYTES);this.buffer=this.buffer.subarray(FRAME_BYTES);
    const ready=this.markers.filter(m=>m.offset<FRAME_BYTES);this.markers=this.markers.filter(m=>m.offset>=FRAME_BYTES).map(m=>({...m,offset:m.offset-FRAME_BYTES}));for(const m of ready)try{m.onPlay();}catch{}
    this.played++;const level=rms(frame);this.lastRms=level;
    if(level<0.0015)this.silent++;else this.loud++;
    return {frame,kind:'audio',rms:level};
  }
  take(){return this.takeFrame().frame;}
  clear(){this.buffer=Buffer.alloc(0);this.markers=[];this.started=false;this.prebuffer=this.base;}
  stats(){return {bufferMs:Math.round(this.buffer.length/48),targetMs:Math.round(this.prebuffer/48),maxMs:Math.round(this.max/48),underruns:this.underruns,dropped:this.dropped,pulls:this.pulls,played:this.played,silentFrames:this.silent,loudFrames:this.loud,rms:+this.lastRms.toFixed(4)};}
}

// Mix only opted-in microphone frames. Silence does not attenuate a single speaker.
// Averaging overlapping non-silent frames avoids clipping without per-speaker AGC.
export function mixFrames(frames){
  const active=frames.filter(frame=>{if(!Buffer.isBuffer(frame)||frame.length!==FRAME_BYTES)throw new Error('Invalid microphone frame.');return !frame.equals(SILENCE);});
  if(!active.length)return SILENCE;if(active.length===1)return active[0];
  const out=Buffer.allocUnsafe(FRAME_BYTES);
  for(let i=0;i<FRAME_BYTES;i+=2){let sum=0;for(const f of active)sum+=f.readInt16LE(i);out.writeInt16LE(Math.round(sum/active.length),i);}
  return out;
}
