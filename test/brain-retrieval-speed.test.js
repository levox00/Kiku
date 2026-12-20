import {test} from 'node:test';
import assert from 'node:assert/strict';
import {BrainClient} from '../src/brain-client.js';
import {createBrainRetrieval} from '../src/brain-retrieval.js';

const solo={scope:'10:20',users:['20'],limit:6};
const room={...solo,users:['20','30']};
const note=(label,predicate,subject='20',status='active')=>({kind:'memory',status,subject,predicate,label});
const active=select=>({enabled:true,readyForSearch:true,select});

test('one scoped read per partner question, including a miss and a subsequent change of consent',async()=>{
  let reads=0,rankings=0,keywords=0;
  const get=createBrainRetrieval({
    snapshot:async request=>{
      assert.deepEqual(request,{scope:solo.scope,users:solo.users});
      reads++;
      if(reads===1)return {nodes:[note('Robin und ich sind seit Juni zusammen.','relationship')]};
      if(reads===2)return {nodes:[note('Robin','partner')]};
      throw Object.assign(new Error('audience not authorized'),{status:403});
    },
    retrieve:async()=>{keywords++;return {memories:[]};},
  },active(async()=>{rankings++;return [{index:0,score:.85}];}));
  const request={...solo,query:'Mit wem bin ich zusammen?'};
  assert.equal((await get(request)).memories[0].value,'Robin und ich sind seit Juni zusammen.');
  assert.equal(reads,1);
  const followUp={...solo,query:'Mit wem bin ich denn gerade zusammen?'};
  assert.deepEqual((await get(followUp)).memories,[{subject:'20',predicate:'partner',value:'Robin'}]);
  await assert.rejects(get(request),{status:403});
  assert.deepEqual({reads,rankings,keywords},{reads:3,rankings:1,keywords:0});
});

test('an unavailable snapshot for a partner question falls back once without a second snapshot',async()=>{
  let reads=0,keywords=0;
  const args={...solo,query:'Who is my partner?'};
  const get=createBrainRetrieval({
    snapshot:async()=>{reads++;throw new Error('offline');},
    retrieve:async request=>{keywords++;assert.deepEqual(request,args);return {memories:[]};},
  },active(()=>assert.fail('No snapshot to rank')));
  assert.deepEqual(await get(args),{memories:[]});
  assert.deepEqual({reads,keywords},{reads:1,keywords:1});
});

test('specific spoken definitions outrank shorter terms, even beyond the E5 window',async()=>{
  let ranks=0,reads=0;
  const get=createBrainRetrieval({
    snapshot:async request=>{
      assert.deepEqual(request,{scope:room.scope,users:room.users});
      reads++;
      return {has_more:false,nodes:[
        note('Welle = etwas anderes','slang'),
        note('Rote Welle = geheim','inside_joke','20','review'),
        ...Array.from({length:55},(_,i)=>note('Kurs '+i,'hobby')),
        note('Rote Welle = alle verfehlen den Bus','inside_joke','30'),
      ]};
    },
  },active(async()=>{ranks++;return [];}));
  for(const query of ['Kiku, was bedeutet bei uns nochmal „Rote Welle“?', 'What does Rote Welle mean?']){
    assert.deepEqual(await get({...room,query},{savedFacts:true}),{
      memories:[{value:'Rote Welle = alle verfehlen den Bus',predicate:'inside_joke',subject:'30'}],
    });
  }
  assert.deepEqual({reads,ranks},{reads:2,ranks:0});
});

test('a follow-up in the same utterance still gets ranked context alongside the expression',async()=>{
  let ranks=0;
  const get=createBrainRetrieval({
    snapshot:async()=>({nodes:[note('Bahnhof','meeting_place'),note('Welle = Abfahrt','slang')]}),
  },active(async()=>{ranks++;return [{index:1,score:.95},{index:0,score:.72}];}));
  const result=await get({...solo,query:'Was heißt Welle? Und wo treffen wir uns?'});
  assert.deepEqual(result.memories.map(item=>item.value),['Welle = Abfahrt','Bahnhof']);
  assert.equal(ranks,1);
});

test('slow E5 yields to scoped keyword search at 350 ms and late scores cannot replace the answer',async t=>{
  t.mock.timers.enable({apis:['setTimeout']});
  const outer=new AbortController();
  const started=Promise.withResolvers(),pending=Promise.withResolvers();
  const keywordCalls=[];
  const request={...room,query:'Wie hieß unser Treffpunkt?'};
  const get=createBrainRetrieval({
    snapshot:async()=>({nodes:[note('Bibliothek','meeting_place')]}),
    retrieve:async args=>{keywordCalls.push(args);return {memories:[{value:'Bahnhof'}]};},
  },active((query,notes,count,signal)=>{started.resolve(signal);return pending.promise;}));
  const result=get(request,{signal:outer.signal});
  const ranking=await started.promise;
  t.mock.timers.tick(349);
  assert.equal(ranking.aborted,false);
  assert.equal(keywordCalls.length,0);
  t.mock.timers.tick(1);
  assert.equal(ranking.aborted,true);
  assert.deepEqual(await result,{memories:[{value:'Bahnhof'}]});
  pending.resolve([{index:0,score:.97}]);
  assert.equal(outer.signal.aborted,false);
  assert.deepEqual(keywordCalls,[{...request,signal:outer.signal}]);
});

test('a speaker interruption during E5 cancels retrieval without falling back',async()=>{
  const outer=new AbortController();
  const started=Promise.withResolvers();
  let keywords=0;
  const get=createBrainRetrieval({
    snapshot:async()=>({nodes:[note('Bibliothek','meeting_place')]}),
    retrieve:async()=>{keywords++;return {memories:[]};},
  },active((query,notes,count,signal)=>{started.resolve(signal);return new Promise(()=>{});}));
  const result=get({...room,query:'Wo treffen wir uns?'},{signal:outer.signal});
  const ranking=await started.promise;
  outer.abort();
  await assert.rejects(result,{name:'AbortError'});
  assert.equal(ranking.aborted,true);
  assert.equal(keywords,0);
});

test('no scoped read is sent for a partial or malformed room audience',async()=>{
  let fetches=0;
  const client=new BrainClient({fetchImpl:async()=>{fetches++;throw new Error('unexpected request');}});
  const get=createBrainRetrieval(client,active(()=>assert.fail('Invalid audience cannot rank')));
  for(const users of [Array.from({length:51},(_,i)=>String(i+1)),['20',''],['20','30,40']]){
    const args={...room,users,query:'Wie heißt unser Team?'};
    await assert.rejects(get(args),{code:'brain_bad_argument'});
    await assert.rejects(client.retrieve(args),{code:'brain_bad_argument'});
  }
  assert.equal(fetches,0);
});
