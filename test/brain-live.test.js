import test from 'node:test';
import assert from 'node:assert/strict';
import {brainLive} from '../setup/brain-live.mjs';

const tick=()=>new Promise(resolve=>setImmediate(resolve));
function fixture(replyModel){
  const mics=new Map([['a',{name:'Alex'}],['b',{name:'Alex'}]]);
  const call={owner:'a',pipeline:'cascade',mics};
  const speakers=new Map([['a',{streamId:'one'}],['b',{streamId:'two'}]]);
  const live={asr:{enabled:true,speakers},canListen:()=>true,lease:{current:call}};
  const grants=new Map([['a',{}],['b',{}]]);
  const client={snapshot:async()=>({revision:7}),events:async()=>({events:[]})};
  let time=0;
  const feed=brainLive({replyModel,current:()=>live,client,now:()=>time,assistantName:()=>'Kiku',
    audience:()=>[...mics.keys()].map(id=>({id})),scopeFor:id=>'g:'+id,defaultScope:()=>'g:a',
    grantFor:(_,id)=>grants.get(id)});
  const a={userId:'a',streamId:'one',externalId:'a1',text:'I play piano.'};
  const b={userId:'b',streamId:'two',externalId:'b1',text:'I paint.'};
  return {feed,a,b,call,live,client,grants,advance:ms=>time+=ms};
}
test('same names, live revisions, a final-only speaker and spoken output stay distinct',async()=>{
  const {feed,a,b,call,live,advance}=fixture();
  feed.input({...a,text:''},true);
  feed.input({...a,text:'I play'},true);
  feed.input(b);
  assert.deepEqual(feed.read().rows.map(r=>r.partial),[true,false]);
  feed.input(a);
  feed.spoke('Nice!');
  assert.deepEqual(feed.read().rows.map(r=>[r.person,r.text]),[['person:a',a.text],['person:b',b.text],['self','Nice!']]);
  live.asr.speakers.set('a',{streamId:'new'});
  feed.input(a);
  assert.equal(feed.read().rows.length,2);
  advance(120001);
  assert.deepEqual(feed.read().rows,[]);
  for(let i=0;i<80;i++)feed.input(b);
  assert.equal(feed.read().rows.length,40);
  call.closed=true;
  assert.deepEqual(feed.read(),{active:false});
  live.lease.current={...call,closed:false};
  assert.deepEqual(feed.read().rows,[]);
});

test('access probe uses every listener, invalidates a stale audience and never falls back to one',async()=>{
  const {feed,a,client,call}=fixture();
  const probes=[];
  let resolve;
  client.snapshot=({users})=>{
    probes.push(users);
    if(probes.length===1)return new Promise(r=>resolve=r);
    return Promise.reject({status:403});
  };
  feed.input(a);
  assert.equal(feed.read().access,'checking');
  call.mics.set('c',{name:'Kai'});
  feed.read();
  resolve({revision:2});
  await tick();
  assert.equal(feed.read().access,'checking');
  await tick();
  assert.equal(feed.read().access,'restricted');
  assert.deepEqual(probes,[['a','b'],['a','b','c']]);
});

test('only a current source and speaker can trigger a link, no foreign memory or quote is returned',async()=>{
  const {feed,a,b,call,client,grants}=fixture();
  client.events=async()=>({events:[{kind:'memory_proposed',seq:8,entity_id:2}]});
  client.memory=async(id,{scope})=>({memory:{id,subject:scope.slice(2),status:'review',kind:'interest',value:'private'},
    evidence:[{transcript_id:11,speaker:'a',quote:'private'},{transcript_id:12,speaker:'b',quote:'private'}]});
  for(const [row,id] of [[a,11],[b,12]]){
    feed.input(row);
    feed.ingested({speaker:row.userId,scope:'g:'+row.userId,externalId:row.externalId},{id},call);
  }
  await tick();
  assert.deepEqual(feed.read().links,[]);
  await tick();
  const data=feed.read();
  assert.equal(data.access,'available');
  assert.deepEqual(data.links.map(l=>[l.row,l.node,l.category,l.review]),[[1,'memory:2','Interests',true],[2,'','Interests',true]]);
  assert.ok(!JSON.stringify(data).includes('private'));
  grants.delete('a');
  assert.equal(feed.read().links.length,1);
  call.mics.delete('b');
  assert.deepEqual(feed.read().links,[]);
});

test('an unrelated proposal or a grant revoked in flight cannot attach to a caption',async()=>{
  const {feed,a,client,call,grants}=fixture();
  client.events=async()=>({events:[{kind:'memory_proposed',seq:8,entity_id:7},{kind:'memory_proposed',seq:9,entity_id:8}]});
  let release;
  client.memory=async id=>{
    if(id===8)await new Promise(r=>release=r);
    return {memory:{id,subject:'a',kind:'fact',status:'review'},evidence:[{speaker:'a',transcript_id:id}]};
  };
  feed.input(a);
  feed.ingested({speaker:'a',scope:'g:a',externalId:'a1'},{id:8},call);
  await tick();
  feed.read();
  await tick();
  assert.deepEqual(feed.read().links,[]);
  grants.delete('a');
  release();
  await tick();
  assert.deepEqual(feed.read().links,[]);
});

test('caption age follows the final ASR update and the last played audio, not generation time',()=>{
  const {feed,a,call,advance}=fixture();
  feed.input(a,true);
  advance(6000);
  feed.input(a);
  feed.spoke('First sentence.');
  advance(2000);
  feed.spoke('Long second sentence.');
  advance(7000);
  call.lastOutput=15000;
  const rows=feed.read().rows;
  assert.deepEqual(rows.map(r=>r.sinceStart),[15000,9000,7000]);
  assert.deepEqual(rows.map(r=>r.age),[9000,9000,0]);
  advance(3400);
  assert.equal(feed.read().rows.at(-1).age,3400);
});

test('reply strip follows permitted speech, transcribing, errors and duplex without stale model labels',()=>{
  const {feed,a,live,call}=fixture(()=>'API · OpenRouter · test-model');
  const reply=()=>feed.read().reply;
  const sp=live.asr.speakers.get('a');
  assert.equal(reply().phase,'listening');
  call.mics.get('a').lastVoiceMs=performance.now();
  assert.equal(reply().phase,'mic');
  delete call.mics.get('a').lastVoiceMs;
  feed.input({...a,itemKey:'first',text:''},true);
  assert.equal(reply().phase,'hearing');
  sp.utterances=new Map([['first',{endMs:200}]]);
  assert.equal(reply().phase,'transcribing');
  live.cascade={replyStatus:()=>({phase:'generating',notice:'interrupted',elapsedMs:720})};
  assert.deepEqual(reply(),{phase:'generating',input:'transcribing',notice:'interrupted',
    elapsedMs:720,model:'API · OpenRouter · test-model'});
  feed.input(a);
  assert.equal(reply().input,'');
  live.cascade=null;
  sp.dead=true;
  assert.equal(reply().notice,'asr');
  call.profileOptOut=new Set(['a']);
  assert.equal(reply().notice,'');
  call.pipeline='duplex';
  call.output={buffer:Buffer.alloc(10)};
  assert.equal(reply().model,'Speech to speech');
  assert.equal(reply().phase,'speaking');
  call.modelPaused=true;
  assert.deepEqual(feed.read(),{active:false,paused:true});
});

test('builder badge follows the current grant and vanishes on opt-out or hangup',()=>{
  const {feed,a,call,grants}=fixture();
  feed.input(a);
  feed.ingested({speaker:'a',scope:'g:a',externalId:a.externalId},{id:8},call);
  grants.get('a').builder='processing';
  assert.equal(feed.read().builder,'processing');
  grants.get('a').builder='empty';
  assert.equal(feed.read().builder,'empty');
  grants.delete('a');
  assert.equal(feed.read().builder,undefined);
  call.closed=true;
  assert.deepEqual(feed.read(),{active:false});
});
