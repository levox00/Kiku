import {test} from 'node:test';
import assert from 'node:assert/strict';
import {EventEmitter} from 'node:events';
import {PassThrough} from 'node:stream';
import {setImmediate as tick} from 'node:timers/promises';
import {AsrHub} from '../src/asr.js';
import {Cascade} from '../src/cascade.js';
import {LiveCalls} from '../src/live.js';
import {PcmQueue,FRAME_BYTES,SILENCE} from '../src/live-audio.js';

// Controlled recognizer events, real ASR hub, call routing, Cascade and PCM queue.
// Keep the original request or its final TTS frame open across a second voice.
async function fixture(t,{group=false,waiting=false,tail=false,question=false}={}){
  const gate=Promise.withResolvers(),prompts=[],memory=[],listeners=group?['20','21']:['20'];
  const state={allowed:true,voice:'one'};
  const answer=question?'Hast du Zeit?':'Hier ist die Erklärung.';
  const hub=new AsrHub({enabled:()=>true,exe:'speech.exe',chunkMs:20,
    spawnImpl:()=>{
      const child=Object.assign(new EventEmitter(),{stdin:new PassThrough(),stdout:new PassThrough(),stderr:new PassThrough()});
      child.stdin.resume();
      child.kill=()=>child.emit('exit',0);
      return child;
    },
    onInterruption:(id,key,event)=>cascade.onSpeechStart(id,event),
    onDiscarded:event=>cascade.onDiscarded(event),
    onFinal:seg=>live.onTranscript(seg),
  });
  const cascade=new Cascade({audience:()=>listeners,scopeFor:id=>'room:'+id,draftIdentity:()=>state.voice,
    brain:{ingest:async r=>memory.push(r.text)},dialog:{apiRoute:()=>({model:'demo'}),fetchImpl:async(_url,{signal})=>{
      prompts.push(signal);
      if(waiting && prompts.length===1)await gate.promise;
      return Response.json({choices:[{message:{content:prompts.length===1?answer:'Neu.'}}]});
    }},
    tts:{sampleRate:24000,async *synthesize(text){
      if(text===answer){
        yield Buffer.alloc(2*FRAME_BYTES,1);
        if(!tail){await gate.promise;yield Buffer.alloc(FRAME_BYTES,2);}
      }else yield Buffer.alloc(FRAME_BYTES,3);
    }},
    play:(pcm,meta)=>live.playCascade(pcm,meta),finishPlayback:()=>live.finishCascadeOutput(),
    pausePlayback:opts=>live.pauseCascadeOutput(opts),onBargeIn:()=>live.clearCascadeOutput(),
  });
  const live=new LiveCalls({client:new EventEmitter(),asr:hub,cascade,canListen:()=>state.allowed});
  const session=live.lease.begin('room','20','channel',group);
  const output=session.output=new PcmQueue({maxFrames:8});
  session.pipeline='cascade';
  for(const id of listeners){session.mics.set(id,{});hub.tap(id,Buffer.alloc(960));}
  t.after(async()=>{cascade.close();gate.resolve();hub.close();await cascade.drain();});
  cascade.beginSession({sessionId:group?'discord:room':'local:room',ownerId:'20',group});
  let counter=0;
  function onset(id='20',ms=320,{early=false}={}){
    const sp=hub.speakers.get(id),item_id=String(++counter),audio_start_ms=sp.sent/48;
    const emit=(type,more)=>hub.message(sp,JSON.stringify({type,item_id,audio_start_ms,...more}));
    if(early)hub.speechHint(sp);
    else emit('speech_started');
    for(let i=0;i<ms;i+=20){
      if(early&&i===220)emit('speech_started');
      hub.tap(id,Buffer.alloc(960,1));
    }
    const audio_end_ms=sp.sent/48;
    emit('speech_stopped',{audio_end_ms});
    return (text,more)=>emit('transcription.completed',{audio_end_ms,text,...more});
  }
  onset()('Erzähl mir mehr.');
  await tick();
  assert.equal(prompts.length,1);
  if(!waiting)assert.equal(output.take()[0],1);
  if(tail)assert.equal(cascade.active,null);
  return {hub,cascade,session,state,live,gate,prompts,memory,output,onset,listeners,signal:cascade.active?.controller.signal??prompts[0]};
}

for(const text of ['Ach so.','Ah, okay.','Verstehe!','Oh okay.','I see.','Mhm.','Ha ha!','[noise]','']){
  test('Parakeet continues the exact next frame after '+JSON.stringify(text),async t=>{
    const f=await fixture(t);
    const finish=f.onset();
    assert.equal(f.output.takeFrame().kind,'paused');
    finish(text);
    assert.equal(f.signal.aborted,false);
    assert.equal(f.output.take()[0],1);
    f.gate.resolve();await f.cascade.drain();
    assert.equal(f.output.take()[0],2);
    assert.equal(f.prompts.length,1);
    assert.equal(f.cascade.history.length,2);
    if(!text || ['[noise]','Ha ha!'].includes(text))assert.equal(f.memory.length,1);
    else assert.deepEqual(f.memory,['Erzähl mir mehr.',text]);
  });
}
test('real answers, corrections, questions and stop commands take the floor',async t=>{
  for(const text of ['Ja.','Nein.','Okay.','Ach so?','Oh okay, but wait.','Verstehe, aber nein.','I see a train.','Kiku, stopp!']){
    const f=await fixture(t);
    f.onset()(text);
    assert.ok(f.signal.aborted,text);
    f.gate.resolve();await f.cascade.drain();
    assert.equal(f.prompts.length,text.includes('stopp')?1:2,text);
  }
  const f=await fixture(t,{question:true});
  f.onset()('Verstehe.');
  assert.ok(f.signal.aborted);
});
test('noise while the provider is thinking does not lose the request, real speech still cancels it',async t=>{
  for(const text of ['[Dog barking]','Ha ha!','Nein, Moment.']){
    const f=await fixture(t,{waiting:true});
    const finish=f.onset();
    assert.equal(f.signal.aborted,false);
    finish(text);
    assert.equal(f.signal.aborted,text.startsWith('Nein'));
    f.gate.resolve();await f.cascade.drain();
    assert.equal(f.output.take()[0],text.startsWith('Nein')?3:1);
  }
});
test('short finals without onset confirmation, buffered tails and duplicate early VAD preserve speech',async t=>{
  for(const [tail,duration,early] of [[false,140,false],[true,360,false],[false,480,true]]){
    const f=await fixture(t,{tail});
    f.onset('20',duration,{early})('Ach so.');
    assert.equal(f.output.take()[0],1);
    assert.equal(f.prompts.length,1);
  }
});
test('a short response from a second group member can resume, a new question cannot',async t=>{
  for(const text of ['I see.','Haha!','Und was kostet das?']){
    const f=await fixture(t,{group:true});
    f.onset('21')(text);
    assert.equal(f.signal.aborted,text.includes('?'));
    assert.equal(f.output.take()[0],text.includes('?')?0:1);
  }
});
test('a late empty final from another item cannot release paused audio',async t=>{
  const f=await fixture(t);
  const old=f.onset('20',100),finish=f.onset();
  old('');
  assert.deepEqual(f.output.take(),SILENCE);
  finish('Ach so.');
  assert.equal(f.output.take()[0],1);
});
test('changed identity, audience, permissions, microphone or queue cannot resume a paused frame',async t=>{
  for(const change of [f=>f.state.allowed=false,f=>f.state.voice='two',f=>f.listeners.push('21'),
    f=>f.session.mics.set('20',{}),f=>f.output.clear(),f=>f.cascade.cancelAll()]){
    const f=await fixture(t);
    const finish=f.onset();
    change(f);finish('[noise]');
    assert.equal(f.signal.aborted,true);
    assert.deepEqual(f.output.take(),SILENCE);
  }
});

test('uncertain timing, sustained speech and another onset never release the old queue',async t=>{
  for(const reason of ['long','clock','missing','next','overlap']){
    const f=await fixture(t,{group:true});
    const finish=f.onset('20',reason==='long'?1060:320);
    if(reason==='next')f.onset('20',100); // next region on the same mic
    if(reason==='overlap')f.onset('21',260); // confirmed second speaker
    finish('Verstehe.',reason==='clock'?{audio_end_ms:90000}:reason==='missing'?{audio_start_ms:-1}:{});
    assert.equal(f.signal.aborted,true,reason);
    assert.deepEqual(f.output.take(),SILENCE);
  }
});
test('a direct group stop clears the queue without another model request',async t=>{
  for(const text of ['Stopp!','Kiku, stop.']){
    const f=await fixture(t,{group:true});
    f.onset('21')(text);
    f.gate.resolve();await f.cascade.drain();
    assert.equal(f.signal.aborted,true);
    assert.equal(f.prompts.length,1);
    assert.equal(f.output.buffer.length,0);
  }
});
test('missing Parakeet final expires even with a fully buffered reply',async t=>{
  t.mock.timers.enable({apis:['setTimeout']});
  const f=await fixture(t,{tail:true});
  const finish=f.onset();
  assert.equal(f.output.takeFrame().kind,'paused');
  t.mock.timers.tick(1600);
  assert.equal(f.output.buffer.length,0);
  finish('[noise]');
  assert.equal(f.cascade.listeningPause,null);
  assert.equal(f.output.buffer.length,0);
});

test('unconfirmed noise on another microphone cannot cancel a matching hold',async t=>{
  const f=await fixture(t,{group:true});
  const first=f.onset('20');
  const noise=f.onset('21',100);
  noise('[noise]');
  assert.equal(f.output.takeFrame().kind,'paused');
  first('Ah, okay.');
  assert.equal(f.output.take()[0],1);
  assert.equal(f.signal.aborted,false);
});
