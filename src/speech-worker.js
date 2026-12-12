// speech.cpp v0.12.0 worker protocol 4. No transcript logging; all conversation PCM is transient.
import {spawn} from 'node:child_process';
import {createHash,randomUUID} from 'node:crypto';
import {EventEmitter} from 'node:events';
import {PassThrough,Writable} from 'node:stream';
import {mkdtemp,writeFile,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {performance} from 'node:perf_hooks';
import {ensure,UserError} from './store.js';
import {characterOptions} from './haru.js';
import {gpuSampler} from './models/gpu.js';
const FRAME=6400, RATE=24000;
const terminal=new Set(['end','error','cancelled']);
const bad=message=>new UserError(message);
const timeout=(ms,fn)=>{const t=setTimeout(fn,ms);t.unref?.();return t;};
export function speechOptions({card,voice,personality,preview=false}){
  const c=characterOptions(card,card?.language||'en',personality,preview);
  const options={...Object.fromEntries(Object.entries(c).filter(([,v])=>typeof v==='string'&&v.length)),language:card?.language||'en',sample_rate:RATE,guidance_scale:voice?.native?.guidanceScale??1.5};
  ensure(Number.isFinite(options.guidance_scale)&&options.guidance_scale>=1&&options.guidance_scale<=2,'Guidance scale must be 1–2.');
  if(preview)options.speak_first=true;
  return options;
}
export function pcmWav(pcm, rate=RATE){const h=Buffer.alloc(44);h.write('RIFF',0);h.writeUInt32LE(36+pcm.length,4);h.write('WAVEfmt ',8);h.writeUInt32LE(16,16);h.writeUInt16LE(1,20);h.writeUInt16LE(1,22);h.writeUInt32LE(rate,24);h.writeUInt32LE(rate*2,28);h.writeUInt16LE(2,32);h.writeUInt16LE(16,34);h.write('data',36);h.writeUInt32LE(pcm.length,40);return Buffer.concat([h,pcm]);}
const percentile=(xs,p)=>{if(!xs.length)return null;const s=[...xs].sort((a,b)=>a-b);return +s[Math.min(s.length-1,Math.floor(p*(s.length-1)))].toFixed(1);};
export class SpeechWorker {
  constructor({exe,model,device='gpu',spawnImpl=spawn,env=process.env,log=console.log,readyTimeout=600000,label='Model',expected={}}={}){
    this.pending=new Map();this.voices=new Set();this.active=false;this.dead=false;this.info=null;this.log=log;this.tail='';this.label=label;this.kind='speechcpp';
    this.expected={architecture:'haru',task:'dialogue',protocol:4,version:/^0\.12\./,sampleRate:RATE,frameSamples:3200,...expected};
    const childEnv={...env,SPEECH_NO_UPDATE_CHECK:'1'};for(const k of Object.keys(childEnv))if(/(?:token|secret|password|api_key)/i.test(k))delete childEnv[k];
    this.p=spawnImpl(exe,['worker',model,'--device',device],{env:childEnv,stdio:['pipe','pipe','pipe'],windowsHide:true,shell:false});
    this.exited=new Promise(ok=>this.p.once('exit',(code,signal)=>ok({code,signal})));
    this.readyPromise=new Promise((ok,no)=>{this.readyOk=ok;this.readyNo=no;});this.readyPromise.catch(()=>{});
    this.readyTimer=timeout(readyTimeout,()=>this.fail(bad('Model warm-up timed out. Check GPU and driver.')));
    this.p.stdout.setEncoding('utf8');this.p.stdout.on('data',data=>{try{this.consume(data);}catch(e){this.fail(e);}});
    // Worker diagnostics are useful, but avoid logging raw requests, private text or PCM.
    this.p.stderr.on('data',()=>{});
    this.p.on('error',()=>this.fail(bad('Could not launch speech.cpp.')));
    this.p.on('exit',()=>this.fail(bad('speech.cpp stopped. Restart the bot.')));
    this.p.stdin.on('error',()=>this.fail(bad('speech.cpp input pipe closed.')));
    this.p.stdout.on('error',()=>this.fail(bad('speech.cpp output pipe closed.')));
  }
  consume(data){this.tail+=data;let end;while((end=this.tail.indexOf('\n'))!==-1){const line=this.tail.slice(0,end).trim();this.tail=this.tail.slice(end+1);if(line.length>1024*1024)throw bad('Oversized worker message.');if(line)this.message(JSON.parse(line));}if(this.tail.length>1024*1024)throw bad('Oversized worker message.');}
  message(m){
    if(this.dead)return;
    if(m.type==='ready'){
      const x=m.model, e=this.expected;
      ensure(!this.info&&m.protocol===e.protocol&&(e.version instanceof RegExp?e.version.test(m.version):m.version===e.version)&&x?.architecture===e.architecture&&x.task===e.task&&x.sample_rate===e.sampleRate&&x.frame_samples===e.frameSamples&&/^Vulkan/i.test(x.device||''),'Unexpected speech.cpp protocol, model or GPU backend.');
      this.info=x;clearTimeout(this.readyTimer);this.readyOk({ready:true,...x});this.log(`[${this.label}] ready on `+x.device);return;
    }
    if(m.type==='fatal')throw bad('speech.cpp could not load the model ('+safeCode(m.error?.code)+'). Check GPU memory and driver.');
    const r=this.pending.get(m.id);if(!r){if(m.type==='error'&&!m.id){if(process.env.HARU_DEBUG_PROTOCOL)this.log('[proto] error',JSON.stringify(m).slice(0,500));
      // A conversation may end on its own exactly as we hang up. That late
      // hang_up is already satisfied; it must not kill the persistent worker.
      if(!(typeof m.error?.message==='string'&&/hang_up/.test(m.error.message)))throw bad('speech.cpp rejected a protocol message ('+safeCode(m.error?.code)+', '+safeCode(m.error?.option)+').');
      return;}return;}
    if(m.type==='chunk'){r.onChunk?.(m);return;}
    if(m.type==='error'&&r.onError?.(m)===true){this.pending.delete(m.id);clearTimeout(r.timer);return;}
    if(terminal.has(m.type)){this.pending.delete(m.id);clearTimeout(r.timer);if(m.type==='end'||(m.type==='cancelled'&&r.cancelled))r.ok(m);else {const msg=this.label+' request failed ('+safeCode(m.error?.code)+', '+safeCode(m.error?.option)+').';this.log(`[${this.label}] `+msg);r.no(bad(msg));}}
  }
  send(m){ensure(!this.dead&&!this.p.stdin.destroyed,'Model worker is not running.');ensure(this.p.stdin.writableLength<256*1024,'Model worker input is backed up.');if(process.env.HARU_DEBUG_PROTOCOL)this.log('[proto] send',m.type,m.id??'-',m.seq??'-');this.p.stdin.write(JSON.stringify(m)+'\n');}
  request(m,{onChunk,onError,ms=90000}={}){const id=randomUUID();let rec;const promise=new Promise((ok,no)=>{rec={ok,no,onChunk,onError,timer:ms?timeout(ms,()=>this.fail(bad('Model request timed out. Restart the bot.'))):null};});promise.catch(()=>{});this.pending.set(id,rec);try{this.send({...m,id});}catch(e){this.pending.delete(id);clearTimeout(rec.timer);rec.no(e);}return {id,promise,rec};}
  async ready(){await this.readyPromise;ensure(!this.dead,'Model worker stopped.');return {ready:true,...this.info};}
  fail(e){if(this.dead)return;this.dead=true;clearTimeout(this.readyTimer);this.readyNo(e);for(const r of this.pending.values()){clearTimeout(r.timer);r.no(e);}this.pending.clear();try{this.p.kill();}catch{}this.log(`[${this.label}] `+(e instanceof UserError?e.message:'Worker protocol failed.'));}
  close(){this.fail(bad('Model worker closed.'));}
  async unload(){this.close();await Promise.race([this.exited,new Promise(ok=>setTimeout(ok,3000))]);}
  async addVoice(bytes){ensure(Buffer.isBuffer(bytes)&&bytes.length>=44&&bytes.length<=10*1024*1024&&bytes.toString('ascii',0,4)==='RIFF'&&bytes.toString('ascii',8,12)==='WAVE','Invalid prepared reference WAV.');const name='v_'+createHash('sha256').update(bytes).digest('hex').slice(0,32);if(this.voices.has(name))return name;const dir=await mkdtemp(join(tmpdir(),'haru-voice-reference-'));try{const path=join(dir,'reference.wav');await writeFile(path,bytes,{mode:0o600});await this.request({type:'add_voice',name,path}).promise;this.voices.add(name);return name;}finally{await rm(dir,{recursive:true,force:true});}}
  async session(args){
    await this.ready();ensure(!this.active,'Model is busy.');this.active=true;
    try{
      const options=speechOptions(args);const voice=await this.addVoice(args.bytes);
      // Match the live bridge interface; no Python/Ogg roundtrip.
      const bridge=new EventEmitter();bridge.stdout=new PassThrough();bridge.stderr=new PassThrough();bridge.exitCode=null;bridge.signalCode=null;let seq=0,expected=0,inputBytes=0,receivedBytes=0,closed=false,hung=false,first=false,watch,req,renewals=0,startedAt=0;
      bridge.stdout.on('error',()=>{});bridge.stderr.on('error',()=>{});
      const finish=(code)=>{if(closed)return;closed=true;clearTimeout(watch);bridge.exitCode=code;this.active=false;bridge.stdin.destroy();bridge.stdout.end();bridge.stderr.end();bridge.emit('exit',code);};
      const arm=()=>{clearTimeout(watch);watch=timeout(45000,()=>this.fail(bad('Conversation stalled. Restart the bot.')));};
      const onChunk=m=>{if(closed)return;ensure(m.seq===expected++&&typeof m.pcm==='string','Invalid model audio frame sequence.');const pcm=Buffer.from(m.pcm,'base64');ensure(pcm.length===FRAME,'Invalid speech PCM frame.');receivedBytes+=FRAME;bridge.stdout.write(pcm);if(!first){first=true;bridge.stderr.write('HARU_LIVE_READY\n');}arm();};
      const begin=()=>{
        expected=0;seq=0;inputBytes=0;receivedBytes=0;startedAt=Date.now();
        req=this.request({type:'dialogue',...options,voice,max_seconds:3600},{ms:0,onChunk,onError:m=>{
          // speech.cpp caps a conversation at max_seconds (3600). Renew it under the caller.
          if(!closed&&m.error?.code==='out_of_range'&&m.error?.option==='max_seconds'){renewals++;this.log(`[${this.label}] Renewing conversation after the 3600 s model limit.`);queueMicrotask(begin);return true;}
          return false;
        }});
      };
      bridge.stdin=new Writable({write:(chunk,_enc,cb)=>{try{ensure(!closed&&chunk.length%2===0,'Model input closed.');const ahead=inputBytes-Math.max(0,receivedBytes-FRAME);if(ahead+chunk.length>RATE*2*6){this.inputDrops=(this.inputDrops??0)+1;cb();return;}inputBytes+=chunk.length;this.send({type:'chunk',id:req.id,seq:seq++,pcm:chunk.toString('base64')});cb();}catch(e){this.log(`[${this.label}] `+(e instanceof UserError?e.message:'PCM input error.'));cb(e);bridge.kill();}}});
      bridge.stdin.on('error',()=>{});bridge.kill=()=>{if(closed)return;req.rec.cancelled=true;try{this.send({type:'cancel',id:req.id});arm();}catch(e){this.fail(e);}};
      bridge.hangUp=()=>{if(!closed&&!hung){hung=true;try{this.send({type:'hang_up',id:req.id});}catch{}}};
      begin();arm();
      bridge.finished=req.promise.then(()=>finish(0),e=>{bridge.stderr.write('HARU_LIVE_ERROR '+safeCode(e?.name)+'\n');finish(1);throw e;});bridge.finished.catch(()=>{});
      return {bridge};
    }catch(e){this.active=false;throw e;}
  }
  async preview({character,personality,voice,reference,seconds=12}){
    ensure(Number.isInteger(seconds)&&seconds>=4&&seconds<=20,'Preview duration must be 4–20 seconds.');const {bridge}=await this.session({card:character,voice,bytes:reference,personality,preview:true});
    const chunks=[];let total=0,sent=0;const frames=Math.ceil(seconds*RATE*2/FRAME);let failed;
    // Feed the next silent frame only after each preceding inference result.
    bridge.stdout.on('data',pcm=>{if(failed)return;try{chunks.push(pcm);total+=pcm.length;ensure(total<=(frames+2)*FRAME,'Oversized preview.');if(sent<frames){sent++;bridge.stdin.write(Buffer.alloc(FRAME));}else if(sent===frames){sent++;bridge.hangUp();}}catch(e){failed=e;bridge.kill();}});
    try{await bridge.finished;if(failed)throw failed;ensure(sent===frames+1,'Preview ended early.');const pcm=Buffer.concat(chunks,total);let sum=0;for(let i=0;i<pcm.length;i+=2){const n=pcm.readInt16LE(i)/32768;sum+=n*n;}ensure(pcm.length>=RATE*2&&Math.sqrt(sum/(pcm.length/2))>.003,'The model did not speak audibly. Try another character or preview again.');return {wav:pcmWav(pcm),played:false};}finally{bridge.kill();}
  }
  async benchmark({bytes,card,personality,voice,frames=60}={}){
    ensure(Buffer.isBuffer(bytes)&&bytes.length>=44,'A reference recording is required for benchmarking.');
    ensure(!this.active,'A live conversation is active.');
    const sampler=gpuSampler(750);const info=await this.ready();
    const t0=performance.now();sampler.start();
    const {bridge}=await this.session({card,voice,bytes,personality,preview:true});
    const arrivals=[];let sent=0,failed;
    const done=new Promise((ok,no)=>{
      const t=setTimeout(()=>{failed=new Error('Benchmark timed out.');bridge.kill();no(failed);},120000);t.unref?.();
      bridge.stdout.on('data',pcm=>{if(failed)return;try{arrivals.push(performance.now());if(sent<frames){sent++;bridge.stdin.write(Buffer.alloc(FRAME));}else{bridge.hangUp();}}
        catch(e){failed=e;bridge.kill();no(e);}});
      bridge.finished.then(()=>{clearTimeout(t);ok();},e=>{clearTimeout(t);no(e);});
    });
    bridge.stdin.write(Buffer.alloc(FRAME));sent=1;
    const start=performance.now();
    try{await done;}finally{await sampler.stop();}
    const end=performance.now(), intervals=arrivals.slice(1).map((x,i)=>x-arrivals[i]);
    const audioSec=arrivals.length*FRAME/2/RATE, wallSec=(end-start)/1000;
    return {backend:'speechcpp',weight:info.weight_type,device:info.device,frames:arrivals.length,audioSec:+audioSec.toFixed(2),wallSec:+wallSec.toFixed(2),rtf:+(wallSec/audioSec).toFixed(3),firstAudioMs:Math.round((arrivals[0]??end)-start),frameMs:{p50:percentile(intervals,.5),p95:percentile(intervals,.95),p99:percentile(intervals,.99)},throughputFps:+(arrivals.length/wallSec).toFixed(2),gpuPeak:samplesPeak(sampler.samples),gpuSamples:sampler.samples.length};
  }
}
function samplesPeak(s){if(!s.length)return null;return {usedMax:Math.max(...s.map(x=>x.used)),utilMax:Math.max(...s.map(x=>x.util)),total:s[0].total};}
function safeCode(x){return typeof x==='string'&&/^[a-zA-Z_]{1,40}$/.test(x)?x:'unknown';}