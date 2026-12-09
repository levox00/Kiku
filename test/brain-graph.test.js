import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {Store, scope} from '../src/store.js';
import {projectGraph, nodeDetails} from '../src/brain-graph.js';
const A=scope('10','20'), B=scope('10','21');
async function store(t){
  const dir=await mkdtemp(join(tmpdir(),'haru-graph-'));
  const s=new Store(dir);
  t.after(async()=>{try{s.close();}catch{}await rm(dir,{recursive:true,force:true,maxRetries:5,retryDelay:100});});
  return s;
}
async function seed(t){
  const s=await store(t);
  const c=s.create(A,'character',{name:'Haru',description:'Warm'});
  s.setPrefs(A,{character:c.id});
  s.personality(A,{mode:'adaptive',stable:{traits:'Curious'}});
  const m1=s.remember(A,{category:'food',content:'Alex likes tea',about:'Alex',kind:'fact',keywords:['food','tea']}).memory;
  const m2=s.remember(A,{category:'music',content:'Alex plays bass',about:'Alex',kind:'preference',keywords:['music']}).memory;
  const m3=s.remember(B,{category:'food',content:'Mira likes coffee',about:'Mira',kind:'fact',keywords:['food']}).memory;
  s.notePerson(A,{userId:'20',name:'Alex'});
  s.notePerson(B,{userId:'21',name:'Mira'});
  return {s,m1,m2,m3};
}

test('the graph projects real memories, people and tags with stable ids', async t => {
  const {s,m1,m2,m3}=await seed(t);
  const g=projectGraph(s);
  const ids=new Set(g.nodes.map((n)=>n.id));
  assert.ok(ids.has('self'));
  assert.ok(ids.has('person:20'));
  assert.ok(ids.has('person:21'));
  for(const m of [m1,m2,m3])assert.ok(ids.has('memory:'+m.id));
  assert.ok(ids.has('topic:food'));
  assert.ok(ids.has('topic:tea'));
  assert.equal(g.revision,s.eventHead());
  assert.ok(g.edges.every((e)=>e.kind&&e.from&&e.to));
  assert.ok(g.nodes.every((n)=>Number.isInteger(n.weight)));
  const edge=(from,to,kind)=>g.edges.find((e)=>e.kind===kind&&e.from===from&&e.to===to);
  assert.ok(edge('person:20','memory:'+m1.id,'person-memory'));
  assert.ok(edge('person:21','memory:'+m3.id,'person-memory'));
  assert.ok(edge('memory:'+m1.id,'topic:food','memory-topic'));
  assert.equal(g.nodes.find((n)=>n.id==='memory:'+m1.id).subtype,'fact');
});

test('a scoped graph never leaks another user\'s private memories', async t => {
  const {s,m1,m2,m3}=await seed(t);
  const g=projectGraph(s,{scope:A});
  const ids=new Set(g.nodes.map((n)=>n.id));
  assert.ok(ids.has('memory:'+m1.id));
  assert.ok(ids.has('memory:'+m2.id));
  assert.ok(!ids.has('memory:'+m3.id));
  assert.ok(!ids.has('person:21'));
  assert.ok(ids.has('person:20'));
});

test('the revision advances when the outbox grows', async t => {
  const {s}=await seed(t);
  const before=projectGraph(s).revision;
  s.remember(A,{category:'food',content:'A new fact',keywords:['new']});
  assert.ok(projectGraph(s).revision>before);
});

test('node details serve person, memory, self and topic inspectors', async t => {
  const {s,m1,m2}=await seed(t);
  const person=nodeDetails(s,'person:20');
  assert.equal(person.ok,true);
  assert.equal(person.person.userId,'20');
  assert.equal(person.person.name,'Alex');
  assert.ok(person.memories.fact.some((x)=>x.id===m1.id));
  assert.ok(person.memories.preference.some((x)=>x.id===m2.id));
  const memory=nodeDetails(s,'memory:'+m1.id);
  assert.equal(memory.ok,true);
  assert.equal(memory.memory.content,'Alex likes tea');
  assert.deepEqual(memory.memory.keywords,['food','tea']);
  assert.equal(memory.memory.kind,'fact');
  assert.ok(memory.memory.source);
  const self=nodeDetails(s,'self',{scope:A});
  assert.equal(self.ok,true);
  assert.equal(self.self.identity.name,'Kiku');
  assert.equal(self.self.character.name,'Haru');
  assert.equal(self.self.personality.stable.traits,'Curious');
  const topic=nodeDetails(s,'topic:food');
  assert.equal(topic.ok,true);
  assert.equal(topic.topic.tag,'food');
  assert.ok(topic.topic.memories.some((x)=>x.id===m1.id));
  assert.equal(nodeDetails(s,'nope').ok,false);
});

test('a deleted memory disappears from the graph and the inspector', async t => {
  const {s,m1}=await seed(t);
  const row=s.get(A,'memory',m1.id);
  s.remove(A,'memory',m1.id,row.rev);
  assert.ok(!projectGraph(s).nodes.some((n)=>n.id==='memory:'+m1.id));
  assert.equal(nodeDetails(s,'memory:'+m1.id).ok,false);
});

test('MemoryCreated and MemoryUpdated carry the memory id and entity refs', async t => {
  const {s,m2}=await seed(t);
  const created=s.eventsSince(0).find((e)=>e.type==='MemoryCreated'&&e.memoryId===m2.id);
  assert.ok(created);
  assert.equal(created.personId,'20');
  assert.deepEqual(created.topics,['music']);
  s.pinMemory(A,m2.id,true);
  const updated=s.eventsSince(0).filter((e)=>e.type==='MemoryUpdated').at(-1);
  assert.equal(updated.memoryId,m2.id);
  assert.equal(updated.personId,'20');
  assert.deepEqual(updated.changed,['pinned']);
});
