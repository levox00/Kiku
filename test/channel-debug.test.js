import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,readFileSync,rmSync,writeFileSync,existsSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {EventEmitter} from 'node:events';
import {ChannelDebug} from '../src/channel-debug.js';
import {LiveCalls} from '../src/live.js';
import {Cascade} from '../src/cascade.js';

function setup(t){
  const dir=mkdtempSync(join(tmpdir(),'kiku-trace-'));
  t.after(()=>rmSync(dir,{recursive:true,force:true}));
  const config={guild:'server',operator:'me',models:()=>({dialog:'dialog-test',voice:'api-fish',key:'private'})};
  const trace=new ChannelDebug(dir,config);
  const call={guildId:'server',channelId:'ch',pipeline:'cascade',mics:new Map([['me',{}],['guest',{}]])};
  const input={userId:'me',text:'Hi there',streamId:'current',name:'Alex'};
  return {dir,trace,call,input,config};
}

test('debug defaults off, authenticated settings persist and are bound to one account and guild',t=>{
  const {trace,dir,config,call,input}=setup(t);
  assert.equal(trace.enabled,false);
  assert.equal(trace.begin(call,input),undefined);
  assert.equal(existsSync(trace.dir),false);
  assert.throws(()=>trace.handle(call,{method:'GET',auth:false}),/Unauthorized/);
  assert.throws(()=>trace.handle(call,{method:'POST',auth:true,body:{action:'save',enabled:'yes'}}));
  trace.handle(call,{method:'POST',auth:true,body:{action:'save',enabled:true,personal:true}});
  const again=new ChannelDebug(dir,config);
  assert.ok(again.allowed(call,'me'));
  assert.ok(!again.allowed(call,'guest'));
  assert.ok(!again.allowed({...call,local:true},'me'));
  assert.ok(!again.allowed({...call,guildId:'other'},'me'));
  assert.ok(!new ChannelDebug(dir,{...config,operator:'other'}).personal);
  assert.equal(again.handle(call,{method:'GET',auth:true}).recent,undefined);
  again.begin(call,input);
  const reopened=new ChannelDebug(dir,config);
  assert.equal(reopened.handle(call,{method:'POST',auth:true,body:{action:'recent'}}).recent[0].text,input.text);
});

test('each guest chooses independently, stale callbacks and reconnected microphones cannot keep writing',t=>{
  const {trace,call,input}=setup(t);
  trace.save(true,true);
  const guest={...input,userId:'guest',name:'Sam'};
  assert.equal(trace.begin(call,guest),undefined);
  trace.consent(call,'guest',true);
  const log=trace.begin(call,guest);
  log('reply','Hi Sam');
  trace.consent(call,'guest',false);
  trace.consent(call,'guest',true);
  log('reply','stale');
  call.mics.set('guest',{});
  assert.equal(trace.begin(call,guest),undefined);
  const self=trace.begin(call,input);
  trace.save(false,true);
  self('reply','stale');
  assert.deepEqual(trace.recent.map(v=>v.event),['input','reply','input']);
});

test('purge respects retention, ignores unrelated files and invalidates outstanding writes',t=>{
  const {trace,call,input}=setup(t);
  trace.save(true,true);
  const log=trace.begin(call,{...input,text:'token=hidden Bearer secret'});
  const file=join(trace.dir,trace.files()[0]);
  assert.doesNotMatch(readFileSync(file,'utf8'),/secret|hidden|private/);
  writeFileSync(join(trace.dir,'keep.txt'),'keep');
  trace.handle(call,{method:'POST',auth:true,body:{action:'clear',confirm:true}});
  log('reply','late');
  assert.equal(trace.recent.length,0);
  assert.equal(trace.files().length,0);
  trace.begin(call,input);
  trace.now=()=>Date.now()+8*86400000;
  trace.prune();
  assert.equal(trace.files().length,0);
  assert.ok(existsSync(join(trace.dir,'keep.txt')));
});

test('Discord ASR final through Cascade logs spoken reply, playback marker and timing, excluding reasoning',async t=>{
  const {trace,call,input}=setup(t);
  trace.save(true,true);
  const client=Object.assign(new EventEmitter(),{user:{id:'bot'}});
  const c=new Cascade({audience:()=>[{id:'me',name:'Alex'}],scopeFor:id=>'server:'+id,
    brain:{retrieve:async()=>[]},tts:{sampleRate:24000,async *synthesize(){yield Buffer.alloc(960,4);}},
    play:async (_,meta)=>meta.onFirstPlayout?.(),
    fetchImpl:async()=>Response.json({choices:[{message:{content:'<think>private</think>Hello Alex!'}}]})});
  const live=new LiveCalls({client,channelDebug:trace,cascade:c,asr:{enabled:true,speakers:new Map([['me',{streamId:'current'}]])}});
  live.lease.current=call;
  c.beginSession({sessionId:'discord:server:now',ownerId:'me'});
  live.onTranscript(input);
  await c.drain();
  const events=trace.view(call,true).recent;
  assert.deepEqual(events.map(x=>x.event),['generated','playback-start','reply','input']);
  assert.ok(Number.isFinite(events[0].firstAudioMs));
  assert.equal(events[1].text,'Hello Alex!');
  assert.doesNotMatch(JSON.stringify(events),/private/);
  c.close();
});
