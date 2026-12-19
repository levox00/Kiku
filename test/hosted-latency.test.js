import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Cascade } from '../src/cascade.js';

const event = choice => 'data: ' + JSON.stringify({choices:[choice]}) + '\r\n\r\n';
const delta = content => event({delta:{content}});
const first = 'Die Sonne scheint.';
const second = 'Der Himmel ist blau.';

// Pause the actual Cascade stream parser after the opening, with no sleeps
// or network access. The caller decides when (and whether) it is confirmed.
async function pausedStream(t, {prefix=delta(first), tail=delta(' ' + second), voice={}, failFirst=false}={}) {
  const opening = Promise.withResolvers();
  const finish = Promise.withResolvers();
  const calls = [], played = [], spoken = [];
  let readsAfterDone = 0;
  async function* body() {
    yield Buffer.from(prefix);
    opening.resolve();
    await finish.promise;
    yield Buffer.from(tail + 'data: [DO');
    yield Buffer.from('NE]\r\n\r\n');
    readsAfterDone++;
    throw new Error('Reader waited for transport shutdown after [DONE]');
  }
  const tts = {
    worker:{}, workerModel:'thorsten', state:{model:'thorsten'}, usesApi:false,
    draftVoiceKey:()=>'thorsten', isPiper:model=>model==='thorsten', sampleRate:24000,
    async *synthesize(text, {signal}) {
      calls.push({text,signal});
      if (failFirst && calls.length === 1) throw Error('Preview failed');
      yield Buffer.from([calls.length,0]);
    },
    ...voice,
  };
  const cascade = new Cascade({
    tts, log:()=>{}, language:()=>'de', scopeFor:id=>'test:'+id,
    audience:()=>[{id:'1',name:'Alex'},{id:'2',name:'Kim'}],
    dialog:{apiRoute:()=>({model:'demo',url:'https://test.invalid'})},
    fetchImpl:async()=>({ok:true,headers:{get:()=>'text/event-stream'},body:body()}),
    play:async(pcm,meta)=>{ played.push(pcm[0]); meta.onFirstPlayout?.(); },
    onSpoken:text=>spoken.push(text),
  });
  t.after(()=>{ finish.resolve(); cascade.close(); });
  cascade.beginSession({sessionId:'discord:group',group:true,ownerId:'1'});
  cascade.onTranscript({userId:'1',text:'Wie sieht der Himmel aus?'});
  await opening.promise;
  assert.equal(cascade.replyStatus().phase,'generating');
  assert.deepEqual(played,[]);
  assert.deepEqual(spoken,[]);
  assert.deepEqual(cascade.history,[]);
  return {
    cascade, tts, calls, played, spoken, texts:()=>calls.map(c=>c.text),
    async resume() {
      finish.resolve();
      await cascade.drain();
      assert.equal(readsAfterDone,0);
    },
  };
}

test('hosted reply overlaps only one warm Piper sentence, then releases matching PCM exactly once',async t=>{
  const prefix=delta('<thi')+delta('nk>Silent.</think>')+delta(first)+delta(' Der');
  const run=await pausedStream(t,{prefix,tail:delta(' Himmel ist blau.')});
  assert.deepEqual(run.texts(),[first]);
  await run.resume();
  assert.deepEqual(run.texts(),[first,second]);
  assert.deepEqual(run.played,[1,2]);
  assert.deepEqual(run.spoken,[first,second]);
  assert.equal(run.cascade.history.at(-1).content,first+' '+second);
});

test('remote, unknown, busy and cold voices wait for the full validated reply',async t=>{
  for (const voice of [{usesApi:true},{usesApi:undefined},{isPiper:()=>false},{workerBusy:true},{worker:null}]) {
    const run=await pausedStream(t,{voice});
    assert.deepEqual(run.calls,[]);
    await run.resume();
    assert.deepEqual(run.spoken,[first,second]);
  }
});

test('a late reasoning delimiter or Discord address repair discards speculative audio',async t=>{
  for (const [prefix,tail,expected] of [
    [delta('Internal.'),delta('</think>'+first),first],
    [delta('Hallo Kiku!'),'','Hallo!'],
  ]) {
    const run=await pausedStream(t,{prefix,tail});
    assert.equal(run.calls.length,1);
    await run.resume();
    assert.equal(run.calls[0].signal.aborted,true);
    assert.deepEqual(run.played,[2]);
    assert.deepEqual(run.spoken,[expected]);
    assert.equal(run.cascade.history.at(-1).content,expected);
  }
});

test('interruption, audience change, voice change and stream errors discard the whole preview',async t=>{
  for (const reason of ['barge','audience','voice','length','content_filter','invalid']) {
    const tail=reason==='invalid' ? 'data: bad\n\n' : event({delta:{},finish_reason:reason});
    const run=await pausedStream(t,{tail});
    assert.equal(run.calls.length,1);
    if (reason==='barge') run.cascade.cancel('barge-in');
    if (reason==='audience') run.cascade.audienceChanged();
    if (reason==='voice') run.tts.draftVoiceKey=()=>'different';
    if (reason==='barge' || reason==='audience') assert.equal(run.calls[0].signal.aborted,true);
    await run.resume();
    assert.equal(run.calls[0].signal.aborted,true);
    assert.deepEqual(run.played,[],reason);
    assert.deepEqual(run.spoken,[],reason);
    assert.deepEqual(run.cascade.history,[],reason);
  }
});

test('failed local preparation falls back to one confirmed synthesis',async t=>{
  const run=await pausedStream(t,{tail:'',failFirst:true});
  await run.resume();
  assert.deepEqual(run.texts(),[first,first]);
  assert.deepEqual(run.played,[2]);
  assert.deepEqual(run.spoken,[first]);
});
