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
    snapshot: async (a) => { calls.push(['snapshot', a]); return { revision: 1, nodes: [] }; },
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
  const snapshot = await (await fetch(`${base}/api/brain/service/snapshot?scope=${SCOPE}&users=${OWNER},${GUEST}`, {headers})).json();
  assert.equal(snapshot.ok, true);
  assert.equal(snapshot.revision, 1);
  assert.deepEqual(client.calls.at(-1), ['snapshot', { scope: SCOPE, users: [OWNER, GUEST] }]);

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
