import {test} from 'node:test';
import assert from 'node:assert/strict';
import {EventEmitter} from 'node:events';
import {PassThrough,Writable} from 'node:stream';
import {mkdtemp, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {Store} from '../src/store.js';
import {AsrHub} from '../src/asr.js';
import {Cascade} from '../src/cascade.js';
import {sovOmniDialog, SOV_OMNI} from '../src/models/sov-omni.js';
const tick=()=>new Promise((r)=>setImmediate(r));
const pcm=(ms)=>Buffer.alloc(ms*48,1); // 24 kHz mono s16le = 48 bytes/ms
const line=(obj)=>JSON.stringify(obj)+'\n';
async function store(t){
  const dir=await mkdtemp(join(tmpdir(),'haru-asr-'));
  const s=new Store(dir);
  t.after(async()=>{try{s.close();}catch{}await rm(dir,{recursive:true,force:true,maxRetries:5,retryDelay:100});});
  return s;
}
function fakeSpawn({consume=true}={}){
  const children=[];
  const spawnImpl=(exe,args,options)=>{
    const child=new EventEmitter();
    child.exe=exe;child.args=args;child.spawnOptions=options;child.killed=false;
    child.stdin=consume?new PassThrough():new Writable({write(){/* never drains */}});
    child.stdin.received=[];
    child.stdin.on('data',(d)=>child.stdin.received.push(Buffer.from(d)));
    child.stdout=new PassThrough();child.stderr=new PassThrough();
    child.kill=()=>{child.killed=true;child.emit('exit',0);};
    children.push(child);
    return child;
  };
  spawnImpl.children=children;
  return spawnImpl;
}
const hub=(s,spawnImpl,opts={})=>new AsrHub({exe:'speech.exe',store:s,scopeFor:(id)=>'10:'+id,enabled:()=>true,spawnImpl,log:()=>{},idleTimeoutMs:10000,...opts});

test('only non-integration speech registers presence, without copying a transcript',async()=>{
  const noted=[],routed=[],spawn=fakeSpawn();
  const h=hub({prefs:()=>({autoMemory:true}),notePerson:(_,value)=>noted.push(value.transcript)},spawn,
    {onFinal:seg=>{routed.push(seg.text);return {integration:seg.text.startsWith('Kiku')};}});
  try{
    h.tap('20',pcm(20),'Alex');
    for (const text of ['Kiku insider privat example','Regular speech']) {
      spawn.children[0].stdout.write(line({type:'transcription',text,final:true}));
      await tick();
    }
    assert.deepEqual(routed,['Kiku insider privat example','Regular speech']);
    assert.deepEqual(noted,[null]);
  }finally{h.close();}
});

test('pause stops all ASR workers and prevents respawning until resume', async t => {
  const s=await store(t),spawnImpl=fakeSpawn(),h=hub(s,spawnImpl,{device:'gpu'});
  h.tap('20',pcm(20),'Alex');h.tap('21',pcm(20),'Sam');
  const old=spawnImpl.children[0];
  assert.deepEqual(await h.pause(),{stopped:2,unconfirmed:0});
  assert.ok(spawnImpl.children.every(c=>c.killed));
  h.tap('20',pcm(20),'Alex');
  assert.equal(spawnImpl.children.length,2);
  old.stdout.write(line({type:'transcription',text:'late result',final:true}));
  await tick();assert.equal(s.list('10:20','person').length,0);
  h.resume();h.tap('20',pcm(20),'Alex');
  assert.equal(spawnImpl.children.length,3);
  h.close();
});

test('an unconfirmed ASR worker stays tracked and blocks respawning', async t => {
  const s=await store(t),spawnImpl=fakeSpawn(),h=hub(s,spawnImpl,{stopTimeoutMs:10});
  h.tap('20',pcm(20),'Alex');const child=spawnImpl.children[0];
  child.kill=()=>{child.killed=true;};
  assert.deepEqual(await h.pause(),{stopped:0,unconfirmed:1});
  assert.equal(h.retiring.has(child),true);
  assert.equal(h.resume(),false);
  h.tap('20',pcm(20),'Alex');assert.equal(spawnImpl.children.length,1);
  child.emit('exit',0);assert.equal(h.resume(),true);
  h.tap('20',pcm(20),'Alex');assert.equal(spawnImpl.children.length,2);
  h.close();
});

test('nothing is spawned, buffered or transcribed while the setting is off', async t => {
  const s=await store(t),spawnImpl=fakeSpawn();
  const h=new AsrHub({exe:'speech.exe',store:s,scopeFor:(id)=>'10:'+id,enabled:()=>false,spawnImpl,log:()=>{}});
  h.tap('20',pcm(100),'Alex');
  assert.equal(spawnImpl.children.length,0);
  assert.equal(h.speakers.size,0);
  h.close();
});

test('the tap buffers audio and sends configured chunks without losing any', async t => {
  const s=await store(t),spawnImpl=fakeSpawn();
  const h=hub(s,spawnImpl,{chunkMs:1000,ringMs:5000});
  h.tap('20',pcm(3500),'Alex');
  const child=spawnImpl.children[0];
  assert.equal(child.stdin.received.reduce((n,b)=>n+b.length,0),3000*48);
  assert.equal(h.speakers.get('20').buffered,500*48);
  assert.equal(h.speakers.get('20').dropped,0);
  assert.deepEqual(child.args.slice(0,3),['asr','parakeet-tdt-0.6b-v3:q8_0','-']);
  assert.ok(child.args.includes('silero-vad'));
  assert.equal(child.args[child.args.indexOf('--device')+1],'cpu');
  h.close();
});

test('the fast endpoint uses smaller chunks and VAD options with speech.cpp only', async t => {
  const s = await store(t), spawnImpl = fakeSpawn();
  const h = hub(s, spawnImpl, {fastEndpoint:true});
  h.tap('20', pcm(80), 'Alex');
  assert.deepEqual(spawnImpl.children[0].args.slice(-4), [
    '--min-silence-duration-ms', '350', '--speech-pad-ms', '90',
  ]);
  assert.equal(spawnImpl.children[0].stdin.received[0].length, 80*48);
  assert.equal(h.flushAfterMs, 120);
  h.detach('20');
  h.backend = 'transcribe.cpp';
  h.tap('20', pcm(80), 'Alex');
  assert.deepEqual(spawnImpl.children[1].args, [h.model]);
  assert.equal(spawnImpl.children[1].stdin.received.length, 0);
  h.close();
});

test('continuation starts one local onset detector and stops it with the recognizer', async t => {
  const s = await store(t), spawnImpl = fakeSpawn(), starts = [], transcripts = [];
  const vad = {python:'python.exe',script:'streaming_vad.py',library:'speech.dll',model:'silero.gguf'};
  const h = hub(s, spawnImpl, {
    model:'D:/models/parakeet-tdt-0.6B-v3-Q8_0.gguf',
    continuationVadFor:id=>id==='20' ? vad : null,
    onSpeechStart:id=>starts.push(id),
    onFinal:segment=>transcripts.push(segment),
  });
  h.tap('20', pcm(80), 'Alex');
  h.tap('21', pcm(80), 'Sam');
  const [dialogAsr, onset, standardAsr] = spawnImpl.children;
  assert.deepEqual(dialogAsr.args.slice(-6), ['--min-silence-duration-ms','350','--speech-pad-ms','300','--threads','2']);
  assert.deepEqual(onset.args, ['-u',vad.script,vad.library,vad.model]);
  assert.equal(standardAsr.args.includes('--speech-pad-ms'), false);
  assert.equal(standardAsr.stdin.received.length, 0);
  onset.stdout.write('3840\n');
  dialogAsr.stdout.write(line({type:'transcription',text:'First part',final:true}));
  onset.emit('error',new Error('worker malfunction'));
  dialogAsr.stdout.write(line({type:'transcription',text:'After fallback',final:true}));
  assert.deepEqual(starts, ['20']);
  assert.deepEqual(transcripts.map(segment=>segment.continuationProfile), [true,false]);
  assert.deepEqual(await h.pause(), {stopped:2,unconfirmed:0});
  assert.ok(spawnImpl.children.every(child=>child.killed));
  h.close();
});

test('a prepared Cohere worker consumes no audio until claimed and stops on setup cancellation', async t => {
  const s = await store(t), spawnImpl = fakeSpawn();
  const h = hub(s, spawnImpl, {cohereFor:()=>({python:'python.exe',args:['-u','cohere_nano.py']})});
  const cancelled = new AbortController();
  assert.equal(h.prewarmCohere('20',cancelled.signal),true);
  const first = spawnImpl.children[0];
  assert.equal(first.spawnOptions.env.KIKU_COHERE_PRIME_DECODER,'1');
  assert.deepEqual(first.stdin.received,[]);
  assert.equal(h.speakers.get('20').clockAnchor,null);
  cancelled.abort();
  assert.equal(first.killed,true);
  assert.equal(h.speakers.has('20'),false);

  const connected = new AbortController();
  assert.equal(h.prewarmCohere('20',connected.signal),true);
  const second = spawnImpl.children[1];
  second.stdout.write(line({type:'ready'}));
  assert.ok(h.speakers.get('20').cohere.readyAt>=h.speakers.get('20').cohere.startedAt);
  h.tap('20',pcm(20),'Alex');
  connected.abort();
  assert.equal(spawnImpl.children.length,2);
  assert.equal(second.killed,false);
  assert.deepEqual(second.stdin.received,[pcm(20)]);
  h.detach('20');
  assert.equal(second.killed,true);
  h.tap('20',pcm(20),'Alex');
  assert.equal(spawnImpl.children[2].spawnOptions.env.KIKU_COHERE_PRIME_DECODER,'0');
  h.close();
});

test('Cohere adds only elapsed frames during a packet gap and caps the silence tail', async t => {
  const s = await store(t), spawnImpl = fakeSpawn();
  const h = hub(s, spawnImpl, {cohereFor:()=>({python:'python.exe',args:['-u','cohere_nano.py']})});
  const audio = Buffer.alloc(20 * 48, 1);
  const silence = Buffer.alloc(audio.length);
  const firstAt = Math.floor(performance.now());
  const wall = Date.now();
  h.tap('20',audio,'Alex',{monotonicMs:firstAt,utcMs:wall});
  const speaker = h.speakers.get('20');
  const input = spawnImpl.children[0].stdin.received;
  h.fillCohereGap(speaker, firstAt+100);
  assert.deepEqual(input, [audio,...Array(5).fill(silence)]);
  h.tap('20',audio,'Alex',{monotonicMs:firstAt+240,utcMs:wall+240});
  assert.deepEqual(input, [audio,...Array(11).fill(silence),audio]);
  assert.deepEqual(speaker.timeline.interval(0,260),{startedAt:wall-20,endedAt:wall+240,quality:'arrival_estimate'});
  assert.equal(speaker.timeline.interval(20,240),null);
  h.fillCohereGap(speaker, firstAt+1200);
  assert.deepEqual(input.slice(13),Array(26).fill(silence));
  h.fillCohereGap(speaker, firstAt+1800);
  assert.equal(input.length,39);
  h.detach('20');
  h.close();
});

test('Cohere candidates carry their worker region and never enter the finalized transcript path', async t => {
  const s = await store(t), spawnImpl = fakeSpawn();
  const candidates = [], finals = [];
  const h = hub(s, spawnImpl, {
    cohereFor:()=>({python:'python.exe',args:['-u','cohere_nano.py'],draft:true}),
    onCandidate:event=>candidates.push(event), onFinal:event=>finals.push(event),
  });
  t.after(()=>h.close());
  h.tap('20',pcm(20),'Alex');
  const child = spawnImpl.children[0];
  const region = {item_id:'0',audio_start_ms:0,audio_end_ms:8000};
  child.stdout.write(line({type:'transcription.candidate',...region,audio_end_ms:8001,text:'Over the limit.'}));
  child.stdout.write(line({type:'transcription.candidate',...region,text:'First words.'}));
  child.stdout.write(line({type:'transcription.candidate_revoked',...region}));
  await tick();
  assert.equal(child.spawnOptions.env.KIKU_COHERE_DIALOG_DRAFT, '1');
  assert.deepEqual(finals, []);
  assert.deepEqual(candidates.map(({key,text})=>[key,text]), [['0:8000','First words.'],['0:8000','']]);
  child.stdout.write(line({type:'transcription.final',...region,text:'Confirmed words.'}));
  await tick();
  assert.equal(finals[0].asrDraftKey, candidates[0].key);
  assert.equal(finals[0].asrAudioDurationMs, 8000);
  assert.equal(finals[0].streamId, candidates[0].streamId);
  assert.equal(finals[0].text, 'Confirmed words.');
});

test('Cohere reports the next onset when an older transcript arrives late', async t => {
  const s = await store(t), spawnImpl = fakeSpawn(), transcripts = [];
  const h = hub(s, spawnImpl, {
    cohereFor:()=>({python:'python.exe',args:['-u','cohere_nano.py']}),
    onFinal:segment=>transcripts.push(segment),
  });
  h.tap('20',pcm(1600),'Alex');
  const worker=spawnImpl.children[0];
  const send=event=>worker.stdout.write(line(event));
  send({type:'speech_started',item_id:'a',audio_start_ms:0});
  send({type:'speech_stopped',item_id:'a',audio_end_ms:500});
  send({type:'speech_started',item_id:'b',audio_start_ms:860});
  send({type:'transcription.final',item_id:'a',audio_start_ms:0,audio_end_ms:500,text:'What color is'});
  assert.equal(transcripts.length,1);
  assert.equal(transcripts[0].asrItemId,'a');
  assert.deepEqual(transcripts[0].followingSpeech,{id:'b',gapMs:360});
  send({type:'transcription.final',item_id:'b',audio_start_ms:860,audio_end_ms:1100,text:''});
  send({type:'transcription.final',item_id:'c',audio_start_ms:1200,audio_end_ms:1500,text:''});
  assert.equal(transcripts.length,2);
  assert.equal(transcripts[1].asrItemId,'b');
  assert.equal(transcripts[1].text,'');
  assert.equal(transcripts[1].seq,transcripts[0].seq+1);
  h.close();
});

test('a failed Cohere worker replays only uncommitted audio through Parakeet', async t => {
  const s = await store(t), spawnImpl = fakeSpawn(), transcripts = [];
  const h = hub(s, spawnImpl, {
    cohereFor:()=>({python:'python.exe',args:['-u','cohere_nano.py']}),
    onFinal:segment=>transcripts.push(segment),
  });
  h.tap('20', Buffer.alloc(80*48,1), 'Alex');
  const nano = spawnImpl.children[0];
  assert.equal(nano.exe,'python.exe');
  nano.stdout.write(line({type:'ready'}));
  nano.stdout.write(line({type:'transcription.final',item_id:'first',audio_start_ms:0,audio_end_ms:80,text:'First turn'}));
  h.tap('20', Buffer.alloc(160*48,2), 'Alex');
  nano.stdout.write(line({type:'error',error:'decoder stopped'}));
  const parakeet = spawnImpl.children[1];
  assert.equal(parakeet.exe,'speech.exe');
  assert.deepEqual(parakeet.stdin.received,[Buffer.alloc(160*48,2)]);
  assert.equal(nano.killed,true);
  nano.stdout.write(line({type:'transcription.final',text:'Stale result'}));
  parakeet.stdout.write(line({type:'transcription.final',text:'Second turn'}));
  assert.deepEqual(transcripts.map(segment=>segment.text), ['First turn','Second turn']);
  assert.notEqual(transcripts[0].streamId,transcripts[1].streamId);
  assert.equal(transcripts[1].continuationProfile,false);
  h.close();
});

test('a session change discards an in-flight Cohere result and its buffered audio', async t => {
  const s = await store(t), spawnImpl = fakeSpawn(), transcripts = [];
  let sameSession = true;
  const h = hub(s, spawnImpl, {
    cohereFor:()=>({python:'python.exe',args:['-u','cohere_nano.py'],isCurrent:()=>sameSession}),
    onFinal:segment=>transcripts.push(segment),
  });
  h.tap('20', pcm(160),'Alex');
  const nano = spawnImpl.children[0];
  sameSession = false;
  nano.stdout.write(line({type:'transcription.final',text:'Previous audience words'}));
  assert.equal(spawnImpl.children[1].exe,'speech.exe');
  assert.deepEqual(spawnImpl.children[1].stdin.received,[]);
  assert.deepEqual(transcripts,[]);
  await h.pause();
  h.close();
});

test('default streaming flushes a short utterance and one silence tail without ending stdin', async t => {
  const s=await store(t),spawnImpl=fakeSpawn(),h=hub(s,spawnImpl);
  const input=pcm(1200);h.tap('20',input,'Alex');
  const child=spawnImpl.children[0];
  await new Promise(resolve=>setTimeout(resolve,220));
  const written=Buffer.concat(child.stdin.received);
  assert.equal(written.length,(1200+800)*48);
  assert.deepEqual(written.subarray(0,input.length),input);
  assert.ok(written.subarray(input.length).every(byte=>byte===0));
  assert.equal(child.stdin.writable,true);
  await new Promise(resolve=>setTimeout(resolve,150));
  assert.equal(Buffer.concat(child.stdin.received).length,written.length,'the silence tail is not repeated');
  h.close();
});

test('Redux pads a short utterance to one complete offline worker frame', async t => {
  const s=await store(t),spawnImpl=fakeSpawn(),h=hub(s,spawnImpl,{flushAfterMs:20});
  h.backend='transcribe.cpp';h.tap('20',pcm(1200),'Alex');
  await new Promise(resolve=>setTimeout(resolve,70));
  const written=Buffer.concat(spawnImpl.children[0].stdin.received);
  assert.equal(written.length,5000*48);
  assert.ok(written.subarray(1200*48).every(byte=>byte===0));
  h.close();
});

test('the per-speaker ring is bounded and drops the oldest audio under backpressure', async t => {
  const s=await store(t),spawnImpl=fakeSpawn({consume:false});
  const h=hub(s,spawnImpl,{chunkMs:50,ringMs:100});
  h.tap('20',pcm(15000),'Alex');
  const sp=h.speakers.get('20');
  assert.ok(sp.buffered<=h.ringBytes);
  assert.ok(sp.dropped>0);
  h.close();
});

test('voice registers a speaker once and keeps transcript text out of profiles and events', async t => {
  const s=await store(t),spawnImpl=fakeSpawn();
  s.setPrefs('10:20',{autoMemory:true});
  const h=hub(s,spawnImpl);
  h.tap('20',pcm(20),'Alex');
  const child=spawnImpl.children[0];
  child.stdout.write(line({type:'transcription',text:'Hello Alex',final:true}));
  await tick();
  let people=s.list('10:20','person');
  assert.equal(people.length,1);
  assert.equal(people[0].name,'Alex');
  assert.equal(people[0].transcript,'');
  child.stdout.write(line({type:'transcription',text:'Hello Alex',final:true}));
  await tick();
  assert.equal(s.list('10:20','person').length,1);
  assert.equal(s.eventsSince(0).filter((e)=>e.type==='PersonSeen').length,1,'an identical repeat is deduped');
  child.stdout.write(line({type:'transcription',text:'Now talking about Rust',final:true}));
  await tick();
  people=s.list('10:20','person');
  assert.equal(people.length,1);
  assert.equal(people[0].transcript,'');
  assert.equal(s.eventsSince(0).filter((e)=>e.type==='PersonSeen').length,1);
  assert.doesNotMatch(JSON.stringify([people,s.eventsSince(0)]),/Hello Alex|Now talking about Rust/);
  h.close();
});

test('partial deltas accumulate until the final transcript', async t => {
  const s=await store(t),spawnImpl=fakeSpawn();
  s.setPrefs('10:20',{autoMemory:true});
  const finalized=[];
  const h=hub(s,spawnImpl,{onFinal:seg=>finalized.push(seg.text)});
  h.tap('20',pcm(20),'Alex');
  const child=spawnImpl.children[0];
  child.stdout.write(line({type:'input_audio_buffer.speech_started'}));
  child.stdout.write(line({type:'transcription',delta:'Hello '}));
  child.stdout.write(line({type:'transcription',delta:'Alex'}));
  await tick();
  assert.equal(s.list('10:20','person').length,0,'nothing is committed before the final');
  child.stdout.write(line({type:'transcription',completed:'Hello Alex'}));
  await tick();
  assert.equal(s.list('10:20','person')[0].transcript,'');
  assert.deepEqual(finalized,['Hello Alex']);
  h.close();
});

test('an ASR error only disables that speaker and is logged once', async t => {
  const s=await store(t),spawnImpl=fakeSpawn();
  const logs=[];
  const h=new AsrHub({exe:'speech.exe',store:s,scopeFor:(id)=>'10:'+id,enabled:()=>true,spawnImpl,log:(m)=>logs.push(m),idleTimeoutMs:10000});
  h.tap('20',pcm(20),'Alex');
  const child=spawnImpl.children[0];
  child.emit('exit',1);
  child.emit('exit',1);
  assert.equal(logs.length,1);
  assert.match(logs[0],/call continues/);
  assert.doesNotThrow(()=>h.tap('20',pcm(20),'Alex'));
  assert.equal(spawnImpl.children.length,1,'a crashed child is not respawned mid-call');
  h.close();
});

test('detach kills the speaker child and frees the slot', async t => {
  const s=await store(t),spawnImpl=fakeSpawn();
  const h=hub(s,spawnImpl);
  h.tap('20',pcm(20),'Alex');
  const child=spawnImpl.children[0];
  h.detach('20');
  assert.equal(child.killed,true);
  assert.equal(h.speakers.size,0);
  h.close();
});

test('reattaching a speaker uses a new segment identity', async t => {
  const s=await store(t),spawnImpl=fakeSpawn(),seen=[],h=hub(s,spawnImpl,{onFinal:x=>seen.push(x)});
  h.tap('20',pcm(20));spawnImpl.children[0].stdout.write(line({type:'transcription',text:'one',final:true}));await tick();
  h.detach('20');h.tap('20',pcm(20));spawnImpl.children[1].stdout.write(line({type:'transcription',text:'two',final:true}));await tick();
  assert.equal(seen.length,2);assert.notEqual(seen[0].externalId,seen[1].externalId);
  assert.ok(seen.every(x=>x.externalId.startsWith('asr:20:')));
  h.close();
});

test('capture timestamps use ASR sample offsets and exclude synthetic silence', async t => {
  const s=await store(t),spawnImpl=fakeSpawn(),seen=[],h=hub(s,spawnImpl,{onFinal:x=>seen.push(x),flushAfterMs:20});
  const wall=1700000000000;h.tap('20',pcm(100),'Alex',{utcMs:wall,monotonicMs:1000});
  await new Promise(resolve=>setTimeout(resolve,70));
  const child=spawnImpl.children[0];
  child.stdout.write(line({type:'input_audio_buffer.speech_started',item_id:'a',audio_start_ms:0}));
  child.stdout.write(line({type:'input_audio_buffer.speech_stopped',item_id:'a',audio_end_ms:900}));
  child.stdout.write(line({type:'conversation.item.input_audio_transcription.completed',item_id:'a',transcript:'hello'}));
  await tick();
  assert.equal(seen[0].startedAt,wall-100);assert.equal(seen[0].endedAt,wall);
  assert.equal(seen[0].at,wall-100);assert.equal(seen[0].timeQuality,'arrival_estimate');
  assert.ok(seen[0].finalizedAt>wall);
  h.close();
});

test('ASR item IDs keep overlapping utterances and their capture intervals separate', async t => {
  const s=await store(t),spawnImpl=fakeSpawn(),seen=[],h=hub(s,spawnImpl,{onFinal:x=>seen.push(x)});
  const wall=1700000000000;
  h.tap('20',pcm(160),'Alex',{utcMs:wall,monotonicMs:1000});
  h.tap('20',pcm(160),'Alex',{utcMs:wall+160,monotonicMs:1160});
  const child=spawnImpl.children[0];
  for(const event of [
    {type:'input_audio_buffer.speech_started',item_id:'a',audio_start_ms:0},
    {type:'input_audio_buffer.speech_stopped',item_id:'a',audio_end_ms:160},
    {type:'input_audio_buffer.speech_started',item_id:'b',audio_start_ms:160},
    {type:'input_audio_buffer.speech_stopped',item_id:'b',audio_end_ms:320},
    {type:'conversation.item.input_audio_transcription.completed',item_id:'b',transcript:'second'},
    {type:'conversation.item.input_audio_transcription.completed',item_id:'a',transcript:'first'},
  ])child.stdout.write(line(event));
  await tick();assert.deepEqual(seen.map(x=>[x.text,x.startedAt]),[['second',wall],['first',wall-160]]);
  assert.notEqual(seen[0].externalId,seen[1].externalId);h.close();
});

test('workers without sample offsets report finalization time as uncertain', async t => {
  const s=await store(t),spawnImpl=fakeSpawn(),seen=[],h=hub(s,spawnImpl,{onFinal:x=>seen.push(x)});
  h.backend='transcribe.cpp';h.tap('20',pcm(20));spawnImpl.children[0].stdout.write(line({type:'transcript.completed',text:'hello'}));await tick();
  assert.equal(seen[0].timeQuality,'finalized_only');assert.equal(seen[0].startedAt,null);assert.equal(seen[0].at,seen[0].finalizedAt);h.close();
});

test('a wall clock jump leaves sample ordering monotonic and marks the estimate uncertain', async t => {
  const s=await store(t),spawnImpl=fakeSpawn(),seen=[],h=hub(s,spawnImpl,{onFinal:x=>seen.push(x)});
  const wall=1700000000000;h.tap('20',pcm(160),'Alex',{utcMs:wall,monotonicMs:1000});
  h.tap('20',pcm(160),'Alex',{utcMs:wall-5000,monotonicMs:1160});
  const child=spawnImpl.children[0];
  child.stdout.write(line({type:'input_audio_buffer.speech_started',item_id:'a',audio_start_ms:0}));
  child.stdout.write(line({type:'input_audio_buffer.speech_stopped',item_id:'a',audio_end_ms:320}));
  child.stdout.write(line({type:'conversation.item.input_audio_transcription.completed',item_id:'a',transcript:'hello'}));await tick();
  assert.equal(seen[0].startedAt,wall-160);assert.equal(seen[0].endedAt,wall+160);assert.equal(seen[0].timeQuality,'arrival_estimate_uncertain');h.close();
});


test('ASR sends a transcript to the live callback but does not persist it when auto-memory is off', async t => {
  const s=await store(t),spawnImpl=fakeSpawn(),seen=[];
  const h=hub(s,spawnImpl,{onFinal:segment=>seen.push(segment)});
  h.tap('20',pcm(20),'Alex');spawnImpl.children[0].stdout.write(line({type:'transcription',text:'private phrase',final:true}));
  await tick();
  assert.equal(seen[0].text,'private phrase');
  assert.equal(s.list('10:20','person')[0].transcript,'');
  assert.ok(!JSON.stringify(s.eventsSince(0)).includes('private phrase'));
  h.close();
});

test('Redux uses its dedicated worker per speaker and keeps transcript identity',async t=>{
 const s=await store(t),spawnImpl=fakeSpawn(),heard=[];
 const h=hub(s,spawnImpl,{reduxExe:'redux.exe',onFinal:r=>heard.push(r)});h.backend='transcribe.cpp';h.model='redux.gguf';
 h.tap('20',pcm(5000),'Alex');h.tap('21',pcm(5000),'Sam');
 assert.equal(spawnImpl.children.length,2);
 for(const c of spawnImpl.children){assert.equal(c.exe,'redux.exe');assert.deepEqual(c.args,['redux.gguf']);}
 spawnImpl.children[0].stdout.write(line({type:'transcript.completed',text:'Hi Alex'}));
 spawnImpl.children[1].stdout.write(line({type:'transcript.completed',text:'Hi Sam'}));await tick();
 assert.deepEqual(heard.map(x=>[x.userId,x.text]),[['20','Hi Alex'],['21','Hi Sam']]);
 assert.deepEqual(await h.pause(),{stopped:2,unconfirmed:0});h.close();
});

test('ASR child environment removes access keys and preserves runtime paths',async()=>{
 const {safeChildEnv}=await import('../src/safe-child-env.js');
 assert.deepEqual(safeChildEnv({PATH:'runtime',AWS_ACCESS_KEY_ID:'dummy',PRIVATE_KEY:'dummy',PASSWD:'dummy',PASSPHRASE:'dummy',API_KEY:'dummy',HARU_TOKEN:'dummy',SAFE:'yes'}),{PATH:'runtime',SAFE:'yes'});
});
test('ASR worker process does not inherit credentials',async t=>{
 const s=await store(t),spawnImpl=fakeSpawn(),h=hub(s,spawnImpl);
 const key='KIKU_ASR_TEST_TOKEN',old=process.env[key];process.env[key]='test-only-secret';
 try{h.tap('20',pcm(20),'Test');assert.equal(spawnImpl.children[0].spawnOptions.env[key],undefined);}finally{if(old===undefined)delete process.env[key];else process.env[key]=old;h.close();}
});


test('SOV-Omni sends only the finalized speaker region and speaks the returned text', async t => {
  const spoken = [], requests = [];
  const dialog = sovOmniDialog('http://127.0.0.1:8000','local-test-key');
  assert.throws(() => sovOmniDialog('https://example.com'), /loopback/);
  const cascade = new Cascade({
    dialog,
    fetchImpl: async (url, options) => {
      requests.push({url, ...options, body:JSON.parse(options.body)});
      return new Response('data: {"choices":[{"delta":{"content":"Hello there."}}]}\n\ndata: [DONE]\n\n', {
        headers:{'content-type':'text/event-stream'},
      });
    },
    tts:{sampleRate:24000,async *synthesize(text) { spoken.push(text); yield Buffer.alloc(20); }},
    play:async () => {},
    language:()=>'en',
    log:()=>{},
  });
  const spawnImpl=fakeSpawn();
  const h=new AsrHub({exe:'speech.exe',spawnImpl,enabled:()=>true,captureTurnAudio:()=>true,chunkMs:20,
    onFinal:seg=>cascade.onTranscript(seg),log:()=>{}});
  t.after(()=>{h.close();cascade.close();});
  h.tap('20',Buffer.alloc(960,1));
  h.tap('20',Buffer.alloc(960,2));
  h.tap('20',Buffer.alloc(960,3));
  h.tap('21',Buffer.alloc(960,4));
  const child=spawnImpl.children[0];
  child.stdout.write(line({type:'input_audio_buffer.speech_started',item_id:'turn',audio_start_ms:20}));
  child.stdout.write(line({type:'input_audio_buffer.speech_stopped',item_id:'turn',audio_end_ms:40}));
  child.stdout.write(line({type:'conversation.item.input_audio_transcription.completed',item_id:'turn',transcript:'Hello Kiku'}));
  await cascade.drain();

  assert.equal(requests.length,1);
  const request = requests[0];
  assert.equal(request.url,'http://127.0.0.1:8000/v1/chat/completions');
  assert.equal(request.redirect,'error');
  assert.equal(request.headers.authorization,'Bearer local-test-key');
  assert.equal(request.body.model,SOV_OMNI.repo);
  assert.equal(request.body.temperature,0);
  assert.equal(request.body.chat_template_kwargs,undefined);
  const [{type,input_audio:audio}] = request.body.messages.at(-1).content;
  assert.equal(type,'input_audio');
  assert.equal(audio.format,'wav');
  const wav=Buffer.from(audio.data,'base64');
  assert.equal(wav.toString('ascii',0,4),'RIFF');
  assert.equal(wav.readUInt16LE(22),1);
  assert.equal(wav.readUInt32LE(24),16000);
  assert.equal(wav.readUInt32LE(40),640);
  assert.deepEqual(wav.subarray(44),Buffer.alloc(640,2));
  assert.deepEqual(spoken,['Hello there.']);
  assert.match(cascade.history.find(m=>m.role==='user').content,/Hello Kiku/);
});

test('SOV-Omni skips a turn when its full sample range is unavailable', async t => {
  const finals=[];
  const h=new AsrHub({exe:'speech.exe',spawnImpl:fakeSpawn(),enabled:()=>true,captureTurnAudio:()=>true,chunkMs:20,ringMs:40,
    onFinal:seg=>finals.push(seg),log:()=>{}});
  t.after(()=>h.close());
  for(let i=0;i<4;i++) h.tap('20',pcm(20));
  const sp=h.speakers.get('20');
  sp.child.stdout.write(line({type:'transcription.final',text:'Too old',audio_start_ms:0,audio_end_ms:80}));
  sp.child.stdout.write(line({type:'transcription.final',text:'Missing timestamps'}));
  assert.deepEqual(finals.map(seg=>seg.audioPcm),[null,null]);

  let requested=false;
  const cascade=new Cascade({
    dialog:sovOmniDialog('http://127.0.0.1:8000'),
    fetchImpl:async()=>{requested=true;},
    log:()=>{},
  });
  t.after(()=>cascade.close());
  cascade.onTranscript(finals[0]);
  await cascade.drain();
  assert.equal(requested,false);
  assert.equal(cascade.liveTiming().phase,'failed');
});

test('worker redelivery is idempotent by stream and item, never by words or speaker name',async t=>{
  const spawn=fakeSpawn(),seen=[];
  const h=hub(null,spawn,{onFinal:segment=>seen.push(segment)});
  t.after(()=>h.close());
  function send(index,key){
    spawn.children[index].stdout.write(line({type:'transcription.final',item_id:key,text:'Same words'}));
  }
  h.tap('20',pcm(20),'Alex');
  h.tap('21',pcm(20),'Alex');
  send(0,'first');send(1,'first');send(0,'second');send(0,'first');
  await tick();
  assert.deepEqual(seen.map(s=>s.userId).sort(),['20','20','21']);
  h.detach('20');h.tap('20',pcm(20),'Alex');
  send(0,'stale');send(2,'first');send(2);send(2);
  await tick();
  assert.equal(seen.length,6);
  assert.equal(new Set(seen.map(s=>s.externalId)).size,6);
});

test('caption snapshots replace partial words while deltas append and only the final enters dialogue',async t=>{
  const spawn=fakeSpawn(),drafts=[],finals=[];
  const h=hub(null,spawn,{onCaption:r=>drafts.push([r.itemKey,r.text]),onFinal:r=>finals.push([r.itemKey,r.text])});
  t.after(()=>h.close());
  h.tap('20',pcm(20),'Alex');
  const send=msg=>spawn.children[0].stdout.write(line({item_id:'a',...msg}));
  send({type:'transcription.partial',text:'My'});
  send({type:'transcription.partial',text:'My band'});
  send({type:'transcription',delta:' plays'});
  await tick();
  assert.deepEqual(drafts,[['a','My'],['a','My band'],['a','My band plays']]);
  assert.deepEqual(finals,[]);
  send({type:'transcription.completed',text:'My band plays jazz.'});
  send({type:'transcription.completed',item_id:'b',text:'On Fridays.'});
  await tick();
  assert.deepEqual(finals,[['a','My band plays jazz.'],['b','On Fridays.']]);
});

test('CPU Parakeet recognizes both v3 precisions for continuation detection',()=>{
  for (const model of ['parakeet-tdt-0.6b-v3','parakeet-tdt-0.6b-v3:q8_0','D:/models/parakeet-tdt-0.6B-v3-F16.gguf']) {
    assert.equal(new AsrHub({model,device:'cpu'}).cpuParakeet,true);
    assert.equal(new AsrHub({model,device:'vulkan'}).cpuParakeet,false);
  }
});

test('empty ASR finals clear the matching speech indicator without starting a turn',async t=>{
  const spawn=fakeSpawn(),events=[];
  const h=hub(null,spawn,{onSpeechStart:(id,key)=>events.push([id,key]),
    onCaption:r=>events.push([r.itemKey,r.emptyFinal]),onFinal:()=>events.push('unexpected')});
  t.after(()=>h.close());
  h.tap('20',pcm(20),'Alex');
  for(const type of ['speech_started','transcription.completed'])
    spawn.children[0].stdout.write(line({type,item_id:'a'}));
  await tick();
  assert.deepEqual(events,[['20','a'],['a',true]]);
});

test('shared Parakeet isolates overlapping microphones, detach and late results without duplicating weights',async t=>{
  const spawn=fakeSpawn(),events=[],partial=[];
  const h=hub(null,spawn,{onFinal:x=>events.push([x.userId,x.text]),onCaption:x=>partial.push([x.userId,x.text])});
  h.backend='parakeet-torch';
  h.parakeet={python:'python',worker:'parakeet_asr.py',device:'auto'};
  h.model='asr-multitalker-parakeet';
  t.after(()=>h.close());
  h.tap('a',pcm(80),'Alex');
  h.tap('b',pcm(80),'Alex');
  assert.equal(spawn.children.length,1);
  const c=spawn.children[0], frames=c.stdin.received;
  assert.deepEqual(frames.map(f=>[f.readUInt32LE(),f.readUInt32LE(4)]),[[1,3840],[2,3840]]);
  const event=(stream,text,type='transcription.completed')=>c.stdout.write(line({stream,item_id:'0',type,text}));
  c.stdout.write(line({type:'ready',device:'cuda'}));
  event(2,'blue','transcription.partial');
  event(1,'train');
  event(2,'pizza');
  await tick();
  assert.equal(h.parakeetPool.device,'cuda');
  assert.deepEqual(partial,[['b','blue']]);
  assert.deepEqual(events,[['a','train'],['b','pizza']]);
  h.detach('a');
  assert.equal(c.killed,false);
  assert.equal(frames.at(-1).readUInt32LE(4),0);
  h.tap('a',pcm(80),'Alex');
  event(1,'stale');
  event(3,'current');
  await tick();
  assert.deepEqual(events.slice(2),[['a','current']]);
  h.detach('b');
  h.detach('a');
  assert.equal(c.killed,true);
  assert.equal(h.parakeetPool,null);
});

test('a lost shared Parakeet worker marks only attached streams as failed',async t=>{
  const spawn=fakeSpawn();
  const h=hub(null,spawn);
  h.backend='parakeet-torch';
  h.parakeet={python:'python',worker:'parakeet_asr.py',device:'auto'};
  t.after(()=>h.close());
  for(const id of ['a','b'])h.tap(id,pcm(20));
  spawn.children[0].emit('exit',1);
  assert.equal(h.parakeetPool,null);
  assert.ok([...h.speakers.values()].every(s=>s.dead));
});

test('noise bursts, empty finals and silence never interrupt, sustained speech and short words still work',async t=>{
  const s=await store(t),spawn=fakeSpawn(),starts=[],finals=[];
  const h=hub(s,spawn,{onInterruption:(id,key)=>starts.push([id,key]),onFinal:x=>finals.push(x.text)});
  t.after(()=>h.close());
  h.tap('20',pcm(20),'Alex');
  const emit=(type,item_id,text)=>spawn.children[0].stdout.write(line({type,item_id,text}));
  for (const [id,label] of [['a',''],['b','[Dog barking]'],['c','...']]){
    emit('speech_started',id);
    h.tap('20',pcm(100));
    h.tap('20',Buffer.alloc(48*400));
    emit('speech_stopped',id);
    emit('transcription.completed',id,label);
  }
  emit('speech_started','d');
  h.tap('20',pcm(100)); h.tap('30',pcm(400));
  emit('transcription.completed','d','Stopp!');
  assert.deepEqual(starts,[]);
  assert.deepEqual(finals,['Stopp!']);
  emit('speech_started','e');
  h.tap('20',pcm(180));assert.deepEqual(starts,[]);
  h.tap('20',pcm(20));h.tap('20',pcm(220));
  assert.deepEqual(starts,[['20','e']]);
  emit('transcription.completed','e','Eine Frage.');
  assert.deepEqual(finals,['Stopp!','Eine Frage.']);
});

test('Parakeet suppresses false foreign-language finals and early interruption from the same hum',async t=>{
  const spawn=fakeSpawn(),starts=[],finals=[],captions=[];
  const h=hub(null,spawn,{model:'parakeet-tdt-0.6b-v3:q8_0',onInterruption:id=>starts.push(id),
    onCaption:r=>captions.push(r),onFinal:r=>finals.push(r.text)});
  t.after(()=>h.close());
  h.tap('20',Buffer.alloc(960));
  const emit=(type,id,more={})=>spawn.children[0].stdout.write(line({type,item_id:id,...more}));
  for(const [i,text] of ['ありがとう','你好','สวัสดี','Uh'].entries()){
    const start=20+i*640;
    emit('speech_started',String(i),{audio_start_ms:start});
    for(let n=0;n<31;n++){
      const frame=Buffer.alloc(960);
      for(let j=0;j<480;j++)frame.writeInt16LE(Math.round(6000*Math.sin((480*n+j)*2*Math.PI*180/24000)),j*2);
      h.tap('20',frame);
    }
    h.tap('20',Buffer.alloc(960));
    emit('transcription.completed',String(i),{audio_start_ms:start,audio_end_ms:start+600,text});
  }
  assert.deepEqual(starts,[]);
  assert.deepEqual(finals,[]);
  assert.equal(captions.filter(r=>r.emptyFinal).length,4);
  emit('transcription.completed','unknown',{text:'こんにちは'});
  assert.deepEqual(finals,['こんにちは']);
});
