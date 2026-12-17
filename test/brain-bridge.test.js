import { test } from 'node:test';
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { mkdtemp, rm, readFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { startControlBridge } from '../setup/control-bridge.mjs';
import { brainBridgeHandlers, brainScope, brainAudience } from '../setup/brain-bridge.mjs';

const GUILD = '100000000000000001';
const OWNER = '1481652833072713901';
const GUEST = '1481652833072713902';
const SCOPE = `${GUILD}:${OWNER}`;

function fakeClient() {
  const calls = [];
  return {
    calls,
    health: async () => ({ status: 'ok' }),
    snapshot: async (a) => { calls.push(['snapshot', a]); return { revision: 1, nodes: [], edges: [] }; },
    events: async (a) => { calls.push(['events', a]); return { events: [], head: 0 }; },
    pending: async (a) => { calls.push(['pending', a]); return { sessions: [] }; },
    person: async (id, a) => { calls.push(['person', id, a]); return { id }; },
    memory: async (id, a) => { calls.push(['memory', id, a]); return { id }; },
    search: async (a) => { calls.push(['search', a]); return { results: [] }; },
    scopes: async () => ({ scopes: [] }),
    process: async (a) => { calls.push(['process', a]); return { commit: null }; },
    approve: async (a) => { calls.push(['approve', a]); return { approved: a.id }; },
    revoke: async (a) => { calls.push(['revoke', a]); return { revoked: true }; },
  };
}

test('scope and audience validation never trusts raw UI values', () => {
  assert.equal(brainScope(SCOPE), SCOPE);
  assert.throws(() => brainScope('@bot'), /Scope must look like/);
  assert.throws(() => brainScope('10:'), /Scope must look like/);
  assert.deepEqual(brainAudience('', SCOPE), [OWNER], 'defaults to the scope owner');
  assert.deepEqual(brainAudience([OWNER, GUEST, OWNER], SCOPE), [OWNER, GUEST]);
  assert.throws(() => brainAudience('abc', SCOPE), /17-20 digit/);
  assert.throws(() => brainAudience(Array.from({ length: 51 }, (_, i) => '1000000000000000' + String(i).padStart(2, '0')), SCOPE), /At most 50/);
});

test('authorized folders merge across pages but never across people or scopes',async()=>{
  const people=[OWNER,GUEST].map(user_id=>({kind:'person',id:'person:'+user_id,user_id}));
  const facts=(subject,id,folder_path)=>({id:'memory:'+id,kind:'memory',subject,folder_path,status:'review'});
  const first=[facts(OWNER,1,['Projects','Kiku']),facts(GUEST,2,['Projects','Kiku'])];
  const last=[facts(OWNER,3,['projects','KIKU']),facts(OWNER,4,null)];
  const client={snapshot:async({cursor})=>{
    const rows=cursor?last:first;
    return {revision:15,nodes:[...people,...rows],edges:rows.map(m=>({from:'person:'+m.subject,to:m.id,kind:'has_memory'})),
      has_more:!cursor,next_cursor:cursor?null:2};
  }};
  const render=scope=>brainBridgeHandlers({client,defaultScope:()=>scope})['/api/brain/snapshot']({
    method:'GET',url:new URL('http://localhost/api/brain/snapshot')});
  const result=await render(SCOPE);
  const folders=result.nodes.filter(n=>n.kind==='topic');
  assert.equal(folders.length,4);
  assert.deepEqual(folders.map(n=>n.weight),[2,2,1,1]);
  const parent=id=>result.edges.find(e=>e.to===id).from;
  assert.equal(parent('memory:1'),parent('memory:3'));
  assert.notEqual(parent('memory:1'),parent('memory:2'));
  assert.equal(parent(parent(parent('memory:1'))),'person:'+OWNER);
  assert.equal(parent('memory:4'),'person:'+OWNER);
  assert.equal(result.nodes.filter(n=>n.status==='review').length,4);
  assert.deepEqual(await render(SCOPE),result);
  const other=await render(GUILD+':'+GUEST);
  assert.ok(!other.nodes.some(n=>folders.some(f=>f.id===n.id)));
});

test('multi-page graph retries when its service revision changes', async () => {
  const calls=[];
  const client={snapshot:async args=>{calls.push(args);const n=calls.length;if(n===1)return {revision:1,nodes:[{id:'p'}],edges:[],has_more:true,next_cursor:1};if(n===2)return {revision:2,nodes:[],edges:[],has_more:false};if(n===3)return {revision:2,nodes:[{id:'p'}],edges:[],has_more:true,next_cursor:1};return {revision:2,nodes:[{id:'p'},{id:'m'}],edges:[{id:'e',from:'p',to:'m'}],has_more:false};}};
  const handler=brainBridgeHandlers({client,defaultScope:()=>SCOPE})['/api/brain/snapshot'];
  const result=await handler({method:'GET',url:new URL('http://localhost/api/brain/snapshot')});
  assert.equal(result.revision,2);assert.deepEqual(result.nodes.map(n=>n.id),['p','m']);assert.equal(result.edges.length,1);assert.equal(calls.length,4);
});

test('bridge proxies brain reads and token-gates mutations', async (t) => {
  const dir = await mkdtemp(join(tmpdir(), 'haru-brain-bridge-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const client = fakeClient();
  const bridge = startControlBridge({ dataDir: dir, port: 0, log: () => {}, handlers: brainBridgeHandlers({ client, defaultScope: () => SCOPE }) });
  if (!bridge.server.listening) await once(bridge.server, 'listening');
  t.after(() => bridge.close());
  const base = `http://127.0.0.1:${bridge.port}`;
  const token = (await readFile(bridge.tokenFile, 'utf8')).trim();

  const headers = { authorization: `Bearer ${token}` };
  assert.equal((await fetch(`${base}/api/brain/avatars?ids=${OWNER}`)).status, 401);
  const snapshot = await (await fetch(`${base}/api/brain/service/snapshot?scope=${SCOPE}&users=${OWNER},${GUEST}`, {headers})).json();
  assert.equal(snapshot.ok, true);
  assert.equal(snapshot.revision, 1);
  assert.deepEqual(client.calls.at(-1), ['snapshot', { scope: SCOPE, users: [OWNER, GUEST] }]);

  const graph=await (await fetch(`${base}/api/brain/snapshot?scope=${SCOPE}&users=${OWNER}`,{headers})).json();
  assert.equal(graph.revision,1);assert.deepEqual(client.calls.at(-1),['snapshot',{scope:SCOPE,users:[OWNER],limit:2000,cursor:undefined}]);
  const events=await (await fetch(`${base}/api/brain/events?scope=${SCOPE}&users=${OWNER}&since=4`,{headers})).json();
  assert.deepEqual(events.events,[]);assert.deepEqual(client.calls.at(-1),['events',{after:4,scope:SCOPE,users:[OWNER],limit:200}]);
  await fetch(`${base}/api/brain/node/person%3A${OWNER}?scope=${SCOPE}&users=${OWNER}`,{headers});
  assert.deepEqual(client.calls.at(-1),['person',OWNER,{scope:SCOPE,users:[OWNER]}]);

  const person = await (await fetch(`${base}/api/brain/service/person/42?scope=${SCOPE}`, {headers})).json();
  assert.equal(person.ok, true);
  assert.deepEqual(client.calls.at(-1), ['person', '42', { scope: SCOPE, users: [OWNER] }]);

  const denied = await fetch(`${base}/api/brain/service/approve`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ scope: SCOPE, id: 3 }) });
  assert.equal(denied.status, 401);
  assert.equal(client.calls.filter(([name]) => name === 'approve').length, 0, 'no unauthenticated mutation reaches the brain');

  const approved = await fetch(`${base}/api/brain/service/approve`, { method: 'POST', headers: { 'content-type': 'application/json', authorization: `Bearer ${token}` }, body: JSON.stringify({ scope: SCOPE, id: 3 }) });
  assert.equal(approved.status, 200);
  assert.deepEqual(await approved.json(), { ok: true, approved: 3 });
  assert.deepEqual(client.calls.at(-1), ['approve', { scope: SCOPE, id: 3 }]);

  const bad = await fetch(`${base}/api/brain/service/snapshot?scope=not-a-scope`, {headers});
  assert.equal(bad.status, 500);
  assert.match((await bad.json()).error, /Scope must look like/);
});

test('scoped vocabulary branches from the AI and inside jokes from their speaker',async()=>{
  const {projectBrainFolders}=await import('../setup/brain-bridge.mjs');
  const person={id:'person:a',kind:'person'};
  const slang={id:'memory:1',kind:'memory',subject:'a',memory_kind:'communication',predicate:'slang',
    folder_path:['Vocabulary','Slang'],status:'review'};
  const joke={...slang,id:'memory:2',predicate:'inside_joke',folder_path:['Communication','Inside jokes']};
  const graph=projectBrainFolders('demo:a',3,new Map([person,slang,joke].map(n=>[n.id,n])),
    new Map([slang,joke].map(n=>[n.id,{from:person.id,to:n.id,kind:'has_memory'}])));
  const trace=node=>graph.edges.find(e=>e.to===node)?.from;
  assert.equal(trace(trace(trace(slang.id))),'self');
  assert.equal(trace(trace(trace(joke.id))),person.id);
  assert.equal(trace(person.id),'self');
  assert.equal(slang.subject,'a');
  assert.equal(slang.status,'review');
});
