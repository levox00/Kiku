import {test} from 'node:test';
import assert from 'node:assert/strict';
import {EventEmitter} from 'node:events';
import {Cascade} from '../src/cascade.js';
import {LiveCalls} from '../src/live.js';
import {PcmQueue,FRAME_BYTES,SILENCE} from '../src/live-audio.js';

const nextTick = () => new Promise(resolve => setImmediate(resolve));
const segment = (text,seq=2) => ({
  userId:'caller',name:'Alex',streamId:'mic',nativeStream:true,
  seq,asrDraftKey:'2500:2900',text,
});

// Real Cascade -> LiveCalls -> bounded Discord output queue. Dialogue and
// synthesis are deterministic, with a controllable gap in the PCM stream.
async function fixture(t,{reply='The first one was great.',group=false,native=true,language='en',play=true}={}) {
  const gate = Promise.withResolvers();
  const state = {listeners:['caller'],scope:'room:caller',canListen:true,identity:'voice',queries:[],ingest:[],prompts:[]};
  const asr = {enabled:true,speakers:new Map([['caller',{streamId:'mic'}]])};
  const cascade = new Cascade({
    audience:()=>state.listeners,scopeFor:()=>state.scope,language:()=>language,
    draftIdentity:()=>state.identity,draftDialog:()=>true,
    brain:{
      async retrieve({query}) { state.queries.push(query);return []; },
      async ingest({text}) { state.ingest.push(text); },
    },
    dialog:{fetchImpl:async(_url,{body})=>{
      state.prompts.push(JSON.parse(body).messages);
      return Response.json({choices:[{message:{content:state.prompts.length===1 ? reply : 'New answer.'}}]});
    }},
    tts:{sampleRate:24000,async *synthesize(text){
      if(text===reply) {
        yield Buffer.alloc(2*FRAME_BYTES,1);
        await gate.promise;
        yield Buffer.alloc(FRAME_BYTES,2);
      } else yield Buffer.alloc(FRAME_BYTES,3);
    }},
    play:(pcm,meta)=>live.playCascade(pcm,meta),
    finishPlayback:()=>live.finishCascadeOutput(),
    pausePlayback:()=>live.pauseCascadeOutput(),
    onBargeIn:()=>live.clearCascadeOutput(),
  });
  const live = new LiveCalls({client:new EventEmitter(),asr,cascade,canListen:()=>state.canListen});
  const session = live.lease.begin('room','caller','channel',group);
  const output = session.output = new PcmQueue({maxFrames:3});
  session.pipeline='cascade';
  session.mics.set('caller',{});
  cascade.beginSession({sessionId:'call',ownerId:'caller',group});
  t.after(async()=>{cascade.close();gate.resolve();await cascade.drain();});
  live.onTranscript({...segment('What did you think?',1),nativeStream:native});
  await nextTick();
  assert.equal(output.buffer.length,2*FRAME_BYTES);
  if(play)assert.equal(output.take()[0],1);
  const signal=cascade.active.controller.signal;
  cascade.onSpeechStart('caller');
  return {state,live,cascade,session,signal,output,gate};
}

test('English and German listener sounds resume at the next frame and preserve the original reply', async t=>{
  for (const [language,text] of [['en','Uh-huh.'],['de','Mhm.'],['auto','Mm hmm']]) {
    const {state,live,cascade,output,gate,signal}=await fixture(t,{language});
    assert.deepEqual(output.take(),SILENCE);
    cascade.onCandidate({userId:'caller',streamId:'mic',key:'2500:2900',text});
    assert.deepEqual(output.take(),SILENCE,'a partial result cannot resume output');
    gate.resolve();
    await nextTick();
    assert.equal(output.buffer.length,2*FRAME_BYTES);
    assert.equal(cascade.history.length,0,'buffered completion is still interruptible');
    assert.deepEqual(live.onTranscript(segment(text)),{queued:false,resumed:true});
    await cascade.drain();
    assert.equal(signal.aborted,false);
    assert.deepEqual([output.take()[0],output.take()[0]],[1,2]);
    assert.equal(output.underruns,0);
    assert.equal(state.prompts.length,1);
    assert.deepEqual(state.queries,['What did you think?']);
    assert.deepEqual(state.ingest,['What did you think?',text]);
    assert.deepEqual(cascade.history.map(m=>m.role),['user','assistant']);
  }
});

test('standalone Stop clears paused output without starting a replacement reply',async t=>{
  const {live,cascade,signal,gate,output,state}=await fixture(t);
  assert.deepEqual(live.onTranscript(segment('Stop.')),{queued:false,reason:'stopped'});
  assert.equal(signal.aborted,true);
  assert.equal(output.buffer.length,0);
  gate.resolve();
  await cascade.drain();
  assert.equal(state.prompts.length,1);
  assert.deepEqual(output.take(),SILENCE);
});

test('corrections, questions and standalone yes/no answers discard the paused turn',async t=>{
  for(const text of ['Mhm, but I meant the second one.','Mhm, aber ich meinte die zweite.','Mhm?', 'Uh-uh.', 'Ja.', 'Yes.']) {
    const {live,cascade,signal,gate,output,state}=await fixture(t);
    assert.equal(live.onTranscript(segment(text)).queued,true);
    assert.equal(signal.aborted,true);
    assert.equal(output.buffer.length,0);
    gate.resolve();
    await cascade.drain();
    assert.equal(output.take()[0],3);
    assert.deepEqual(state.queries,['What did you think?',text]);
    assert.equal(cascade.history.at(-1).content,'New answer.');
  }
});

test('a substantive partial correction can still start a private reply draft',async t=>{
  const {cascade,signal,gate,live,state,output}=await fixture(t);
  const text='Mhm, but I meant the second one.';
  cascade.onCandidate({userId:'caller',name:'Alex',streamId:'mic',key:'2500:2900',text});
  assert.equal(signal.aborted,true);
  gate.resolve();
  await cascade.drain();
  await nextTick();
  assert.equal(state.prompts.length,2);
  assert.equal(output.buffer.length,0);
  live.onTranscript(segment(text));
  await cascade.drain();
  assert.equal(state.prompts.length,2,'the final transcript can reuse the verified draft');
  assert.equal(output.take()[0],3);
});

test('listener sounds are never inferred for a question, group, non-native recognizer, or unheard output',async t=>{
  for(const opts of [{reply:'Did you like it?'},{group:true},{native:false},{play:false}]){
    const {signal,output}=await fixture(t,opts);
    assert.equal(signal.aborted,true);
    assert.equal(output.buffer.length,0);
  }
});

test('replaced microphones, identities, permissions and unreliable segment boundaries cannot resume stale audio',async t=>{
  for(const mutate of [
    ({state})=>state.identity='new', ({state})=>state.scope='new', ({state})=>state.listeners.push('other'),
    ({state})=>state.canListen=false, ({session})=>session.mics.set('caller',{}),
    ({live})=>live.asr.speakers.get('caller').streamId='restarted',
    (_,s)=>s.seq++, (_,s)=>s.streamId='other', (_,s)=>s.nativeStream=false,
    (_,s)=>s.asrDraftKey=null, (_,s)=>s.asrDraftKey='2500:3400', (_,s)=>s.followingSpeech={id:'extra'},
  ]) {
    const f=await fixture(t),s=segment('Mhm.');
    mutate(f,s);
    assert.notEqual(f.live.onTranscript(s)?.resumed,true);
    assert.equal(f.signal.aborted,true);
    assert.equal(f.output.buffer.length,0);
  }
});

test('a Discord action still gets the final and clears paused speech without generating another answer',async t=>{
  const {live,gate,cascade,signal,output,state}=await fixture(t);
  const actions=[];
  live.integrations={onFinal({text,isCurrent}){assert.ok(isCurrent());actions.push(text);return true;}};
  assert.deepEqual(live.onTranscript(segment('Leave the call.')),{queued:false,integration:true});
  assert.deepEqual(actions,['Leave the call.']);
  gate.resolve();
  await cascade.drain();
  assert.equal(signal.aborted,true);
  assert.equal(output.buffer.length,0);
  assert.equal(state.prompts.length,1);
  assert.deepEqual(cascade.history,[]);
});

test('an active stream can resume more than once without skipping buffered frames',async t=>{
  const {live,cascade,gate,output,signal}=await fixture(t);
  assert.equal(live.onTranscript(segment('Mm-hmm.')).resumed,true);
  cascade.onSpeechStart('caller');
  assert.equal(output.takeFrame().kind,'paused');
  assert.equal(live.onTranscript({...segment('Uh huh.',3),asrDraftKey:'3100:3750'}).resumed,true);
  assert.equal(output.take()[0],1);
  gate.resolve();
  await cascade.drain();
  assert.equal(signal.aborted,false);
  assert.equal(output.take()[0],2);
  assert.equal(cascade.history.length,2);
});

test('call cancellation, second interruption and a new session invalidate every pending resume',async t=>{
  for(const cancel of [
    c=>c.cancelAll(),c=>c.onSpeechStart('caller'),c=>c.audienceChanged(),
    c=>c.endSession(),c=>c.beginSession({sessionId:'later',ownerId:'caller'}),
  ]) {
    const {cascade,signal,output}=await fixture(t);
    const stale=cascade.listeningPause.resume;
    cancel(cascade);
    assert.equal(signal.aborted,true);
    assert.equal(output.buffer.length,0);
    assert.equal(stale(),false);
  }
});

test('a missing ASR final cancels the paused reply and clears the output queue',async t=>{
  t.mock.timers.enable({apis:['setTimeout']});
  const {cascade,signal,output,gate}=await fixture(t);
  t.mock.timers.tick(1599);
  assert.equal(signal.aborted,false);
  t.mock.timers.tick(1);
  assert.equal(signal.aborted,true);
  assert.equal(output.buffer.length,0);
  gate.resolve();
  await cascade.drain();
  assert.deepEqual(cascade.history,[]);
});
