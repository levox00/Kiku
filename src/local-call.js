import { spawn } from 'node:child_process';
import { resolve } from 'node:path';
import { performance } from 'node:perf_hooks';
import { ensure, UserError } from './store.js';
import { safeChildEnv } from './safe-child-env.js';
import { FRAME_BYTES, PcmQueue, trackParticipation } from './live-audio.js';

// Reserved profile keys with leading zeroes can never be real Discord snowflakes.
export const LOCAL_SERVER='00000000000000000';
export const LOCAL_SPEAKER='00000000000000001';
const snowflake=/^[1-9]\d{16,19}$/;

// Only the saved desktop identity may choose this scope. The transport stays
// on LOCAL_SERVER so Discord commands and voice events cannot enter the call.
export function localIdentity({targetUserId,guildId}={}) {
  const owner=typeof targetUserId==='string' && snowflake.test(targetUserId)?targetUserId:LOCAL_SPEAKER;
  const brainGuildId=owner!==LOCAL_SPEAKER && typeof guildId==='string' && snowflake.test(guildId)?guildId:LOCAL_SERVER;
  return {owner,brainGuildId};
}
const failed='Local audio stopped. Check microphone access, the selected input and Windows playback device.';

// The audio worker uses pipes only. Each packet is a ready byte, a microphone
// block (20 ms of 24 kHz mono s16le), or a request from the playback clock.
export function audioPipe({device,output='default',signal,onMic,onPull,onFailure,spawnImpl=spawn}) {
  const child=spawnImpl(resolve('control/target/debug/kiku-studio.exe'),['--local-audio',device,...(output==='default'?[]:[output])],
    {windowsHide:true,stdio:['pipe','pipe','ignore'],env:safeChildEnv()});
  return new Promise((accept,reject)=>{
    let pending=Buffer.alloc(0), ready=false, closed=false, lastInput=Date.now(), lastPull=lastInput;
    const watchdog=setInterval(()=>{
      if(Date.now()-Math.min(lastInput,lastPull)>6000) fail();
    },1000);
    function close(){
      if(closed)return;
      closed=true;
      clearInterval(watchdog);
      signal.removeEventListener('abort',cancel);
      child.stdin.destroy();
      child.kill();
    }
    function cancel(){
      close();
      reject(new UserError('Local call cancelled.'));
    }
    function fail(){
      if(closed)return;
      close();
      if(ready)onFailure(failed);
      else reject(new UserError(failed));
    }
    child.once('error',fail);
    child.once('exit',fail);
    child.stdin.on('error',fail);
    child.stdout.on('error',fail);
    child.stdout.on('data',bytes=>{
      if(closed)return;
      const data=pending.length ? Buffer.concat([pending,bytes]) : bytes;
      let offset=0;
      try{
        while(offset<data.length && !closed){
          const tag=data[offset];
          if(tag===0 && !ready){
            ready=true;
            accept({close});
          }else if(!ready)return fail();
          else if(tag===1){
            if(data.length-offset<FRAME_BYTES+1)break;
            lastInput=Date.now();
            onMic(data.subarray(offset+1,offset+1+FRAME_BYTES));
            offset+=FRAME_BYTES;
          }else if(tag===2){
            lastPull=Date.now();
            if(child.stdin.writableLength>FRAME_BYTES*12)return fail();
            child.stdin.write(onPull());
          }else return fail();
          offset++;
        }
        pending=data.subarray(offset);
      }catch{fail();}
    });
    signal.addEventListener('abort',cancel,{once:true});
    if(signal.aborted)cancel();
    else child.stdin.write('KIKU');
  });
}

export async function startLocal(live,{device,output='default',pid,identity,open=audioPipe,report=()=>{},exists=processExists}) {
  ensure(typeof output==='string' && output.length<=512 &&
    (output==='default'||/^wasapi:[^\p{Cc}]+$/iu.test(output)),'Choose an available playback device.');
  ensure(typeof device==='string' && device.length<=512 &&
    (device==='default'||/^wasapi:[^\p{Cc}]+$/iu.test(device)),'Choose an available microphone.');
  ensure(Number.isSafeInteger(pid) && pid>0 && pid<=2147483647 && exists(pid),'Open Studio to start the microphone.');
  ensure(!live.busy && !live.closing && !live.previewBusy() && !live.unloadBusy(),'Finish the current call or model operation first.');
  // Pin the owner at call start, even if Settings changes during recognition.
  const {owner,brainGuildId}=localIdentity(identity);
  const scope=brainGuildId+':'+owner;
  const s=live.lease.begin(LOCAL_SERVER,owner,'local');
  Object.assign(s,{local:true,brainGuildId,studioPid:pid,pipeline:'cascade',setupPending:true,setupAbort:new AbortController(),
    lastActivity:Date.now(),state:'Preparing voice models',level:0});
  const signal=s.setupAbort.signal;
  const current=()=>!s.closed && live.lease.current===s && !signal.aborted;
  const fail=reason=>{if(current()){report(reason);void live.stop(s,reason);}};
  s.metrics=setInterval(()=>{if(!exists(pid))fail('Studio closed.');},500);
  try{
    const store=live.studio.store;
    store.bootstrap(scope);
    // Keep an existing Discord display name across offline microphone calls.
    const name=(owner!==LOCAL_SPEAKER && store.callProfiles?.(scope).find(p=>p.userId===owner)?.name)||'You';
    const mic={name,input:new PcmQueue()};
    s.mics.set(s.owner,mic);
    ensure(live.asr.resume()!==false && live.asr.enabled,'Wait for speech recognition to finish unloading.');
    live.asr.prewarmCohere?.(s.owner,signal);
    await live.ensureCascadeModels({name,signal});
    ensure(current() && exists(pid),'Local call cancelled.');
    s.output=new PcmQueue({maxFrames:40,prebuffer:2});
    s.state='Opening microphone';
    s.audioPipe=await open({device,output,signal,onFailure:fail,
      onMic:pcm=>{
        if(!current()||s.setupPending||s.modelPaused)return;
        const capture={utcMs:Date.now(),monotonicMs:performance.now()};
        trackParticipation(mic,pcm,capture.monotonicMs);
        if(mic.lastVoiceMs===capture.monotonicMs)s.lastActivity=s.lastAudible=capture.utcMs;
        let peak=0;
        for(let i=0;i<pcm.length;i+=2)peak=Math.max(peak,Math.abs(pcm.readInt16LE(i)));
        s.level=Math.max(s.level*.93,peak/32768);
        live.asr.tap(s.owner,pcm,name,capture);
        if(live.asr.speakers.get(s.owner)?.dead)fail('Speech recognition stopped. Check the selected model in Models.');
      },
      onPull:()=>{
        const frame=s.output.takeFrame();
        s.outputLevel=Math.max((s.outputLevel??0)*.95,Math.min(1,(frame.rms??0)*3));
        if(frame.rms>0) s.lastOutput=Date.now();
        live.cascade.avatar?.sample(frame.rms??0);
        return frame.frame;
      }});
    ensure(current(),'Local call cancelled.');
    live.cascade.beginSession({sessionId:'local:'+s.startedAt,guildId:s.guildId,ownerId:s.owner,
      group:false,participants:[{id:s.owner,name}]});
    live.activateMicProfile(s,s.owner,mic);
    s.startedAt=s.lastActivity=Date.now();
    s.state='Listening';
    s.brainVoiceStarted=true;
    live.notifyBrain?.({voiceBusy:true,callEnded:false,rememberRequested:false});
    return s;
  }catch(error){
    const cancelled=s.closed;
    await live.stop(s,'Local call ended during setup.');
    if(!cancelled)throw error;
  }finally{
    s.setupPending=false;
    s.setupAbort=null;
    if(s.closed)live.lease.release(s);
  }
}

function processExists(pid){
  try{process.kill(pid,0);return true;}catch{return false;}
}
