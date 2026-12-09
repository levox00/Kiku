import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {Store, scope} from '../src/store.js';
const A=scope('10','20'), B=scope('10','21');
async function store(t){
  const dir=await mkdtemp(join(tmpdir(),'haru-events-'));
  const s=new Store(dir);
  t.after(async()=>{try{s.close();}catch{}await rm(dir,{recursive:true,force:true,maxRetries:5,retryDelay:100});});
  return s;
}
test('a stored memory emits one durable event with a monotonic sequence',async t=>{
  const s=await store(t);
  const r=s.remember(A,{category:'food',content:'Alex likes tea'});
  const events=s.eventsSince(0);
  assert.equal(events.length,1);
  const [e]=events;
  assert.equal(e.type,'MemoryCreated');
  assert.equal(e.seq,1);
  assert.equal(e.scope,A);
  assert.equal(e.kind,'memory');
  assert.equal(e.id,r.memory.id);
  assert.equal(typeof e.id,'string');
  assert.equal(s.eventHead(),1);
});
test('a rolled back write emits no event',async t=>{
  const s=await store(t);
  const c=s.create(A,'character',{name:'X'});
  const before=s.eventHead();
  assert.throws(()=>s.update(A,'character',c.id,{name:'Y'},c.rev+5));
  assert.equal(s.eventHead(),before);
  assert.equal(s.eventsSince(before).length,0);
});
test('pin, archive and delete each appear as their own event',async t=>{
  const s=await store(t);
  const m=s.remember(A,{category:'food',content:'tea'}).memory;
  s.pinMemory(A,m.id,true);
  s.forgetMemory(A,m.id);
  const types=s.eventsSince(0).map(e=>e.type);
  assert.deepEqual(types,['MemoryCreated','MemoryUpdated','MemoryArchived']);
  assert.deepEqual(s.eventsSince(1,{limit:1})[0].changed,['pinned']);
  const fresh=s.get(A,'memory',m.id);
  s.remove(A,'memory',m.id,fresh.rev);
  assert.equal(s.eventsSince(3)[0].type,'MemoryDeleted');
});
test('retrieval emits the ids it actually selected',async t=>{
  const s=await store(t);
  s.remember(A,{category:'food',content:'Alex likes tea'});
  s.remember(A,{category:'music',content:'Alex plays bass'});
  const before=s.eventHead();
  const ranked=s.retrieve(A,{query:'tea'});
  assert.ok(ranked.length>0);
  const e=s.eventsSince(before).find(x=>x.type==='MemoryRetrieved');
  assert.ok(e,'retrieval event missing');
  assert.deepEqual(e.ids,ranked.map((m)=>m.id));
  assert.equal(e.count,ranked.length);
});
test('bulk clears report the ids they removed and are scoped',async t=>{
  const s=await store(t);
  const a=s.remember(A,{category:'food',content:'tea'}).memory;
  s.remember(B,{category:'food',content:'coffee'});
  const before=s.eventHead();
  s.clearAllMemories(A);
  const e=s.eventsSince(before).find(x=>x.type==='MemoryDeleted');
  assert.ok(e);
  assert.deepEqual(e.ids,[a.id]);
  assert.equal(e.scope,A);
  assert.equal(s.eventsSince(before,{scope:B}).length,0,'another scope sees nothing');
});
test('events survive a reopen and the sequence continues',async t=>{
  const dir=await mkdtemp(join(tmpdir(),'haru-events-'));
  let s=new Store(dir);
  s.remember(A,{category:'food',content:'tea'});
  s.close();
  s=new Store(dir);
  t.after(async()=>{try{s.close();}catch{}await rm(dir,{recursive:true,force:true,maxRetries:5,retryDelay:100});});
  assert.equal(s.eventsSince(0).length,1);
  s.remember(A,{category:'food',content:'coffee'});
  assert.equal(s.eventHead(),2);
  assert.equal(s.eventsSince(1)[0].seq,2);
});