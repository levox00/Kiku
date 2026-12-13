import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { BrainClient, BrainError, DEFAULT_BRAIN_URL } from '../src/brain-client.js';

async function serve(t, handler) {
  const server = createServer(handler);
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise((done) => { server.closeAllConnections?.(); server.close(done); }));
  return { server, url: `http://127.0.0.1:${server.address().port}` };
}

test('defaults to the local brain service and validates arguments', async () => {
  const client = new BrainClient({ fetchImpl: async () => { throw new Error('no'); } });
  assert.equal(client.url, DEFAULT_BRAIN_URL);
  await assert.rejects(client.person('bad id'), (e) => e instanceof BrainError && e.code === 'brain_bad_argument');
  await assert.rejects(client.memory(''), (e) => e.code === 'brain_bad_argument');
});

test('scoped reads forward the audience and parse JSON', async (t) => {
  const seen = [];
  const { url } = await serve(t, (req, res) => {
    seen.push(new URL(req.url, 'http://x'));
    res.writeHead(200, { 'content-type': 'application/json' });
    res.end(JSON.stringify({ revision: 7, nodes: [], edges: [] }));
  });
  const client = new BrainClient({ baseUrl: url });
  const out = await client.snapshot({ scope: '10:20', users: ['20', '30'] });
  assert.equal(out.revision, 7);
  const q = seen[0].searchParams;
  assert.equal(q.get('scope'), '10:20');
  assert.equal(q.get('users'), '20,30');
  assert.deepEqual(q.getAll('user'), ['20', '30']);
  await client.events({ after: 12, scope: '10:20', users: ['20'], limit: 50 });
  assert.equal(seen[1].pathname, '/events');
  assert.equal(seen[1].searchParams.get('after'), '12');
  assert.equal(seen[1].searchParams.get('limit'), '50');
});

test('voice-only prefilter skips acknowledgements, routine checks and explicit privacy requests before any HTTP call', async () => {
  const client = new BrainClient();
  const sent = [];
  client.ingest = async segment => sent.push(segment);
  for (const text of ['...', 'Ähm, ja, okay!', 'mhm', 'Hello Kiku', 'Thanks!', 'How are you?', 'Kiku, can you hear me now?',
    'Gute Nacht!', 'Hey Kiku, kannst du mich hören?', 'Mic check', 'Test eins zwei drei', 'Don’t save this, I like jazz.',
    'Bitte nicht merken, mein Projekt heißt Kiku.', 'My password is fake-test-value']) {
    assert.deepEqual(await client.ingestCallSegment({text}), {skipped:true});
  }
  assert.equal(sent.length,0);
  for (const text of ['Hi! I use a 5070.', 'Kannst du dir merken, dass ich Jazz mag?', 'My name is Jo.',
    'No, my GPU is a 5070.', 'Nein, eigentlich mag ich Tee.', 'Me gusta la música.']) {
    const segment = {scope:'10:20', speaker:'20', externalId:'asr:20:1', text};
    await client.ingestCallSegment(segment);
    assert.equal(sent.at(-1), segment);
  }
});

test('ingest sends the starter field names and an external id', async (t) => {
  const bodies = [];
  const { url } = await serve(t, async (req, res) => {
    let raw = '';
    for await (const chunk of req) raw += chunk;
    bodies.push(JSON.parse(raw));
    res.writeHead(200, { 'content-type': 'application/json' });
    res.end(JSON.stringify({ id: 1 }));
  });
  const client = new BrainClient({ baseUrl: url });
  await client.ingest({ scope: '10:20', session: 'call-1', speaker: '20', externalId: 'asr:20:1', atMs: 1234, text: 'Hello' });
  assert.deepEqual(bodies[0], { scope: '10:20', session: 'call-1', speaker: '20', external_id: 'asr:20:1', at_ms: 1234, text: 'Hello' });
});

test('voice state uses the service contract and rejects invalid flags', async t => {
  let seen;
  const {url}=await serve(t,async(req,res)=>{let raw='';for await(const chunk of req)raw+=chunk;seen={path:req.url,body:JSON.parse(raw)};res.writeHead(200,{'content-type':'application/json'});res.end('{}');});
  const client=new BrainClient({baseUrl:url});
  await client.voiceState({voiceBusy:true,callEnded:false,rememberRequested:false,freeVramMib:2048});
  assert.deepEqual(seen,{path:'/voice',body:{voice_busy:true,call_ended:false,remember_requested:false,free_vram_mib:2048}});
  await assert.rejects(client.voiceState({voiceBusy:'yes'}),e=>e.code==='brain_bad_argument');
  await assert.rejects(client.voiceState({freeVramMib:-1}),e=>e.code==='brain_bad_argument');
});

test('non-2xx responses raise a BrainError with status, never leaking the query', async (t) => {
  const { url } = await serve(t, (req, res) => { res.writeHead(403, { 'content-type': 'text/plain' }); res.end('denied'); });
  const client = new BrainClient({ baseUrl: url });
  await assert.rejects(client.search({ scope: '10:20', users: ['20'], query: 'private words' }), (e) => {
    assert.ok(e instanceof BrainError);
    assert.equal(e.code, 'brain_http_error');
    assert.equal(e.status, 403);
    assert.match(e.message, /403/);
    assert.doesNotMatch(e.message, /private words/);
    return true;
  });
});

test('a silent service times out quickly instead of hanging the caller', async (t) => {
  const { url } = await serve(t, () => { /* never answers */ });
  const client = new BrainClient({ baseUrl: url, timeoutMs: 40 });
  const started = Date.now();
  await assert.rejects(client.health(), (e) => e.code === 'brain_timeout');
  assert.ok(Date.now() - started < 1000);
});

test('no server yields brain_unreachable, and available() never throws', async () => {
  const server = createServer();
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const port = server.address().port;
  await new Promise((r) => server.close(r));
  const client = new BrainClient({ baseUrl: `http://127.0.0.1:${port}`, timeoutMs: 200 });
  await assert.rejects(client.status(), (e) => e.code === 'brain_unreachable');
  assert.equal(await client.available(100), false);
});

test('invalid JSON is reported as brain_bad_json', async (t) => {
  const { url } = await serve(t, (req, res) => { res.writeHead(200, { 'content-type': 'application/json' }); res.end('not json'); });
  const client = new BrainClient({ baseUrl: url });
  await assert.rejects(client.health(), (e) => e.code === 'brain_bad_json');
});

test('revoke uses the service field name user', async (t) => {
  const bodies = [];
  const { url } = await serve(t, async (req, res) => {
    let raw = '';
    for await (const chunk of req) raw += chunk;
    bodies.push(JSON.parse(raw));
    res.writeHead(200, { 'content-type': 'application/json' });
    res.end('{"ok":true}');
  });
  const client = new BrainClient({ baseUrl: url });
  await client.revoke({ scope: '10:20', userId: '30' });
  assert.deepEqual(bodies[0], { scope: '10:20', user: '30' });
});

test('retrieval uses scoped search with the actual audience', async (t) => {
  let request;
  const { url } = await serve(t, (req, res) => {
    request = new URL(req.url, 'http://x');
    res.writeHead(200, { 'content-type': 'application/json' });
    res.end(JSON.stringify({ memories: [{ predicate: 'likes', value: 'coffee' }] }));
  });
  const result = await new BrainClient({ baseUrl: url }).retrieve({scope:'10:20', users:['20','30'], query:'coffee', limit:4});
  assert.equal(request.pathname, '/search');
  assert.deepEqual(request.searchParams.getAll('user'), ['20','30']);
  assert.equal(result.memories[0].value, 'coffee');
});
