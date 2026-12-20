import { test } from 'node:test';
import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { PassThrough } from 'node:stream';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { Cascade, AsyncBoundedQueue, SentenceChunker, resamplePcm16, PiperTts, piperSampleRate } from '../src/cascade.js';

import { AvatarDrive } from '../src/avatar-drive.js';

const deferred = () => { let resolve, reject; const promise = new Promise((ok, bad) => { resolve = ok; reject = bad; }); return { promise, resolve, reject }; };
async function waitFor(cond, ms = 2000) {
  const start = Date.now();
  while (!cond()) { if (Date.now() - start > ms) throw new Error('waitFor timeout'); await new Promise((r) => setTimeout(r, 5)); }
}
const delta = (text) => 'data: ' + JSON.stringify({ choices: [{ delta: { content: text } }] }) + '\n\n';
function sseResponse(chunks) {
  const encoder = new TextEncoder();
  const body = (async function* () {
    for (const chunk of chunks) {
      if (typeof chunk === 'function') await chunk();
      else yield encoder.encode(chunk);
    }
  })();
  return { ok: true, status: 200, headers: { get: () => 'text/event-stream' }, body };
}
const reply = (text) => sseResponse([delta(text)]);
function dialogFetch(respond) {
  const requests = [];
  const fn = async (url, options) => {
    const body = JSON.parse(options.body);
    requests.push({ url, body, signal: options.signal });
    return respond(body, requests.length - 1);
  };
  fn.requests = requests;
  return fn;
}
function fakeBrain(respond) {
  const calls = [], ingests = [];
  return {
    calls, ingests,
    async retrieve(args) { calls.push(args); return respond ? respond(args) : [{ predicate: 'likes', value: 'coffee' }]; },
    ingest(args) { ingests.push(args); return Promise.resolve(1); },
  };
}
function fakeTts({ fail = false } = {}) {
  const texts = [];
  return {
    sampleRate: 24000, texts,
    async *synthesize(text) { texts.push(text); if (fail) throw new Error('tts crashed'); yield Buffer.from([1, 0, 2, 0]); },
  };
}
function setup(overrides = {}) {
  const played = [];
  const cascade = new Cascade({
    dialog: { fetchImpl: dialogFetch(() => reply('Hello there.')) },
    tts: fakeTts(),
    play: async (pcm, meta) => { played.push({ pcm, ...meta }); },
    audience: () => [{ id: '20', name: 'Alex' }],
    scopeFor: (id) => '10:' + id,
    language: () => 'en',
    log: () => {},
    ...overrides,
  });
  return { cascade, played };
}

test('Autonomy listening preserves consented ingestion but cancels speculative answers before playback',async()=>{
  const brain=fakeBrain();
  const {cascade,played}=setup({brain,draftDialog:()=>true});
  cascade.beginSession({sessionId:'s',group:true});
  const result=cascade.onTranscript({userId:'20',text:'Hi there',listenOnly:true});
  await cascade.drain();
  assert.equal(result.reason,'listening');
  assert.equal(brain.ingests.length,1);
  assert.equal(brain.calls.length,0);
  assert.equal(played.length,0);
  assert.equal(cascade.dialogDraft,null);
  cascade.close();
});

test('the model can cue a gesture at first playout without speaking or storing the control tag', async () => {
  const avatar = new AvatarDrive();
  const tts = fakeTts();
  const fetchImpl = dialogFetch(()=>sseResponse([delta('[['),delta('smi'),delta('le]]'),delta('Hi there.')]));
  const {cascade,played}=setup({avatar,tts,dialog:{fetchImpl}});
  cascade.beginSession({sessionId:'s'});
  avatar.poll(true);
  cascade.onTranscript({userId:'20',text:'Hi'});
  await cascade.drain();
  assert.match(fetchImpl.requests[0].body.messages[0].content,/VTuber/);
  assert.deepEqual(tts.texts,['Hi there.']);
  assert.equal(cascade.history.at(-1).content,'Hi there.');
  assert.equal(avatar.poll(true).gesture,null);
  played[0].onFirstPlayout();
  assert.equal(avatar.poll(true).gesture,'smile');
  cascade.endSession();
});

test('live timing records memory retrieval, the first token, TTS and the first queued frame', async () => {
  let time=100,playout;
  const {cascade}=setup({
    now:()=>time,
    brain:{async retrieve(){time=120;return [];}},
    dialog:{fetchImpl:dialogFetch(()=>{time=150;return sseResponse([delta('Hello'),()=>{time=165;},delta('.')]);})},
    tts:{sampleRate:24000,async *synthesize(){time=180;yield Buffer.alloc(960,1);}},
    play:async(_,meta)=>{playout=meta.onFirstPlayout;},
  });
  assert.equal(cascade.liveTiming(),null);
  cascade.beginSession({sessionId:'s'});cascade.onTranscript({userId:'20',text:'private words'});
  await cascade.drain();
  assert.deepEqual(cascade.liveTiming(),{turnId:1,phase:'generated',transcriptToTurnMs:0,brainLookupMs:20,transcriptToFirstTokenMs:50,transcriptToTtsStartMs:65,transcriptToFirstTtsMs:80,transcriptToFirstPlayoutMs:null,audioReceiveToTranscriptMs:null});
  time=210;playout();assert.equal(cascade.liveTiming().transcriptToFirstPlayoutMs,110);assert.equal(cascade.liveTiming().phase,'output');
  time=240;playout();assert.equal(cascade.liveTiming().transcriptToFirstPlayoutMs,110);
  assert.ok(!JSON.stringify(cascade.liveTiming()).includes('private words'));
});

test('live timing preserves a measured audio arrival estimate without exposing transcript text', async () => {
  const {cascade}=setup();cascade.beginSession({sessionId:'s'});
  cascade.onTranscript({userId:'20',text:'private words',audioEndToTranscriptMs:245});await cascade.drain();
  assert.equal(cascade.liveTiming().audioReceiveToTranscriptMs,245);
  assert.ok(!JSON.stringify(cascade.liveTiming()).includes('private words'));
});

test('a direct memory reply waits for confirmation and uses a fresh Brain lookup', async () => {
  const fetch = dialogFetch(()=>reply('Ich prüfe das.'));
  const tts = fakeTts();
  const text = 'Wann öffnet meine Werkstatt am 12. April?';
  let reads = 0;
  const {cascade,played} = setup({
    language:()=> 'de',draftDialog:()=>true,savedClock:()=>true,tts,dialog:{fetchImpl:fetch},
    brain:{async retrieve(args,options){
      assert.equal(options.savedClock,true);
      assert.equal(args.scope,'10:20');
      return {memories:[],directReply:++reads===1?'Um 8 Uhr.':'Um 9 Uhr.'};
    }},
  });
  cascade.beginSession({sessionId:'s',ownerId:'20'});
  cascade.onCandidate({userId:'20',streamId:'stream',key:'end',text});
  await cascade.dialogDraft.run;
  assert.deepEqual(tts.texts,[]);
  assert.deepEqual(cascade.history,[]);
  cascade.onTranscript({userId:'20',streamId:'stream',asrDraftKey:'end',text});
  await cascade.drain();
  assert.equal(reads,2);
  assert.deepEqual(fetch.requests,[]);
  assert.deepEqual(tts.texts,['Um 9 Uhr.']);
  assert.equal(played.length,1);
  assert.equal(cascade.history.at(-1)?.content,'Um 9 Uhr.');
});

test('verified answers are synthesized separately only after confirmation', async () => {
  const fetch = dialogFetch(()=>reply('Ich prüfe das.'));
  const tts = fakeTts();
  const text = 'Wann öffnet meine Werkstatt am 12. April? Wie heißt meine Schwester?';
  let reads = 0;
  const {cascade,played} = setup({
    language:()=> 'de',draftDialog:()=>true,savedClock:()=>true,savedFacts:()=>true,
    sentenceLimit:1,tts,dialog:{fetchImpl:fetch},
    brain:{async retrieve(){
      return {memories:[],directReply:++reads===1?'Um 8 Uhr 30.\nMai.':'Um 9 Uhr 12.\nMai.'};
    }},
  });
  cascade.beginSession({sessionId:'s',ownerId:'20'});
  cascade.onCandidate({userId:'20',streamId:'stream',key:'end',text});
  await cascade.dialogDraft.run;
  assert.deepEqual(tts.texts,[]);
  cascade.onTranscript({userId:'20',streamId:'stream',asrDraftKey:'end',text});
  await cascade.drain();
  assert.equal(reads,2);
  assert.deepEqual(fetch.requests,[]);
  assert.deepEqual(tts.texts,['Um 9 Uhr 12.','Mai.']);
  assert.equal(played.length,2);
  assert.equal(cascade.history.at(-1)?.content,'Um 9 Uhr 12. Mai.');
});

test('a listener joining before confirmation discards the direct memory reply', async () => {
  const fetch = dialogFetch(()=>reply('Ich prüfe das.'));
  const tts = fakeTts();
  let audience = [{id:'20',name:'Alex'}];
  const text = 'Wann öffnet meine Werkstatt am 12. April?';
  const {cascade} = setup({
    language:()=> 'de',draftDialog:()=>true,savedClock:()=>true,audience:()=>audience,tts,dialog:{fetchImpl:fetch},
    brain:{async retrieve(_args,{savedClock}){
      return {memories:[],...(savedClock?{directReply:'Um 8 Uhr.'}:{})};
    }},
  });
  cascade.beginSession({sessionId:'s',ownerId:'20'});
  cascade.onCandidate({userId:'20',streamId:'stream',key:'end',text});
  await cascade.dialogDraft.run;
  audience = [...audience,{id:'30',name:'Sam'}];
  cascade.audienceChanged();
  cascade.onTranscript({userId:'20',streamId:'stream',asrDraftKey:'end',text});
  await cascade.drain();
  assert.equal(fetch.requests.length,1);
  assert.deepEqual(tts.texts,['Ich prüfe das.']);
});

test('the Cascade lookup deadline aborts Brain work and dialogue can continue', async () => {
  const fetch = dialogFetch(()=>reply('Ich prüfe das.'));
  let lookup;
  const {cascade} = setup({retrievalTimeoutMs:10,dialog:{fetchImpl:fetch},brain:{retrieve(_args,{signal}){
    lookup=signal;
    return new Promise((_,reject)=>signal.addEventListener('abort',()=>reject(signal.reason),{once:true}));
  }}});
  cascade.beginSession({sessionId:'s',ownerId:'20'});
  cascade.onTranscript({userId:'20',text:'Question'});
  await waitFor(()=>lookup?.aborted);
  await cascade.drain();
  assert.match(lookup.reason.message,/timed out/);
  assert.equal(fetch.requests.length,1);
});

test('interrupted or older turns cannot receive a later playout timestamp', async () => {
  let now=100;const gate=deferred(),callbacks=[];
  const {cascade}=setup({now:()=>now,play:async(_,meta)=>{callbacks.push(meta.onFirstPlayout);await gate.promise;}});
  cascade.beginSession({sessionId:'s'});cascade.onTranscript({userId:'20',text:'one'});
  await waitFor(()=>callbacks.length===1);cascade.onSpeechStart('20');assert.equal(cascade.liveTiming().phase,'interrupted');
  now=200;callbacks[0]();assert.equal(cascade.liveTiming().transcriptToFirstPlayoutMs,null);
  gate.resolve();await cascade.drain();
  cascade.onTranscript({userId:'20',text:'two'});await cascade.drain();
  assert.equal(cascade.liveTiming().turnId,2);now=300;callbacks[0]();assert.equal(cascade.liveTiming().transcriptToFirstPlayoutMs,null);
  callbacks[1]();assert.equal(cascade.liveTiming().transcriptToFirstPlayoutMs,100);
});

test('an adjacent segment can recover an unheard fragment without changing Brain ingestion', async () => {
  const gate = deferred();
  const brain = fakeBrain();
  const fetch = dialogFetch(async (_body, index) => {
    if (index === 0) await gate.promise;
    return reply('Your bicycle is purple.');
  });
  const {cascade} = setup({brain, mergeContinuations:segment=>segment.continuationProfile, dialog:{fetchImpl:fetch}});
  cascade.beginSession({sessionId:'solo',ownerId:'20'});
  const timing = {userId:'20',streamId:'mic-a',timeQuality:'arrival_estimate',continuationProfile:true};
  cascade.onTranscript({...timing,seq:1,startedAt:100,endedAt:800,text:'What color is'});
  await waitFor(()=>fetch.requests.length===1);
  cascade.onSpeechStart('20');
  const next = cascade.onTranscript({...timing,seq:2,startedAt:1410,endedAt:2000,text:'my bicycle?'});
  assert.equal(next.joined,true);
  assert.equal(fetch.requests[0].signal.aborted,true);
  gate.resolve();
  await cascade.drain();

  assert.deepEqual(brain.ingests.map(segment=>segment.text),['What color is','my bicycle?']);
  assert.equal(brain.calls.at(-1).query,'What color is my bicycle?');
  assert.match(fetch.requests[1].body.messages.at(-1).content,/What color is my bicycle\?/);
});

test('long Cohere speech can rejoin across a wider pause only while the first reply is unheard', async () => {
  for (const {duration, item, gap, heard, joined} of [
    {duration:2600,item:'a',gap:1500,heard:false,joined:true},
    {duration:2300,item:'a',gap:1500,heard:false,joined:false},
    {duration:2600,item:null,gap:1500,heard:false,joined:false},
    {duration:2600,item:'a',gap:1601,heard:false,joined:false},
    {duration:2600,item:'a',gap:1500,heard:true,joined:false},
  ]) {
    const gate = deferred();
    const audible = deferred();
    const brain = fakeBrain();
    const fetch = dialogFetch(async (_body,index) => {
      if (index === 0 && !heard) await gate.promise;
      return reply(index === 0 ? 'Earlier answer.' : 'Final answer.');
    });
    const {cascade} = setup({brain,mergeContinuations:true,dialog:{fetchImpl:fetch},
      async play(_pcm,{onFirstPlayout}) {
        if (heard) { onFirstPlayout?.(); audible.resolve(); await gate.promise; }
      }});
    cascade.beginSession({sessionId:'solo',ownerId:'20'});
    const timing = {userId:'20',streamId:'mic-a',timeQuality:'arrival_estimate'};
    cascade.onTranscript({...timing,seq:1,asrItemId:item,startedAt:0,endedAt:duration,
      asrAudioDurationMs:duration,audioEndToTranscriptMs:1000,text:'What color is'});
    if (heard) await audible.promise;
    else await waitFor(()=>fetch.requests.length===1);
    cascade.onSpeechStart('20');
    const next = cascade.onTranscript({...timing,seq:2,asrItemId:item && 'b',
      startedAt:duration+gap,endedAt:duration+gap+500,audioEndToTranscriptMs:1000,text:'my bicycle?'});
    gate.resolve();
    await cascade.drain();
    assert.equal(next.joined === true, joined, JSON.stringify({duration,item,gap,heard}));
    assert.equal(brain.calls.at(-1).query, joined ? 'What color is my bicycle?' : 'my bicycle?');
  }
});

test('a late final holds a long Cohere fragment only for the already detected continuation', async () => {
  const brain = fakeBrain();
  const {cascade} = setup({brain,mergeContinuations:true});
  cascade.beginSession({sessionId:'solo',ownerId:'20'});
  const timing = {userId:'20',streamId:'mic-a',timeQuality:'arrival_estimate'};
  const old = cascade.onTranscript({...timing,asrItemId:'a',seq:1,startedAt:0,endedAt:2600,
    followingSpeech:{id:'b',gapMs:1500},text:'What color is'});
  assert.equal(old.deferred,true);
  assert.equal(brain.calls.length,0);
  const next = cascade.onTranscript({...timing,asrItemId:'b',seq:2,startedAt:4100,endedAt:4900,
    audioEndToTranscriptMs:1000,text:'my bicycle?'});
  assert.equal(next.joined,true);
  await cascade.drain();
  assert.deepEqual(brain.calls.map(call=>call.query),['What color is my bicycle?']);
});

test('a continuation draft is reused only when the joined transcript still matches', async () => {
  for (const corrected of [false,true]) {
    const first = deferred();
    const brain = fakeBrain();
    const fetch = dialogFetch(async (body,index) => {
      if (index === 0) await first.promise;
      const prompt = body.messages.at(-1).content;
      return reply(prompt.includes('my bicycle?') ? 'Your bicycle is purple.'
        : prompt.includes('my helmet?') ? 'Your helmet is orange.' : 'Discard this.');
    });
    const {cascade,played} = setup({brain,mergeContinuations:true,draftDialog:()=>true,dialog:{fetchImpl:fetch}});
    cascade.beginSession({sessionId:'solo',ownerId:'20'});
    const timing = {userId:'20',streamId:'mic-a',timeQuality:'arrival_estimate'};
    cascade.onTranscript({...timing,seq:1,asrItemId:'a',asrDraftKey:'0:2600',
      startedAt:0,endedAt:2600,asrAudioDurationMs:2600,text:'What color is'});
    await waitFor(()=>fetch.requests.length===1);
    cascade.onSpeechStart('20');
    assert.equal(fetch.requests[0].signal.aborted,true);
    first.resolve();
    await cascade.drain();

    cascade.onCandidate({...timing,key:'4000:4550',text:'my bicycle?'});
    assert.ok(cascade.dialogDraft);
    await cascade.dialogDraft.run;
    assert.equal(fetch.requests.length,2);
    assert.equal(played.length,0);

    const next = cascade.onTranscript({...timing,seq:2,asrItemId:'b',asrDraftKey:'4000:4550',
      startedAt:4000,endedAt:4550,audioEndToTranscriptMs:1000,text:corrected?'my helmet?':'my bicycle?'});
    assert.equal(next.joined,true);
    await cascade.drain();
    assert.equal(fetch.requests.length,corrected?3:2);
    assert.equal(cascade.history.at(-1).content,corrected?'Your helmet is orange.':'Your bicycle is purple.');
    assert.equal(played.length,1);
    assert.equal(brain.ingests.length,2);
  }
});

test('a draft for an unheard fragment is discarded if its candidate confirms outside the allowed gap', async () => {
  const first = deferred();
  const fetch = dialogFetch(async (_body,index) => {
    if(index===0)await first.promise;
    return reply(index===1?'Draft answer.':'Final answer.');
  });
  const {cascade,played}=setup({mergeContinuations:true,draftDialog:()=>true,dialog:{fetchImpl:fetch}});
  cascade.beginSession({sessionId:'solo',ownerId:'20'});
  const timing = {userId:'20',streamId:'mic-a',timeQuality:'arrival_estimate'};
  cascade.onTranscript({...timing,seq:1,asrItemId:'a',asrDraftKey:'0:2600',
    startedAt:0,endedAt:2600,asrAudioDurationMs:2600,text:'Unfinished opening.'});
  await waitFor(()=>fetch.requests.length===1);
  cascade.onSpeechStart('20');
  first.resolve();
  await cascade.drain();
  cascade.onCandidate({...timing,key:'4201:4800',text:'Later question.'});
  assert.equal(cascade.dialogDraft,null);
  cascade.onCandidate({...timing,key:'4000:4800',text:'Later question.'});
  assert.ok(cascade.dialogDraft);
  await cascade.dialogDraft.run;
  const final=cascade.onTranscript({...timing,seq:2,asrItemId:'b',asrDraftKey:'4000:4800',
    startedAt:4400,endedAt:5200,text:'Later question.'});
  assert.equal(final.joined,undefined);
  await cascade.drain();
  assert.equal(fetch.requests.length,3);
  assert.equal(cascade.history.at(-1).content,'Final answer.');
  assert.equal(played.length,1);
});

test('a late final waits for the already started fragment and keeps both pieces', async () => {
  const brain=fakeBrain();
  const fetch=dialogFetch(()=>reply('Your bicycle is purple.'));
  const {cascade,played}=setup({brain,mergeContinuations:segment=>segment.continuationProfile,dialog:{fetchImpl:fetch}});
  cascade.beginSession({sessionId:'solo',ownerId:'20'});
  const timing={userId:'20',streamId:'mic-a',timeQuality:'arrival_estimate',continuationProfile:true};
  cascade.onSpeechStart('20');
  const old=cascade.onTranscript({...timing,asrItemId:'a',seq:1,startedAt:100,endedAt:800,
    followingSpeech:{id:'b',gapMs:500},text:'What color is'});
  assert.equal(old.deferred,true);
  await cascade.drain();
  assert.equal(fetch.requests.length,0);
  assert.equal(played.length,0);
  const next=cascade.onTranscript({...timing,asrItemId:'b',seq:2,startedAt:1300,endedAt:2000,text:'my bicycle?'});
  assert.equal(next.joined,true);
  await cascade.drain();
  assert.deepEqual(brain.ingests.map(segment=>segment.text),['What color is','my bicycle?']);
  assert.deepEqual(brain.calls.map(call=>call.query),['What color is my bicycle?']);
  assert.equal(fetch.requests.length,1);
  assert.equal(played.length,1);
});

test('a late final is joined only to the actual next Cohere item', async () => {
  const brain=fakeBrain();
  const {cascade}=setup({brain,mergeContinuations:true});
  cascade.beginSession({sessionId:'solo',ownerId:'20'});
  const timing={userId:'20',streamId:'mic-a',timeQuality:'arrival_estimate'};
  cascade.onTranscript({...timing,asrItemId:'a',seq:1,startedAt:100,endedAt:800,
    followingSpeech:{id:'b',gapMs:500},text:'Earlier question'});
  const next=cascade.onTranscript({...timing,asrItemId:'c',seq:2,startedAt:1300,endedAt:2000,text:'Independent question'});
  assert.equal(next.joined,undefined);
  await cascade.drain();
  assert.deepEqual(brain.calls.map(call=>call.query),['Independent question']);
});

test('a prepared long Cohere reply waits for playback and aborts when speech resumes', async () => {
  const synthReady=deferred();
  const brain=fakeBrain();
  const fetch=dialogFetch((_body,index)=>reply(index===0?'Early reply.':'Your bicycle is purple.'));
  const audio=Buffer.alloc(960);
  const tts={sampleRate:24000,async *synthesize(text){
    yield audio;
    if(text==='Early reply.')synthReady.resolve();
  }};
  const {cascade,played}=setup({brain,tts,draftDialog:()=>true,
    mergeContinuations:segment=>segment.continuationProfile,dialog:{fetchImpl:fetch}});
  cascade.beginSession({sessionId:'solo',ownerId:'20'});
  const timing={userId:'20',streamId:'mic-a',timeQuality:'arrival_estimate',continuationProfile:true};
  const first={...timing,asrItemId:'a',seq:1,startedAt:100,endedAt:3000,audioEndToTranscriptMs:0,text:'What color is'};
  cascade.onCandidate({...first,key:'100:3000'});
  await cascade.dialogDraft.run;
  assert.equal(played.length,0);
  assert.equal(brain.ingests.length,0);
  cascade.onTranscript({...first,asrDraftKey:'100:3000'});
  await synthReady.promise;
  await new Promise(resolve=>setTimeout(resolve,15));
  assert.equal(fetch.requests.length,1);
  assert.equal(played.length,0);

  cascade.onSpeechStart('20');
  const resumedAt=performance.now();
  const next=cascade.onTranscript({...timing,asrItemId:'b',seq:2,startedAt:3650,endedAt:4000,
    audioEndToTranscriptMs:800,text:'my bicycle?'});
  assert.equal(next.joined,true);
  await cascade.drain();
  assert.ok(performance.now()-resumedAt>=85);
  assert.equal(played.length,1);
  assert.deepEqual(brain.calls.map(call=>call.query),['What color is','What color is','What color is my bicycle?']);
});

test('short Cohere turns do not wait for the long-turn playback window', async () => {
  const {cascade,played}=setup();
  cascade.beginSession({sessionId:'solo',ownerId:'20'});
  cascade.onTranscript({userId:'20',streamId:'mic-a',asrItemId:'a',timeQuality:'arrival_estimate',
    startedAt:100,endedAt:1100,audioEndToTranscriptMs:0,text:'Hallo.'});
  await waitFor(()=>played.length===1,400);
  await cascade.drain();
});

test('Cohere uses sample duration at the long-turn limit even when estimated arrival times straddle it', async () => {
  for (const [asrAudioDurationMs, arrivalSpan, wait] of [[2390,2410,false],[2400,2380,true]]) {
    const ready = deferred();
    const tts = {sampleRate:24000, async *synthesize() { ready.resolve(); yield Buffer.alloc(960,1); }};
    const {cascade,played} = setup({tts});
    cascade.beginSession({sessionId:'solo',ownerId:'20'});
    cascade.onTranscript({userId:'20',streamId:'mic-a',asrItemId:'a',timeQuality:'arrival_estimate',
      startedAt:100,endedAt:100+arrivalSpan,asrAudioDurationMs,audioEndToTranscriptMs:0,text:'Hallo.'});
    await ready.promise;
    if (wait) {
      await new Promise(resolve=>setImmediate(resolve));
      assert.equal(played.length,0);
      cascade.onSpeechStart('20');
    } else await waitFor(()=>played.length===1,150);
    await cascade.drain();
  }
});

test('an empty expected fragment releases the held text only in the same scope', async () => {
  for(const scopeChanged of [false,true]){
    const brain=fakeBrain();
    let scope='10:20';
    const {cascade}=setup({brain,scopeFor:()=>scope,mergeContinuations:true});
    cascade.beginSession({sessionId:'solo',ownerId:'20'});
    const timing={userId:'20',streamId:'mic-a',timeQuality:'arrival_estimate'};
    cascade.onTranscript({...timing,asrItemId:'a',seq:1,startedAt:100,endedAt:800,
      followingSpeech:{id:'b',gapMs:550},text:'What color is my bicycle?'});
    if(scopeChanged)scope='11:20';
    cascade.onTranscript({...timing,asrItemId:'b',seq:2,startedAt:1350,endedAt:1510,text:''});
    await cascade.drain();
    assert.deepEqual(brain.ingests.map(segment=>segment.text),['What color is my bicycle?']);
    assert.deepEqual(brain.calls.map(call=>call.query),scopeChanged?[]:['What color is my bicycle?']);
  }
});

test('continuation respects playback, stream, audience and the active ASR profile', async () => {
  for (const boundary of ['heard','stream','audience','profile']) {
    const gate = deferred();
    const brain = fakeBrain();
    const fetch = dialogFetch(async (_body, index) => {
      if (index === 0 && boundary!=='heard') await gate.promise;
      return reply('Okay.');
    });
    let audiences = [{id:'20',name:'Alex'}];
    let played = false;
    const {cascade} = setup({brain, mergeContinuations:segment=>segment.continuationProfile, audience:()=>audiences,
      dialog:{fetchImpl:fetch}, play:async (_pcm, meta)=>{
        if (boundary==='heard' && !played) {
          meta.onFirstPlayout();
          played = true;
          await gate.promise;
        }
      }});
    cascade.beginSession({sessionId:'solo',ownerId:'20'});
    const timing = {userId:'20',streamId:'mic-a',timeQuality:'arrival_estimate',continuationProfile:true};
    cascade.onTranscript({...timing,seq:1,startedAt:100,endedAt:800,text:'Earlier fragment'});
    await waitFor(()=>boundary==='heard' ? played : fetch.requests.length===1);
    cascade.onSpeechStart('20');
    cascade.onTranscript({...timing,streamId:boundary==='stream'?'mic-b':'mic-a',
      continuationProfile:boundary!=='profile',seq:2,startedAt:1300,endedAt:2000,text:'Continue.'});
    if (boundary==='audience') audiences = [...audiences,{id:'30',name:'Sam'}];
    gate.resolve();
    await cascade.drain();
    assert.equal(brain.calls.at(-1).query,'Continue.',boundary);
  }
});

test('a finalized transcript runs retrieval -> dialogue -> sentence TTS for its speaker', async () => {
  const brain = fakeBrain();
  const tts = fakeTts();
  const fetch = dialogFetch(() => reply('Sure. You like coffee.'));
  const { cascade, played } = setup({ brain, tts, dialog: { fetchImpl: fetch }, personality: async ({ name }) => `You are Haru, talking with ${name}.` });
  cascade.beginSession({ sessionId: 'call-1', guildId: '10', ownerId: '20' });
  const queued = cascade.onTranscript({ userId: '20', name: 'Alex', text: 'What coffee do I like?', at: 5, externalId: 'e1' });
  assert.equal(queued.queued, true);
  assert.equal(fetch.requests.length, 0, 'the audio path is not blocked by model work');
  await cascade.drain();
  assert.equal(brain.calls.length, 1);
  assert.equal(brain.calls[0].scope, '10:20');
  assert.deepEqual(brain.calls[0].users, ['20']);
  assert.equal(brain.calls[0].query, 'What coffee do I like?');
  const messages = fetch.requests[0].body.messages;
  assert.match(messages[0].content, /talking with Alex/);
  assert.match(messages[0].content, /likes: coffee/);
  assert.match(messages.at(-1).content, /^Alex: What coffee/);
  assert.deepEqual(fetch.requests[0].body.chat_template_kwargs, { enable_thinking: false });
  assert.deepEqual(tts.texts, ['Sure.', 'You like coffee.']);
  assert.ok(played.length >= 1);
  assert.equal(played[0].speaker, '20');
  assert.equal(brain.ingests.length, 1);
  assert.equal(brain.ingests[0].externalId, 'e1');
  assert.equal(brain.ingests[0].scope, '10:20');
  assert.equal(brain.ingests[0].session, 'call-1');
});

test('the audio setting reaches synthesis but the latest utterance sets the reply language', async () => {
  let spokenLanguage;
  const fetch=dialogFetch(()=>reply('Guten Tag.'));
  const tts={sampleRate:24000,async *synthesize(_text,{language}){spokenLanguage=language;yield Buffer.from([1,0]);}};
  const {cascade}=setup({dialog:{fetchImpl:fetch},tts,language:()=> 'de'});
  cascade.beginSession({sessionId:'c'});cascade.onTranscript({userId:'20',text:'Hallo'});await cascade.drain();
  const system=fetch.requests[0].body.messages[0].content;
  assert.match(system,/latest utterance/);assert.doesNotMatch(system,/Reply in (German|English)\./);
  assert.equal(spokenLanguage,'de');
});

test('a reusable dialog prefix keeps prior saved facts out of the conversation history', async () => {
  let audience = [{id:'20', name:'Alex'}];
  const fetch = dialogFetch(() => reply('I see.'));
  const brain = fakeBrain(({query}) => {
    if (query === 'First question') return [{value:'PRIVATE-OLD'}];
    if (query === 'Second question') return [{value:'PRIVATE-NEW'}];
    return [];
  });
  const { cascade } = setup({ brain, reuseDialogContext: () => true, audience: () => audience, dialog:{fetchImpl:fetch} });
  cascade.beginSession({sessionId:'c',ownerId:'20'});
  cascade.onTranscript({userId:'20',name:'Alex',text:'First question'});
  await cascade.drain();
  cascade.onTranscript({userId:'20',name:'Alex',text:'Second question'});
  await cascade.drain();
  const [first, second] = fetch.requests.map(request => request.body.messages);
  assert.equal(first[0].content, second[0].content);
  assert.match(first.at(-1).content, /PRIVATE-OLD/);
  assert.equal(second[1].content, 'Alex: First question');
  assert.doesNotMatch(JSON.stringify(second), /PRIVATE-OLD/);
  assert.match(second.at(-1).content, /PRIVATE-NEW/);

  audience = [{id:'30',name:'Sam'}];
  cascade.audienceChanged();
  cascade.onTranscript({userId:'30',name:'Sam',text:'New audience'});
  await cascade.drain();
  const third = fetch.requests.at(-1).body.messages;
  assert.equal(third.length, 2);
  assert.equal(third[1].content, 'Sam: New audience');
});

test('the dialogue prompt sends each identical memory once and keeps competing details', async () => {
  const brain = fakeBrain(() => [
    {value:'Die Reparatur kostet 70 Euro.'},
    {value:'Die Reparatur   kostet 70 Euro.'},
    {value:'Die Reparatur kostet 90 Euro.'},
    {value:'Die Reparatur kostet 70 Euro.'},
  ]);
  const fetchImpl = dialogFetch(() => reply('Dazu habe ich unterschiedliche Preisangaben.'));
  const {cascade} = setup({brain, reuseDialogContext:()=>true, dialog:{fetchImpl}});
  cascade.beginSession({sessionId:'solo',ownerId:'20'});
  cascade.onTranscript({userId:'20',name:'Alex',text:'Was kostet die Reparatur?'});
  await cascade.drain();

  const content = fetchImpl.requests[0].body.messages.at(-1).content;
  const [context, question] = content.split('\n\n');
  assert.equal(context, 'Saved facts from the caller: ["Die Reparatur kostet 70 Euro.","Die Reparatur kostet 90 Euro."]');
  assert.equal(question, 'Alex: Was kostet die Reparatur?');
});

test('speech-start prefill caches the spoken history once without copying saved facts', async () => {
  const brain = fakeBrain(() => [{value:'SAVED-ONLY'}]);
  const fetch = dialogFetch(body => body.stream ? reply('Your bicycle is purple.') : new Response('{"choices":[]}'));
  const {cascade,played} = setup({brain, reuseDialogContext:()=>true, dialog:{fetchImpl:fetch}});
  cascade.beginSession({sessionId:'solo',ownerId:'20'});
  cascade.onTranscript({userId:'20',name:'Alex',text:'My bike'});
  await cascade.drain();

  cascade.onSpeechStart('20');
  cascade.onSpeechStart('20');
  await waitFor(()=>fetch.requests.length===2);
  const prefill=fetch.requests[1].body;
  assert.equal(prefill.stream,false);
  assert.equal(prefill.max_tokens,1);
  assert.deepEqual(prefill.messages.slice(1),[
    {role:'user',content:'Alex: My bike'},
    {role:'assistant',content:'Your bicycle is purple.'},
    {role:'user',content:'Hello.'},
  ]);
  assert.equal(JSON.stringify(prefill).includes('SAVED-ONLY'),false);
  assert.equal(played.length,1);
  assert.equal(brain.calls.length,1);
  assert.equal(brain.ingests.length,1);
  assert.equal(cascade.history.length,2);
});

test('a finalized transcript or changed audience cancels any in-flight history prefill', async () => {
  for (const changeAudience of [false,true]) {
    const prefill=deferred();
    const fetch=dialogFetch(body=>body.stream ? reply('I see.') : prefill.promise);
    let audience=[{id:'20',name:'Alex'}];
    const {cascade}=setup({reuseDialogContext:()=>true,audience:()=>audience,dialog:{fetchImpl:fetch}});
    cascade.beginSession({sessionId:'solo',ownerId:'20'});
    cascade.onTranscript({userId:'20',text:'First message.'});
    await cascade.drain();
    cascade.onSpeechStart('20');
    await waitFor(()=>fetch.requests.length===2);
    assert.equal(fetch.requests[1].signal.aborted,false);
    if(changeAudience) {
      audience=[{id:'21',name:'Sam'}];
      cascade.audienceChanged();
      cascade.onSpeechStart('20');
    } else {
      cascade.onTranscript({userId:'20',text:'Second message.'});
    }
    assert.equal(fetch.requests[1].signal.aborted,true);
    prefill.resolve(new Response('{"choices":[]}'));
    await cascade.drain();
    assert.equal(fetch.requests.length,changeAudience ? 2 : 3);
    if(!changeAudience)assert.equal(fetch.requests[2].body.stream,true);
  }
});

test('group speech does not start a conversation-history prefill', async () => {
  const fetch=dialogFetch(()=>reply('I see.'));
  const {cascade}=setup({reuseDialogContext:()=>true,dialog:{fetchImpl:fetch}});
  cascade.beginSession({sessionId:'group',ownerId:'20',group:true});
  cascade.onTranscript({userId:'20',text:'A group message.'});
  await cascade.drain();
  cascade.onSpeechStart('20');
  await new Promise(resolve=>setImmediate(resolve));
  assert.equal(fetch.requests.length,1);
});

test('dialog prewarm uses the real system prefix without retrieving or recording saved facts', async () => {
  let audience = [{id:'20', name:'Alex'}];
  const fetch = dialogFetch(body => body.stream ? reply('Your bike is purple.') : new Response('{"choices":[]}'));
  const brain = fakeBrain(() => [{value:'Your bike is purple.'}]);
  const { cascade, played } = setup({
    brain, reuseDialogContext: () => true, audience: () => audience,
    personality: () => 'You are Kiku.', dialog:{fetchImpl:fetch},
  });
  const caller = {scope:'10:20',userId:'20',name:'Alex'};
  audience.push({id:'30',name:'Guest'});
  assert.equal(await cascade.prepareDialogContext(caller), false);
  assert.equal(fetch.requests.length, 0);
  audience = [audience[0]];
  assert.equal(await cascade.prepareDialogContext(caller), true);
  assert.equal(brain.calls.length, 0);
  assert.equal(cascade.history.length, 0);
  assert.equal(played.length, 0);
  assert.equal(fetch.requests[0].body.max_tokens, 1);
  assert.deepEqual(fetch.requests[0].body.messages[1], {role:'user',content:'Hello.'});

  cascade.beginSession({sessionId:'c',ownerId:'20'});
  cascade.onTranscript({userId:'20',name:'Alex',text:'What color is my bike?'});
  await cascade.drain();
  assert.deepEqual(fetch.requests[1].body.messages[0], fetch.requests[0].body.messages[0]);
  assert.match(fetch.requests[1].body.messages.at(-1).content, /Your bike is purple/);
});

test('a matching Cohere candidate starts local dialogue but waits for the final before ingest and playback', async () => {
  const brain = fakeBrain();
  const tts = fakeTts();
  const progress = 'data: {"prompt_progress":{"processed":6,"total":12},"choices":[{"delta":{}}]}\n\n';
  const fetchImpl = dialogFetch(() => sseResponse([progress, delta('Your bicycle is purple.')]));
  const {cascade, played} = setup({brain, tts, dialog:{fetchImpl,draftProgress:true}, draftDialog:()=>true});
  cascade.beginSession({sessionId:'call', ownerId:'20'});
  const candidate = {userId:'20', name:'Alex', streamId:'worker', key:'100:800', text:'What color is my bicycle?'};
  cascade.onCandidate(candidate);
  await cascade.dialogDraft.run;
  assert.equal(fetchImpl.requests.length, 1);
  assert.equal(fetchImpl.requests[0].body.return_progress,true);
  assert.equal(brain.ingests.length, 0);
  assert.deepEqual(tts.texts, []);
  assert.deepEqual(played, []);
  assert.deepEqual(cascade.history, []);

  cascade.onTranscript({...candidate, asrDraftKey:candidate.key});
  await cascade.drain();
  assert.equal(fetchImpl.requests.length, 1);
  assert.equal(brain.ingests.length, 1);
  assert.equal(played.length, 1);
  assert.deepEqual(tts.texts, ['Your bicycle is purple.']);
  assert.equal(cascade.dialogDraft, null);
});

test('a changed prompt or region and a revoked candidate all use confirmed dialogue', async () => {
  for (const reason of ['prompt', 'region', 'revoked']) {
    let value = 'purple';
    const brain = fakeBrain(() => [{value}]);
    const fetchImpl = dialogFetch((_, index) => reply(index === 0 ? 'Draft answer.' : 'Final answer.'));
    const tts = fakeTts();
    const {cascade} = setup({brain, tts, dialog:{fetchImpl,draftProgress:true}, draftDialog:()=>true});
    cascade.beginSession({sessionId:'call', ownerId:'20'});
    const candidate = {userId:'20', name:'Alex', streamId:'worker', key:'100:800', text:'What color is my bicycle?'};
    cascade.onCandidate(candidate);
    await cascade.dialogDraft.run;
    if (reason === 'prompt') value = 'blue';
    if (reason === 'revoked') cascade.onCandidate({...candidate, text:''});
    cascade.onTranscript({...candidate, asrDraftKey:reason === 'region' ? '100:900' : candidate.key});
    await cascade.drain();
    assert.equal(fetchImpl.requests.length, 2, reason);
    assert.equal(fetchImpl.requests[0].body.return_progress,true);
    assert.equal(fetchImpl.requests[1].body.return_progress,undefined);
    assert.deepEqual(tts.texts, ['Final answer.'], reason);
    assert.equal(cascade.dialogDraft, null, reason);
  }
});

test('a changed audience aborts pending local dialogue without playing or ingesting the candidate', async () => {
  const hold = deferred();
  let audience = [{id:'20', name:'Alex'}];
  const brain = fakeBrain();
  const fetchImpl = dialogFetch(() => sseResponse([() => hold.promise, delta('Draft answer.')]));
  const {cascade, played} = setup({brain, dialog:{fetchImpl}, audience:()=>audience, draftDialog:()=>true});
  cascade.beginSession({sessionId:'call', ownerId:'20'});
  const candidate = {userId:'20', name:'Alex', streamId:'worker', key:'100:800', text:'What color is my bicycle?'};
  cascade.onCandidate(candidate);
  const draft = cascade.dialogDraft;
  await waitFor(() => fetchImpl.requests.length === 1);
  audience = [...audience, {id:'21', name:'Sam'}];
  cascade.audienceChanged();
  assert.equal(fetchImpl.requests[0].signal.aborted, true);
  hold.resolve();
  await draft.run;
  cascade.onCandidate(candidate);
  assert.equal(cascade.dialogDraft, null);
  assert.equal(brain.ingests.length, 0);
  assert.deepEqual(played, []);
});

test('a streamed reply preserves UTF-8 characters split across response chunks', async () => {
  const expected = 'Du fährst mit der Straßenbahn.';
  const bytes = Buffer.from(delta(expected));
  const boundary = bytes.indexOf(Buffer.from('ß')) + 1;
  const tts = fakeTts();
  const { cascade } = setup({ tts, dialog: { fetchImpl: async () => ({
    ok: true,
    headers: { get: () => 'text/event-stream' },
    body: [bytes.subarray(0, boundary), bytes.subarray(boundary)],
  }) } });
  cascade.beginSession({ sessionId: 'c' });
  cascade.onTranscript({ userId: '20', text: 'Wie komme ich zur Arbeit?' });
  await cascade.drain();
  assert.deepEqual(tts.texts, [expected]);
});

test('the next sentence is synthesized while the first is still playing', async () => {
  const gate=deferred(),synthesized=[],played=[];
  const tts={sampleRate:24000,async *synthesize(text){synthesized.push(text);yield Buffer.from([synthesized.length,0]);}};
  const {cascade}=setup({tts,dialog:{fetchImpl:dialogFetch(()=>reply('First sentence. Second sentence.'))},play:async pcm=>{played.push(pcm[0]);if(played.length===1)await gate.promise;}});
  cascade.beginSession({sessionId:'c'});cascade.onTranscript({userId:'20',text:'Hi'});
  await waitFor(()=>synthesized.length===2);
  assert.deepEqual(played,[1]);
  gate.resolve();await cascade.drain();
  assert.deepEqual(played,[1,2]);
});

test('barge-in discards buffered lookahead audio', async () => {
  const gate=deferred(),synthesized=[],played=[];
  const tts={sampleRate:24000,async *synthesize(text){synthesized.push(text);yield Buffer.from([synthesized.length,0]);}};
  const {cascade}=setup({tts,dialog:{fetchImpl:dialogFetch(()=>reply('First sentence. Second sentence.'))},play:async pcm=>{played.push(pcm[0]);await gate.promise;}});
  cascade.beginSession({sessionId:'c'});cascade.onTranscript({userId:'20',text:'Hi'});
  await waitFor(()=>synthesized.length===2);
  cascade.onSpeechStart('20');gate.resolve();await cascade.drain();
  assert.deepEqual(played,[1]);
});

test('a speech onset or audience change discards audio after generation finishes', async () => {
  let audioQueued = false;
  const {cascade} = setup({
    play:async (_,meta) => { audioQueued = true; meta.onFirstPlayout?.(); },
    onBargeIn:() => { const hadAudio = audioQueued; audioQueued = false; return hadAudio; },
  });
  cascade.beginSession({sessionId:'c'});
  for (const interrupt of [() => cascade.onSpeechStart('20'), () => cascade.audienceChanged()]) {
    cascade.onTranscript({userId:'20',text:'Hi'});
    await cascade.drain();
    assert.equal(cascade.active,null);
    assert.equal(audioQueued,true);
    interrupt();
    assert.equal(audioQueued,false);
    assert.equal(cascade.liveTiming().phase,'interrupted');
  }
});

test('two speakers keep separate scopes and never see each other memories', async () => {
  const brain = fakeBrain(({ scope }) => (scope === '10:20' ? [{ predicate: 'likes', value: 'coffee' }] : [{ predicate: 'owns', value: 'a cat' }]));
  const fetch = dialogFetch(() => reply('Okay.'));
  const { cascade } = setup({ brain, dialog: { fetchImpl: fetch }, audience: () => [{ id: '20' }, { id: '30' }] });
  cascade.beginSession({ sessionId: 'call-1' });
  cascade.onTranscript({ userId: '20', name: 'Alex', text: 'hi' });
  await cascade.drain();
  cascade.onTranscript({ userId: '30', name: 'Sam', text: 'hello' });
  await cascade.drain();
  assert.equal(brain.calls[0].scope, '10:20');
  assert.equal(brain.calls[1].scope, '10:30');
  assert.match(fetch.requests[0].body.messages[0].content, /coffee/);
  assert.doesNotMatch(fetch.requests[0].body.messages[0].content, /cat/);
  assert.match(fetch.requests[1].body.messages[0].content, /cat/);
  assert.doesNotMatch(fetch.requests[1].body.messages[0].content, /coffee/);
});

test('barge-in aborts the LLM stream, pending TTS and buffered audio', async () => {
  const gate = deferred();
  const fetch = dialogFetch(() => sseResponse([delta('First part. '), () => gate.promise, delta('Second part.')]));
  const tts = fakeTts();
  let cleared = 0;
  const { cascade } = setup({ dialog: { fetchImpl: fetch }, tts, onBargeIn: () => cleared++ });
  cascade.beginSession({ sessionId: 'c' });
  cascade.onTranscript({ userId: '20', name: 'Alex', text: 'go on' });
  await waitFor(() => tts.texts.length === 1);
  cascade.onSpeechStart('20');
  gate.resolve();
  await cascade.drain();
  assert.equal(fetch.requests[0].signal.aborted, true);
  assert.deepEqual(tts.texts, ['First part.']);
  assert.equal(cleared, 1);
});

test('per-speaker queues are bounded and drop the oldest utterances', async () => {
  const gate = deferred();
  const fetch = dialogFetch((body, index) => (index === 0 ? sseResponse([() => gate.promise, delta('First.')]) : reply('Later.')));
  const { cascade } = setup({ dialog: { fetchImpl: fetch }, queueLimit: 3 });
  cascade.beginSession({ sessionId: 'c' });
  cascade.onTranscript({ userId: '20', name: 'A', text: 't1' });
  await waitFor(() => fetch.requests.length === 1);
  for (let i = 2; i <= 6; i++) cascade.onTranscript({ userId: '20', name: 'A', text: 't' + i });
  assert.equal(cascade.speakers.get('20').queue.size, 3);
  gate.resolve();
  await cascade.drain();
  const texts = fetch.requests.map((r) => r.body.messages.at(-1).content);
  assert.deepEqual(texts, ['A: t1', 'A: t4', 'A: t5', 'A: t6']);
});

test('a crashing brain does not kill the call or the answer, and logs once', async () => {
  const logs = [];
  const brain = fakeBrain(() => { throw new Error('brain down'); });
  const tts = fakeTts();
  const { cascade } = setup({ brain, tts, log: (m) => logs.push(m) });
  cascade.beginSession({ sessionId: 'c' });
  cascade.onTranscript({ userId: '20', name: 'Alex', text: 'hello' });
  await cascade.drain();
  assert.ok(tts.texts.length > 0);
  assert.equal(logs.filter((m) => /brain unavailable/i.test(m)).length, 1);
  assert.equal(cascade.enabled, true);
});

test('repeated TTS failures pause the cascade and a new call resets it', async () => {
  const logs = [];
  const { cascade } = setup({ tts: fakeTts({ fail: true }), log: (m) => logs.push(m) });
  cascade.beginSession({ sessionId: 'c' });
  assert.equal(cascade.onTranscript({ userId: '20', text: 'one' }).queued, true);
  await cascade.drain();
  assert.equal(cascade.dead, false);
  for (const text of ['two','three']) { assert.equal(cascade.onTranscript({ userId:'20', text }).queued, true); await cascade.drain(); }
  assert.equal(cascade.dead, true);
  assert.equal(cascade.onTranscript({ userId: '20', text: 'four' }).queued, false);
  assert.equal(logs.filter((m) => /TTS unavailable/i.test(m)).length, 3);
  cascade.resetFailure('dialog');assert.equal(cascade.dead,true,'unrelated model changes do not clear a TTS pause');
  cascade.resetFailure('tts');assert.equal(cascade.dead,false,'changing the failing voice permits an immediate retry');
  cascade.beginSession({ sessionId: 'c2' });
  assert.equal(cascade.dead, false);
});

test('a dialogue failure only fails one turn and repeated failures temporarily pause', async () => {
  const logs = [];
  const fetch = async () => { throw new Error('connect ECONNREFUSED'); };
  const { cascade } = setup({ dialog: { fetchImpl: fetch }, log: (m) => logs.push(m) });
  cascade.beginSession({ sessionId: 'c' });
  cascade.onTranscript({ userId: '20', text: 'hello' });
  await cascade.drain();
  assert.equal(cascade.dead, false);
  for (let i=0;i<2;i++) { cascade.onTranscript({userId:'20',text:'hello again'}); await cascade.drain(); }
  assert.equal(cascade.dead, true);
  assert.equal(logs.filter((m) => /Dialogue model unavailable/i.test(m)).length, 3);
  cascade.disabledUntil = Date.now() - 1;
  assert.equal(cascade.enabled, true);
});

test('a later successful turn recovers from a transient dialogue failure', async () => {
  const fetch = dialogFetch((_, n) => { if (n === 0) throw new Error('timeout'); return reply('Recovered.'); });
  const { cascade, played } = setup({ dialog: { fetchImpl: fetch } });
  cascade.beginSession({ sessionId:'c' });
  cascade.onTranscript({userId:'20',text:'first'}); await cascade.drain();
  assert.equal(cascade.liveTiming().phase,'failed');
  assert.equal(cascade.onTranscript({userId:'20',text:'second'}).queued,true); await cascade.drain();
  assert.ok(played.length > 0);
  assert.equal(cascade.failureCounts.has('dialog'),false);
  assert.equal(cascade.history.length,2,'the failed turn is not stored as a successful exchange');
});

test('German opening clause plays before the rest of the streamed reply', async () => {
  const opening = 'Regelmäßige Pausen helfen beim Lernen,';
  const rest = 'weil du dich danach besser konzentrierst.';
  const more = ['Kurz warten.', 'Dann geht es weiter.'];
  const texts = [], clauseParts = [];
  const tts = {sampleRate:24000, async *synthesize(text, {clausePart}) {
    texts.push(text);
    clauseParts.push(clausePart);
    yield Buffer.alloc(960);
  }};
  const {cascade} = setup({
    tts,
    language: () => 'de',
    splitOpeningClause: () => true,
    sentenceLimit: 2,
    dialog: {fetchImpl:dialogFetch(() => sseResponse([
      delta(opening),
      () => assert.deepEqual(texts, []),
      delta(' weil du'),
      () => waitFor(() => texts.length === 1),
      delta(' dich danach besser konzentrierst. ' + more.join(' ')),
    ]))},
  });
  cascade.beginSession({sessionId:'s'});
  cascade.onTranscript({userId:'20',text:'Warum helfen Pausen?'});
  await cascade.drain();
  const chunks = [opening, rest, ...more];
  assert.deepEqual(texts, chunks);
  assert.deepEqual(clauseParts, ['opening', 'continuation', undefined, undefined]);
  assert.equal(cascade.history.at(-1)?.content, chunks.join(' '));
});

test('German opening clauses can split at an unpunctuated coordination with two explicit subjects', () => {
  const splitter = new SentenceChunker({splitOpeningClause:true});
  assert.deepEqual(splitter.push('  Dein Fahrrad ist violett und dein Lieblingsobst sin'),[]);
  assert.deepEqual(splitter.push('d '),[]);
  assert.deepEqual(splitter.push('K'),['Dein Fahrrad ist violett']);
  assert.deepEqual(splitter.push('irschen.'),['und dein Lieblingsobst sind Kirschen.']);
  assert.deepEqual(splitter.flush(),[]);

  const advice = new SentenceChunker({splitOpeningClause:true});
  assert.deepEqual(advice.push('Dein Lieblingsobst sind Kirschen und du solltest '),[]);
  assert.deepEqual(advice.push('wegen'),['Dein Lieblingsobst sind Kirschen']);

  const controls = [
    ['Dein Fahrrad ist blau und ', 'schwarz.'],
    ['Äpfel und ', 'Wasser sind für dein Picknick eingeplant.'],
    ['Wenn dein Fahrrad violett ist und dein Helm ', 'eine andere Farbe hat, fallen sie auf.'],
  ];
  for (const [prefix, suffix] of controls) {
    const chunker = new SentenceChunker({splitOpeningClause:true});
    assert.deepEqual(chunker.push(prefix),[]);
    assert.deepEqual(chunker.push(suffix),[prefix+suffix]);
    assert.equal(chunker.didSplitOpeningClause,false);
  }
  const ordinary = new SentenceChunker();
  const sentence = 'Dein Fahrrad ist violett und dein Lieblingsobst sind Kirschen.';
  assert.deepEqual(ordinary.push(sentence),[sentence]);
});

test('opening clause waits for adequate context and splits only once', () => {
  const dependent = new SentenceChunker({splitOpeningClause:true});
  assert.deepEqual(dependent.push('Wenn du morgen Zeit hast, und '), []);
  const decimal = new SentenceChunker({splitOpeningClause:true});
  assert.deepEqual(decimal.push('Der Wert liegt bei ungefähr 2,5 Prozent'), []);
  const complete = new SentenceChunker({splitOpeningClause:true});
  const sentence = 'Eine kleine Pause hilft beim Lernen, weil Konzentration nachlässt.';
  assert.deepEqual(complete.push(sentence), [sentence]);
  assert.deepEqual(complete.push('Davon hast du besonders viel, weil du '), []);
  const once = new SentenceChunker({splitOpeningClause:true});
  assert.deepEqual(once.push('Mit kurzen Pausen kannst du leichter lernen, weil du '),
    ['Mit kurzen Pausen kannst du leichter lernen,']);
  assert.deepEqual(once.push('dich danach besser konzentrierst, und das '), []);
  assert.deepEqual(once.push('hilft dir im Alltag.'), ['weil du dich danach besser konzentrierst, und das hilft dir im Alltag.']);
});

test('sentence chunker streams complete sentences, flushes the rest and caps length', () => {
  const chunker = new SentenceChunker({ maxChars: 60 });
  assert.deepEqual(chunker.push('Hello'), []);
  assert.deepEqual(chunker.push(' world. How'), ['Hello world.']);
  assert.deepEqual(chunker.push(' are you'), []);
  assert.deepEqual(chunker.push('?'), ['How are you?']);
  assert.deepEqual(chunker.flush(), []);
  chunker.push('trailing words');
  assert.deepEqual(chunker.flush(), ['trailing words']);
  const long = new SentenceChunker({ maxChars: 40 });
  const pieces = long.push('word '.repeat(20));
  assert.ok(pieces.length >= 1);
  assert.ok(pieces.every((piece) => piece.length <= 41));
});

test('a streamed German date and time stay intact until the first real clause boundary', () => {
  const chunker = new SentenceChunker({language:'de',splitOpeningClause:true});
  assert.deepEqual(chunker.push('Deine Werkstatt am 12.'),[]);
  assert.deepEqual(chunker.push(' Ap'),[]);
  assert.deepEqual(chunker.push('ril öffnet um 8:'),[]);
  assert.deepEqual(chunker.push('30 Uhr, und '),['Deine Werkstatt am 12. April öffnet um 8:30 Uhr,']);
  assert.deepEqual(chunker.push('die Reparatur kostet 70 Euro.'),['und die Reparatur kostet 70 Euro.']);
  assert.deepEqual(chunker.flush(),[]);
});

test('a numeric period waits for a following token or the end of the stream', () => {
  const chunker = new SentenceChunker();
  assert.deepEqual(chunker.push('Pi is about 3.'),[]);
  assert.deepEqual(chunker.push('14. '),[]);
  assert.deepEqual(chunker.push('Use it here.'),['Pi is about 3.14.','Use it here.']);
  assert.deepEqual(chunker.push('It is 5.'),[]);
  assert.deepEqual(chunker.flush(),['It is 5.']);

  const german = new SentenceChunker({language:'de'});
  assert.deepEqual(german.push('Dein Besuch ist am 8. Mai. Dann geht es weiter.'),
    ['Dein Besuch ist am 8. Mai.','Dann geht es weiter.']);
});

test('resampling is a no-op at the same rate and keeps duration at 24 kHz', () => {
  const pcm = Buffer.alloc(22050 * 2);
  assert.equal(resamplePcm16(pcm, 22050, 22050), pcm);
  assert.equal(resamplePcm16(pcm, 22050, 24000).length, 24000 * 2);
  assert.equal(resamplePcm16(Buffer.alloc(0), 22050, 24000).length, 0);
});

test('the async bounded queue drops the oldest entry and wakes its consumer', async () => {
  const queue = new AsyncBoundedQueue(2);
  queue.push('a'); queue.push('b'); queue.push('c');
  assert.equal(queue.dropped, 1);
  assert.equal((await queue.next()).value, 'b');
  assert.equal((await queue.next()).value, 'c');
  const waiting = queue.next();
  queue.push('d');
  assert.equal((await waiting).value, 'd');
  queue.close();
  assert.equal((await queue.next()).done, true);
});

function fakePiper({ fail = false } = {}) {
  const children = [];
  const spawnImpl = (exe, args, options) => {
    const child = new EventEmitter();
    Object.assign(child, { exe, args, options, killed: false });
    child.stdin = new PassThrough();
    child.stdin.received = '';
    child.stdin.on('data', (d) => { child.stdin.received += String(d); });
    child.stdout = new PassThrough();
    child.stderr = new PassThrough();
    child.kill = () => { child.killed = true; };
    children.push(child);
    if (fail) setImmediate(() => { child.stdout.end(); child.emit('error', Object.assign(new Error('spawn piper ENOENT'), { code: 'ENOENT' })); });
    return child;
  };
  spawnImpl.children = children;
  return spawnImpl;
}

test('PiperTts uses the piper1-gpl CLI and streams raw PCM from stdout', async () => {
  const spawnImpl = fakePiper();
  process.env.KIKU_TEST_TOKEN = 'local-test-only';
  const workers = [];
  const tts = new PiperTts({ exe: 'piper.exe', model: 'voice.onnx', config: 'voice.onnx.json', spawnImpl, onWorker:(worker,previous)=>workers.push([worker,previous]), log: () => {} });
  assert.equal(tts.sampleRate, 22050, 'thorsten medium default');
  const chunks = [];
  const run = (async () => { for await (const chunk of tts.synthesize('Hallo Welt')) chunks.push(chunk); })();
  const child = spawnImpl.children[0];
  assert.equal(child.exe, 'piper.exe');
  assert.equal(workers[0][0],child);
  assert.equal(child.options.env.KIKU_TEST_TOKEN, undefined);
  assert.ok(Object.keys(child.options.env).some(k=>k.toLowerCase()==='path'));
  delete process.env.KIKU_TEST_TOKEN;
  assert.deepEqual(child.args, ['-m', 'voice.onnx', '-c', 'voice.onnx.json', '-f', '-', '--output-raw']);
  await new Promise((r) => setImmediate(r));
  assert.equal(child.stdin.received, 'Hallo Welt\n');
  child.stdout.write(Buffer.from([1, 2, 3, 4]));
  child.stdout.end();
  child.emit('exit', 0);
  await run;
  assert.deepEqual(Buffer.concat(chunks), Buffer.from([1, 2, 3, 4]));
  assert.equal(child.killed, true);
  assert.deepEqual(workers[1],[null,child]);
});

test('PiperTts derives the sample rate from the voice config and stays overridable', async (t) => {
  const dir = await mkdtemp(join(tmpdir(), 'haru-piper-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const config = join(dir, 'voice.onnx.json');
  await writeFile(config, JSON.stringify({ audio: { sample_rate: 16000 } }));
  assert.equal(piperSampleRate(config), 16000);
  assert.equal(piperSampleRate(join(dir, 'missing.json')), null);
  assert.equal(new PiperTts({ model: join(dir, 'voice.onnx'), spawnImpl: fakePiper() }).sampleRate, 16000);
  assert.equal(new PiperTts({ model: join(dir, 'voice.onnx'), sampleRate: 24000, spawnImpl: fakePiper() }).sampleRate, 24000);
  assert.equal(new PiperTts({ model: 'x.onnx', spawnImpl: fakePiper() }).sampleRate, 22050);
});

test('a missing piper fails the turn without killing the call', async () => {
  const logs = [];
  const tts = new PiperTts({ model: 'voice.onnx', config: 'voice.onnx.json', spawnImpl: fakePiper({ fail: true }), log: () => {} });
  const { cascade } = setup({ tts, log: (m) => logs.push(m) });
  cascade.beginSession({ sessionId: 'c' });
  cascade.onTranscript({ userId: '20', name: 'Alex', text: 'hello' });
  await cascade.drain();
  assert.equal(cascade.dead, false);
  assert.equal(logs.filter((m) => /TTS unavailable/.test(m)).length, 1);
});

test('audience change during retrieval discards private context before dialogue', async () => {
  const gate = deferred();
  let listeners = [{id:'20'}];
  const fetch = dialogFetch(() => reply('Private answer.'));
  const { cascade, played } = setup({brain:fakeBrain(async()=>{await gate.promise; return [{predicate:'private',value:'secret'}];}),
    audience:()=>listeners, dialog:{fetchImpl:fetch}});
  cascade.beginSession({sessionId:'c'});
  cascade.onTranscript({userId:'20',text:'hello'});
  await waitFor(()=>cascade.active !== null);
  listeners=[{id:'20'},{id:'30'}];
  gate.resolve(); await cascade.drain();
  assert.equal(fetch.requests.length,0);
  assert.equal(played.length,0);
});

test('an unknown audience never triggers private memory retrieval', async () => {
  const brain=fakeBrain();
  const {cascade}=setup({brain,audience:()=>[]});
  cascade.beginSession({sessionId:'c'});
  cascade.onTranscript({userId:'20',text:'hello'});
  await cascade.drain();
  assert.equal(brain.calls.length,0);
});

const nerveCandidate = {userId:'20', name:'Alex', streamId:'worker', key:'100:800', text:'What color is my bicycle?'};

test('a private voice draft streams one bounded sentence, without playback or memory before confirmation', async () => {
  const brain = fakeBrain();
  const fetchImpl = dialogFetch(() => sseResponse([delta('Your bicycle '), delta('is purple. '), delta('It has a bell.')]));
  const spoken = [];
  let produced = 0;
  const tts = {sampleRate:24000, async *synthesize(text) {
    spoken.push(text);
    for (let i=0; i<10; i++) {
      produced++;
      yield Buffer.from([i+1, 0]);
    }
  }};
  const {cascade, played} = setup({brain, tts, draftDialog:()=>true, draftVoice:()=>true, dialog:{fetchImpl}});
  cascade.beginSession({sessionId:'call', ownerId:'20'});
  cascade.onCandidate(nerveCandidate);
  await cascade.dialogDraft.run;
  await waitFor(()=>produced >= 3);
  assert.ok(produced <= 4);
  assert.deepEqual(spoken, ['Your bicycle is purple.']);
  assert.deepEqual([played, brain.ingests, cascade.history], [[],[],[]]);
  cascade.onTranscript({...nerveCandidate, asrDraftKey:nerveCandidate.key});
  await cascade.drain();
  assert.equal(fetchImpl.requests.length, 1);
  assert.equal(brain.calls.length, 2);
  assert.equal(brain.ingests.length, 1);
  assert.deepEqual(spoken, ['Your bicycle is purple.', 'It has a bell.']);
  assert.deepEqual(played.map(p=>p.pcm[0]), Array.from({length:20},(_,i)=>1+i%10));
  cascade.endSession();
});

test('confirmation discards prepared voice on changed facts, model, input, language or resumed speech', async () => {
  for (const reason of ['memory','model','correction','language','revoked']) {
    let identity='model-1', language='en', value='purple';
    const brain=fakeBrain(()=>[{value}]);
    const fetchImpl = dialogFetch((_,index)=>reply(index ? 'Confirmed answer.' : 'Your bicycle is purple.'));
    const signals=[];
    const tts={sampleRate:24000, async *synthesize(_, {signal}) {
      signals.push(signal);
      yield Buffer.from([signals.length,0]);
    }};
    const {cascade,played}=setup({brain,tts,dialog:{fetchImpl},language:()=>language,
      draftDialog:()=>true,draftVoice:()=>true,draftIdentity:()=>identity});
    cascade.beginSession({sessionId:'call',ownerId:'20'});
    const candidate={...nerveCandidate};
    cascade.onCandidate(candidate);
    await cascade.dialogDraft.run;
    await cascade.dialogDraft.voice.run;
    if(reason==='memory')value='blue';
    if(reason==='model')identity='model-2';
    if(reason==='correction')candidate.text='Actually, what color is my car?';
    if(reason==='language')language='de';
    if(reason==='revoked')cascade.onCandidate({...candidate,text:''});
    cascade.onTranscript({...candidate,asrDraftKey:candidate.key});
    await cascade.drain();
    assert.equal(signals[0].aborted,true,reason);
    assert.deepEqual(played.map(p=>p.pcm[0]),[2],reason);
    assert.equal(brain.ingests.length,1,reason);
    cascade.endSession();
  }
});

test('an empty or failed voice preview retries once after confirmation without another dialogue request', async () => {
  for(const fail of [true,false]){
    let count=0;
    const tts={sampleRate:24000,async *synthesize(){
      if(++count===1){if(fail) throw Error('cold worker'); return;}
      yield Buffer.from([7,0]);
    }};
    const fetchImpl=dialogFetch(()=>reply('Your bicycle is purple.'));
    const {cascade,played}=setup({tts,dialog:{fetchImpl},draftDialog:()=>true,draftVoice:()=>true});
    cascade.beginSession({sessionId:'call',ownerId:'20'});
    cascade.onCandidate(nerveCandidate);
    await cascade.dialogDraft.run;
    await cascade.dialogDraft.voice.run;
    cascade.onTranscript({...nerveCandidate,asrDraftKey:nerveCandidate.key});
    await cascade.drain();
    assert.equal(fetchImpl.requests.length,1);
    assert.deepEqual(played.map(p=>p.pcm[0]),[7]);
    cascade.endSession();
  }
});

test('changing voice permissions also stops frames already waiting behind a blocked output', async () => {
  const hold=deferred(), started=deferred(), played=[];
  let allowed=true;
  const tts={sampleRate:24000,async *synthesize(){for(let i=1;i<=9;i++)yield Buffer.from([i,0]);}};
  const {cascade}=setup({tts,draftDialog:()=>true,draftVoice:()=>allowed,play:async pcm=>{
    played.push(pcm[0]); started.resolve(); await hold.promise;
  }});
  cascade.beginSession({sessionId:'call',ownerId:'20'});
  cascade.onCandidate(nerveCandidate);
  await cascade.dialogDraft.run;
  cascade.onTranscript({...nerveCandidate,asrDraftKey:nerveCandidate.key});
  await started.promise;
  allowed=false; hold.resolve();
  await cascade.drain();
  assert.deepEqual(played,[1]);
  cascade.endSession();
});

test('assistant captions follow actual playout markers and ignore canceled audio',async t=>{
  const said=[];
  const {cascade,played}=setup({onSpoken:text=>said.push(text)});
  t.after(()=>cascade.close());
  cascade.beginSession({sessionId:'test',ownerId:'20'});
  cascade.onTranscript({userId:'20',text:'Hello Kiku.'});
  await cascade.drain();
  assert.deepEqual(said,[]);
  played[0].onFirstPlayout();
  played[0].onFirstPlayout();
  assert.deepEqual(said,['Hello there.']);
  cascade.onTranscript({userId:'20',text:'And then?'});
  await cascade.drain();
  cascade.endSession();
  cascade.beginSession({sessionId:'second',ownerId:'20'});
  played.at(-1).onFirstPlayout();
  cascade.onTranscript({userId:'20',text:'Did you hear?'});
  await cascade.drain();
  cascade.close();
  played.at(-1).onFirstPlayout();
  assert.deepEqual(said,['Hello there.']);
});

test('Brain status tracks actual streamed data before speech filtering, then voice and playback',async()=>{
  for(const api of [false,true]){
    const wait=deferred(),stream=deferred(),voice=deferred();
    let time=0;
    const {cascade,played}=setup({now:()=>time,dialog:{
      apiRoute:()=>api?{model:'example',url:'https://example.invalid',apiKey:'secret'}:null,
      fetchImpl:dialogFetch(async()=>{
        await wait.promise;
        return sseResponse([delta('An answer'),()=>stream.promise,delta(' for you.')]);
      })},tts:{async *synthesize(){await voice.promise;yield Buffer.alloc(20,1);}}});
    const status=()=>cascade.replyStatus();
    assert.equal(status().phase,'listening');
    cascade.onTranscript({userId:'20',text:'Hi there'});
    assert.equal(status().phase,'preparing');
    await waitFor(()=>status().phase==='waiting');
    time=431;
    wait.resolve();
    await waitFor(()=>status().phase==='generating');
    assert.equal(status().elapsedMs,431);
    if(api)assert.equal(cascade.liveTiming().transcriptToFirstTokenMs,null);
    assert.doesNotMatch(JSON.stringify(status()),/secret|answer|example|Hi there/);
    stream.resolve();
    await waitFor(()=>status().phase==='voice');
    voice.resolve();
    await cascade.drain();
    assert.equal(cascade.replyStatus(true).phase,'voice');
    played[0].onFirstPlayout();
    assert.equal(cascade.replyStatus(true).phase,'speaking');
    assert.equal(status().phase,'complete');
    time+=3000;
    assert.equal(status().phase,'listening');
  }
});

test('Brain notices survive immediate interruption and expire, including queued playback',async()=>{
  let time=0;
  const {cascade}=setup({now:()=>time,onBargeIn:()=>true});
  cascade.onTranscript({userId:'20',text:'First message'});
  cascade.onSpeechStart('20');
  assert.equal(cascade.replyStatus().notice,'interrupted');
  await cascade.drain();
  cascade.onTranscript({userId:'20',text:'Second message'});
  assert.equal(cascade.replyStatus().phase,'preparing');
  assert.equal(cascade.replyStatus().notice,'interrupted');
  await cascade.drain();
  time+=8100;
  assert.equal(cascade.replyStatus().notice,'');
  cascade.cancel('sensitive reason');
  assert.equal(cascade.replyStatus().notice,'interrupted');
  cascade.endSession();
  assert.equal(cascade.replyStatus().notice,'');
  assert.equal(cascade.replyStatus().phase,'listening');
});

test('Brain only reports coarse model and voice failures and indicates automatic pause',async()=>{
  for(const [cause,expected] of [['dialogue HTTP 401','auth'],['dialogue HTTP 429','limit'],
    ['fetch failed','unavailable'],['dialogue timeout','timeout'],['private error','dialog'],['voice','tts']]){
    const {cascade}=setup(cause==='voice'?{tts:fakeTts({fail:true})}:
      {dialog:{fetchImpl:async()=>{throw Error(cause+' SECRET');}}});
    for(let i=0;i<3;i++){
      cascade.onTranscript({userId:'20',text:'Hello again'});
      await cascade.drain();
      assert.equal(cascade.replyStatus().notice,expected);
      assert.doesNotMatch(JSON.stringify(cascade.replyStatus()),/SECRET|Hello again/);
    }
    assert.equal(cascade.replyStatus().phase,'paused');
    cascade.beginSession({sessionId:'new'});
    assert.equal(cascade.replyStatus().notice,'');
  }
});

test('an inaudible hosted group reply survives ambient speech but yields to a real new turn',async()=>{
  for (const listenOnly of [true,false]){
    const gate=deferred();
    const fetch=dialogFetch(async(_,i)=>{if(!i)await gate.promise;return reply('Your answer is ready.');});
    const {cascade,played}=setup({dialog:{fetchImpl:fetch,apiRoute:()=>({model:'demo',url:'https://test.invalid'})}});
    cascade.beginSession({sessionId:'discord:group',group:true,ownerId:'20'});
    cascade.onTranscript({userId:'20',text:'Tell me something.'});
    await waitFor(()=>fetch.requests.length===1);
    cascade.onSpeechStart('20');
    assert.equal(fetch.requests[0].signal.aborted,false);
    cascade.onTranscript({userId:'20',text:'Another thought.',listenOnly});
    assert.equal(fetch.requests[0].signal.aborted,!listenOnly);
    gate.resolve();await cascade.drain();
    assert.equal(fetch.requests.length,listenOnly?1:2);
    assert.ok(played.length);
  }
});

test('slow Discord API turns keep the floor and coalesce follow-ups without double ingestion',async()=>{
  for(const mode of ['follow','audience','stop','expired','withdrawn']){
    let now=100;
    const gate=deferred(),brain=fakeBrain();
    const fetch=dialogFetch(async(_,i)=>{if(!i)await gate.promise;return reply(i?'Here is the follow-up.':'Here is the first answer.');});
    const {cascade,played}=setup({brain,now:()=>now,audience:()=>[{id:'20',name:'Alex'},{id:'21',name:'Kim'}],
      dialog:{fetchImpl:fetch,apiRoute:()=>({model:'demo',url:'https://test.invalid'})}});
    cascade.beginSession({sessionId:'discord:group',group:true,ownerId:'20'});
    cascade.onTranscript({userId:'20',text:'Tell me something.'});
    await waitFor(()=>fetch.requests.length===1);
    now+=3700;
    cascade.onSpeechStart('21');
    const next=text=>cascade.onTranscript({userId:'21',text,isCurrent:()=>mode!=='withdrawn'});
    assert.equal(next('Second point.').waiting,true);
    assert.equal(next('The newest point.').dropped,true);
    assert.equal(cascade.replyStatus().queued,true);
    assert.equal(fetch.requests[0].signal.aborted,false);
    if(mode==='audience')cascade.audienceChanged();
    if(mode==='stop')cascade.onTranscript({userId:'21',text:'Kiku, stopp!',listenOnly:true});
    if(mode==='expired')now+=13000;
    gate.resolve();await cascade.drain();
    assert.equal(fetch.requests.length,mode==='follow'?2:1,mode);
    assert.equal(brain.ingests.length,mode==='stop'?4:3);
    if(mode==='follow'){
      assert.ok(played.length>=2);
      assert.match(fetch.requests[1].body.messages.at(-1).content,/The newest point/);
    }else if(['stop','audience'].includes(mode))assert.equal(played.length,0);
  }
});
test('Discord resolves spoken names per audience, handles collisions and forgets corrections', async()=>{
  const fetch=dialogFetch(()=>reply('Thanks for the context.'));
  const {cascade}=setup({audience:()=>[{id:'20',name:'Chris',aliases:['Cee']},{id:'21',name:'Sky'}],dialog:{fetchImpl:fetch}});
  cascade.beginSession({sessionId:'discord:group',group:true,ownerId:'20'});
  const intro=(userId,text)=>cascade.onTranscript({userId,text,listenOnly:true});
  async function ask(){
    cascade.onTranscript({userId:'21',text:'Mira and Cee are here.'});
    await cascade.drain();
    return fetch.requests.at(-1).body.messages[0].content;
  }
  intro('20','Ich heiße Mira.');
  assert.match(await ask(),/\["mira","\[P1\]"\]/);
  intro('21','Nenn mich Mira!');
  assert.match(await ask(),/\["mira","ambiguous"\]/);
  intro('20','Nein, ich heiße Lena.');
  assert.match(await ask(),/\["mira","\[P2\]"\]/);
  cascade.audienceChanged();
  const prompt=await ask();
  assert.doesNotMatch(prompt,/\["mira"/);
  assert.match(prompt,/\["cee","\[P1\]"\]/);
});

test('a fast burst can replace one unheard answer but cannot restart every request',async()=>{
  let now=0;
  const gate=deferred();
  const second=deferred();
  const fetch=dialogFetch(async(_,i)=>{if(i===0)await gate.promise;if(i===1)await second.promise;return reply(i===2?'Follow up.':'First answer.');});
  const {cascade}=setup({now:()=>now,dialog:{fetchImpl:fetch,apiRoute:()=>({model:'demo',url:'https://test.invalid'})}});
  cascade.beginSession({sessionId:'discord:group',group:true,ownerId:'20'});
  const send=text=>cascade.onTranscript({userId:'20',text});
  send('One thing.');
  await waitFor(()=>fetch.requests.length===1);
  now+=330;
  send('Another thing.');
  gate.resolve();
  await waitFor(()=>fetch.requests.length===2);
  now+=310;
  assert.equal(send('Last point.').waiting,true);
  assert.equal(fetch.requests[1].signal.aborted,false);
  second.resolve();
  await cascade.drain();
  assert.equal(fetch.requests.length,3);
});
test('a slow reply survives the first audible words and can be interrupted thereafter',async()=>{
  let now=0;
  const gate=deferred(),speaking=deferred();
  const fetch=dialogFetch(async()=>{await gate.promise;return reply('Here is the first answer.');});
  const {cascade}=setup({now:()=>now,dialog:{fetchImpl:fetch,apiRoute:()=>({model:'demo',url:'https://test.invalid'})},
    play:async(_,meta)=>{meta.onFirstPlayout();await speaking.promise;}});
  cascade.beginSession({sessionId:'discord:group',group:true,ownerId:'20'});
  cascade.onTranscript({userId:'20',text:'Hi there.'});
  await waitFor(()=>fetch.requests.length===1);
  now=3100;gate.resolve();
  await waitFor(()=>cascade.latestTiming.firstPlayoutAt!==null);
  now+=200;cascade.onSpeechStart('20');
  assert.equal(cascade.active.controller.signal.aborted,false);
  now+=1700;cascade.onSpeechStart('20');
  assert.equal(cascade.active.controller.signal.aborted,true);
  speaking.resolve();await cascade.drain();
});

test('local stop never becomes a new hosted reply',async()=>{
  const fetch=dialogFetch(()=>reply('Unwanted.'));
  const {cascade}=setup({dialog:{fetchImpl:fetch}});
  cascade.beginSession({sessionId:'local:1',ownerId:'20'});
  for(const text of ['Kiku, stop.', 'Kiku, stopp!', 'Hör auf.']){
    assert.equal(cascade.onTranscript({userId:'20',text}).reason,'stopped');
  }
  await cascade.drain();
  assert.equal(fetch.requests.length,0);
  cascade.close();
});

test('after a provider pause only the newest current question is answered, without a second ingest',async()=>{
  const brain=fakeBrain(), fetch=dialogFetch(()=>reply('Oslo.'));
  const {cascade}=setup({brain,dialog:{fetchImpl:fetch}});
  cascade.beginSession({sessionId:'local:1',ownerId:'20'});
  for(let i=0;i<3;i++)cascade.noteFailure('dialog',Error('HTTP 429'));
  for(const text of ['Paris?', 'Capital of Norway?']){
    assert.ok(cascade.onTranscript({userId:'20',text}).queued);
  }
  assert.equal(cascade.replyStatus().queued,true);
  assert.equal(fetch.requests.length,0);
  cascade.disabledUntil=Date.now()-1;
  cascade.resumePausedReply(cascade.pausedReply);
  await cascade.drain();
  assert.equal(brain.ingests.length,2);
  assert.equal(fetch.requests.length,1);
  assert.match(JSON.stringify(fetch.requests[0].body),/Capital of Norway/);
  cascade.close();
});

test('a stopped call, stop command or stale microphone invalidates a paused question',async()=>{
  for(const cancel of ['end','stop','microphone','audience']){
    const fetch=dialogFetch(()=>reply('Unwanted.'));
    const {cascade}=setup({dialog:{fetchImpl:fetch}});
    cascade.beginSession({sessionId:'local:2',ownerId:'20'});
    for(let i=0;i<3;i++)cascade.noteFailure('dialog',Error('HTTP 429'));
    let current=true;
    cascade.onTranscript({userId:'20',text:'Question?',isCurrent:()=>current});
    const pending=cascade.pausedReply;
    assert.ok(pending);
    if(cancel==='end')cascade.endSession();
    if(cancel==='stop')cascade.onTranscript({userId:'20',text:'Kiku, stopp!'});
    if(cancel==='microphone')current=false;
    if(cancel==='audience')cascade.audienceChanged();
    cascade.disabledUntil=Date.now()-1;
    cascade.resumePausedReply(pending);
    await cascade.drain();
    assert.equal(fetch.requests.length,0);
    cascade.close();
  }
});

test('only the caller can withdraw a pending Discord question, preserving the other turn',async()=>{
  for (const by of ['20','21','22']) {
    let now=100;
    const gate=deferred();
    const fetch=dialogFetch(async(_,i)=>{if(!i)await gate.promise;return reply(i?'New answer.':'First answer.');});
    const {cascade,played}=setup({now:()=>now,audience:()=>['20','21','22'].map(id=>({id,name:'Alex'})),
      dialog:{fetchImpl:fetch,apiRoute:()=>({model:'demo',url:'https://test.invalid'})}});
    cascade.beginSession({sessionId:'discord:group',group:true,ownerId:'20'});
    cascade.onTranscript({userId:'20',text:'Question about trees.'});
    await waitFor(()=>fetch.requests.length===1);
    now+=3700;
    assert.equal(cascade.onTranscript({userId:'21',text:'Question about stars.'}).waiting,true);
    const cancel=cascade.onTranscript({userId:by,text:by==='20'?'Kiku, vergiss meine Frage.':'Never mind.'});
    assert.equal(cancel.reason,'withdrawn');
    assert.equal(fetch.requests[0].signal.aborted,by==='20');
    gate.resolve();
    await cascade.drain();
    assert.equal(fetch.requests.length,by==='21'?1:2);
    assert.ok(played.length);
    if(by==='20')assert.doesNotMatch(JSON.stringify(fetch.requests[1].body.messages),/trees|vergiss meine Frage/);
    if(by!=='21')assert.match(fetch.requests[1].body.messages.at(-1).content,/stars/);
  }
});

test('history and saved details respect speaker identity, even with identical display names',async()=>{
  const fetch=dialogFetch(()=>reply('The other answer.'));
  const brain=fakeBrain(()=>[{subject:'21',value:'Green'},'unknown owner',{subject:'20',value:'Blue'}]);
  const {cascade}=setup({brain,audience:()=>['20','21'].map(id=>({id,name:'Alex'})),dialog:{fetchImpl:fetch}});
  cascade.beginSession({sessionId:'discord:chat',group:true,ownerId:'20'});
  cascade.onTranscript({userId:'21',text:'My favorite color is green.'});
  await cascade.drain();
  cascade.onTranscript({userId:'20',text:'What is my favorite color?'});
  await cascade.drain();
  const messages=JSON.stringify(fetch.requests[1].body.messages);
  assert.doesNotMatch(messages,/green|unknown owner|The other answer/i);
  assert.match(messages,/Blue/);
  cascade.onTranscript({userId:'20',text:'What did we discuss?'});
  await cascade.drain();
  assert.match(JSON.stringify(fetch.requests[2].body.messages),/My favorite color is green/);
});

test('matching details and a brief correction survive a busy room without increasing the speech limit',async()=>{
  const fetch=dialogFetch(()=>reply('Alles klar.'));
  const {cascade}=setup({audience:()=>['20','21'].map(id=>({id,name:'Alex'})),dialog:{fetchImpl:fetch}});
  cascade.beginSession({sessionId:'discord:chat',group:true,ownerId:'20'});
  const hear=(userId,text)=>cascade.onTranscript({userId,text,listenOnly:true});
  hear('20','Meine Lieblingsfarbe ist blau.');
  hear('21','Stimmt das?');
  hear('20','Nee, ich meinte grün.');
  for(let n=0;n<9;n++)hear('20','Wir warten '+n+' Sekunden.');
  cascade.onTranscript({userId:'20',text:'Was ist meine Lieblingsfarbe?'});
  await cascade.drain();
  const content=fetch.requests[0].body.messages.at(-1).content;
  assert.match(content,/blau.*grün.*warten 8/);
  assert.doesNotMatch(content,/warten 4|Stimmt das/);
});

test('no partial room lookup or outgoing audio after a permission change',async()=>{
  for (const invalid of ['large','empty','scope','current']) {
    const people=Array.from({length:invalid==='large'?51:2},(_,i)=>({id:String(i+20),name:'Guest'}));
    if(invalid==='empty') people[1].id='';
    let scope='g',current=true;
    const brain=fakeBrain();
    const fetch=dialogFetch(()=>{
      if(invalid==='scope')scope='other';
      if(invalid==='current')current=false;
      return reply('A private answer.');
    });
    const {cascade,played}=setup({brain,audience:()=>people,scopeFor:id=>scope+':'+id,dialog:{fetchImpl:fetch}});
    cascade.beginSession({sessionId:'discord:chat',group:true,ownerId:'20'});
    cascade.onTranscript({userId:'20',text:'What do you recall?',isCurrent:()=>current});
    await cascade.drain();
    if(invalid==='large'||invalid==='empty')assert.equal(brain.calls.length,0);
    else {
      assert.equal(fetch.requests.length,1);
      assert.equal(played.length,0);
      assert.deepEqual(cascade.history,[]);
    }
  }
});

test('tone and scoped retrieval can overlap without waiting for either to finish',async()=>{
  const gate=deferred();
  let started=false;
  const brain=fakeBrain(async()=>{await gate.promise;return [];});
  const {cascade}=setup({brain,personality:()=>{started=true;return 'Hi.';}});
  cascade.beginSession({sessionId:'discord:chat',group:true,ownerId:'20'});
  cascade.onTranscript({userId:'20',text:'Why is the sky blue?'});
  await waitFor(()=>brain.calls.length);
  const overlapped=started;
  gate.resolve();
  await cascade.drain();
  assert.equal(overlapped,true);
});
