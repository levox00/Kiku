import {test} from 'node:test';
import assert from 'node:assert/strict';
import {EventEmitter} from 'node:events';
import {mkdtemp, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {Store, scope} from '../src/store.js';
import {LiveCalls} from '../src/live.js';
const A=scope('10','20'), B=scope('10','21');
async function store(t){
  const dir=await mkdtemp(join(tmpdir(),'haru-people-'));
  const s=new Store(dir);
  t.after(async()=>{try{s.close();}catch{}await rm(dir,{recursive:true,force:true,maxRetries:5,retryDelay:100});});
  return s;
}

test('one person per Discord user; a later transcript updates the same row', async t => {
  const s=await store(t);
  const first=s.notePerson(A,{userId:'42',name:'Alex',transcript:null});
  const second=s.notePerson(A,{userId:'42',name:'Alex',transcript:'hello there'});
  assert.equal(second.person.id,first.person.id);
  assert.equal(second.person.transcript,'hello there');
  assert.equal(s.list(A,'person').length,1);
  const events=s.eventsSince(0).filter(e=>e.type==='PersonSeen');
  assert.equal(events.length,2);
  assert.equal(events[0].transcript,null);
  assert.equal(events[1].transcript,'hello there');
  assert.equal(events[1].personId,first.person.id);
  assert.equal(events[1].label,'Alex');
  assert.equal(events[1].userId,'42');
});

test('an older Discord user is reused even after more than 100 other people', async t => {
  const s=await store(t);
  const first=s.notePerson(A,{userId:'42',name:'Old display'});
  for(let i=0;i<101;i++) s.notePerson(A,{userId:String(1000+i),name:'Someone'});
  s.db.prepare('UPDATE items SET updated=1 WHERE id=?').run(first.person.id);
  const again=s.notePerson(A,{userId:'42',name:'Renamed'});
  assert.equal(again.person.id,first.person.id);
  assert.equal(again.person.name,'Renamed');
  assert.equal(s.db.prepare("SELECT count(*) n FROM items WHERE scope=? AND kind='person' AND json_extract(body,'$.userId')=?").get(A,'42').n,1);
});

test('a Discord user keeps the same person record across store restarts and display changes', async t => {
  const dir=await mkdtemp(join(tmpdir(),'haru-restart-'));
  t.after(async()=>rm(dir,{recursive:true,force:true,maxRetries:5,retryDelay:100}));
  const before=new Store(dir);
  const id=before.notePerson(A,{userId:'42',name:'Old display'}).person.id;
  before.close();
  const after=new Store(dir);
  try {
    const person=after.notePerson(A,{userId:'42',name:'New display'}).person;
    assert.equal(person.id,id);
    assert.equal(person.name,'New display');
    assert.equal(after.list(A,'person').length,1);
  } finally { after.close(); }
});

test('transcripts are capped and identical repeats are deduped', async t => {
  const s=await store(t);
  const long='x'.repeat(2000);
  const r=s.notePerson(A,{userId:'42',name:'Alex',transcript:long});
  assert.equal(r.person.transcript.length,500);
  assert.equal(s.eventsSince(0).at(-1).transcript.length,160);
  const repeat=s.notePerson(A,{userId:'42',name:'Alex',transcript:long});
  assert.equal(repeat.repeated,true);
  assert.equal(s.eventsSince(0).filter(e=>e.type==='PersonSeen').length,1);
});

test('people are isolated by scope and user id', async t => {
  const s=await store(t);
  s.notePerson(A,{userId:'42',name:'Alex'});
  s.notePerson(A,{userId:'43',name:'Mira'});
  s.notePerson(B,{userId:'42',name:'Alex'});
  assert.equal(s.list(A,'person').length,2);
  assert.equal(s.list(B,'person').length,1);
});

test('captureText records the author, keeping a transcript only when memory is on', async t => {
  const s=await store(t);
  const first=s.captureText(A,'Alex likes tea',{name:'Alex'});
  assert.equal(first.state,'disabled');
  let [person]=s.list(A,'person');
  assert.equal(person.name,'Alex');
  assert.equal(person.transcript,'');
  assert.equal(s.eventsSince(0).filter(e=>e.type==='PersonSeen').at(-1).transcript,null);
  s.setPrefs(A,{autoMemory:true});
  s.captureText(A,'Alex plays bass',{name:'Alex'});
  [person]=s.list(A,'person');
  assert.equal(person.transcript,'Alex plays bass');
  assert.equal(s.list(A,'person').length,1,'a later message updates instead of duplicating');
});

test('an active per-user audio stream records the participant as a person', () => {
  const seen=[];
  const calls=Object.create(LiveCalls.prototype);
  calls.client={guilds:{cache:new Map([['10',{members:{cache:new Map([['20',{displayName:'Alex'}]])}}]])},users:{cache:new Map()}};
  calls.studio={store:{notePerson:(scope,person)=>seen.push([scope,person])}};
  calls.OpusScript=class { static Application={VOIP:2048}; constructor(){} delete(){} };
  calls.voice={EndBehaviorType:{Manual:0}};
  const subscription=new EventEmitter();subscription.destroy=()=>{};
  calls.log=()=>{};
  const s={guildId:'10',mics:new Map(),closed:false,connection:{receiver:{subscribe:()=>subscription}}};
  calls.attachMic(s,'20');
  assert.deepEqual(seen,[["10:20",{userId:'20',name:'Alex',transcript:null}]]);
  calls.detachMic(s,'20');
  assert.equal(s.mics.size,0);
});
