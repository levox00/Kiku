import test from 'node:test';
import assert from 'node:assert/strict';
import { EventEmitter, once } from 'node:events';
import { mkdtempSync, readFileSync, writeFileSync, existsSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { startControlBridge } from '../setup/control-bridge.mjs';
import { safeEnv } from '../setup/config.mjs';
import {
  acquireLauncherLock, connectStudioBot, startupStatus, studioHostEnv, studioLifecycle,
  studioMarker, takeStudioSession, watchStudioParent,
} from '../setup/studio-session.mjs';

const key = '0123456789abcdef'.repeat(2);
const other = 'fedcba9876543210'.repeat(2);
const events = {ClientReady:'ready', ShardDisconnect:'disconnected'};
const owner = {key, parent:0};
const temp = t => {
  const dir = mkdtempSync(join(tmpdir(), 'kiku-session-'));
  t.after(() => rmSync(dir, {recursive:true, force:true, maxRetries:5}));
  return dir;
};

function fixture(t, session = owner) {
  const f = {online:false, busy:false, stops:0, parentAlive:true, log:[]};
  f.life = studioLifecycle({
    session, connected:() => f.online, busy:() => f.busy, shutdown:() => { f.stops++; f.onStop?.(); },
    write:line => f.log.push(line), exists:() => f.parentAlive,
  });
  t.after(() => f.life.closing());
  return f;
}

async function bridge(t, session, routes = {}) {
  const f = fixture(t, session);
  const dataDir = temp(t);
  const control = startControlBridge({dataDir, port:0, log:() => {}, handlers:f.life.handlers(routes)});
  if (!control.server.listening) await once(control.server, 'listening');
  t.after(() => control.close());
  const base = `http://127.0.0.1:${control.port}`;
  const bearer = readFileSync(control.tokenFile, 'utf8');
  f.close = control.close;
  f.request = async (path, method, value, auth = true, header) => {
    const headers = {};
    if (auth) headers.authorization = 'Bearer ' + bearer;
    if (header != null) headers['X-Kiku-Session'] = header;
    const res = await fetch(base + path, {method, headers, body:value && JSON.stringify(value)});
    const text = await res.text();
    assert.ok(!text.includes(key) && !text.includes(other) && !text.includes(bearer));
    return {status:res.status, body:JSON.parse(text)};
  };
  f.status = async header => (await f.request('/api/discord', 'GET', null, true, header)).body;
  f.stop = session => f.request('/api/discord/stop', 'POST', {session});
  return f;
}

test('session variables are consumed before spawning workers and forwarded only to the bundled host', t => {
  const root = temp(t);
  const env = {KIKU_STUDIO_SESSION:key, KIKU_STUDIO_PARENT:'100', PATH:'fixtures'};
  assert.deepEqual(safeEnv(env), {PATH:'fixtures'});
  const session = takeStudioSession(env);
  assert.deepEqual(env, {PATH:'fixtures'});
  const host = studioHostEnv(root, join(root, 'setup', 'studio-host.mjs'), session);
  assert.deepEqual(takeStudioSession(host), {key, parent:100});
  assert.deepEqual(host, {});
  assert.throws(() => studioHostEnv(root, join(root, 'other.mjs'), session), e => startupStatus(e) === 'custom');
  assert.deepEqual(studioHostEnv(root, join(root, 'other.mjs'), null), {});
  assert.equal(takeStudioSession({KIKU_STUDIO_PARENT:'100'}), null);
  for (const invalid of [{KIKU_STUDIO_SESSION:'broken'}, {KIKU_STUDIO_SESSION:key,KIKU_STUDIO_PARENT:'-1'}]) {
    assert.throws(() => takeStudioSession(invalid), e => startupStatus(e) === 'config' && !e.message.includes(key));
    assert.deepEqual(invalid, {});
  }
});

test('launcher lock excludes a second startup before bridge readiness, recovers dead owners and preserves a replacement', t => {
  const root = temp(t), path = join(root, 'data', 'launcher.lock');
  const release = acquireLauncherLock(root);
  const body = readFileSync(path, 'utf8');
  assert.deepEqual(Object.keys(JSON.parse(body)).sort(), ['pid','started']);
  assert.throws(() => acquireLauncherLock(root, () => true), e => startupStatus(e) === 'locked');
  assert.equal(readFileSync(path, 'utf8'), body);
  writeFileSync(path, JSON.stringify({pid:12345, started:1}));
  release();
  assert.ok(existsSync(path));
  const releaseNew = acquireLauncherLock(root, pid => pid !== 12345);
  releaseNew();
  assert.ok(!existsSync(path));
  assert.ok(!existsSync(path + '.recover'));
});

test('manual hosts report readiness but never belong to any Studio or accept shutdown', async t => {
  const f = await bridge(t, null);
  f.life.login();
  f.life.registering();
  f.online = true;
  f.life.ready();
  assert.deepEqual(await f.status(key), {ok:true, ready:true, managed:false, owned:false, phase:'ready'});
  assert.equal((await f.stop(key)).status, 403);
  assert.equal((await f.stop('')).status, 403);
  assert.equal(f.stops, 0);
  assert.deepEqual(f.log, []);
});

test('control token and session are independent, and stop never accepts GET, a query parameter or only a header', async t => {
  const f = await bridge(t);
  const path = '/api/discord';
  assert.equal((await f.request(path, 'GET', null, false, key)).status, 401);
  assert.equal((await f.request(path + '/stop', 'GET', null, false)).status, 401);
  assert.equal((await f.request(path + '/stop', 'POST', {session:key}, false)).status, 401);
  assert.equal((await f.request(path + '/stop', 'GET', null, true, key)).status, 405);
  assert.equal((await f.request(path, 'POST', {session:key})).status, 405);
  assert.equal((await f.request(path + '/stop?session=' + key, 'POST', {}, true, key)).status, 403);
  for (const bad of [null, 1, [key], other, key + '00', '']) {
    assert.deepEqual(await f.stop(bad), {status:403, body:{ok:false,error:'not_owned'}});
  }
  assert.deepEqual(await f.status(), {ok:true, ready:false, managed:true, owned:false, phase:'login'});
  assert.equal((await f.status(other)).owned, false);
  assert.equal((await f.status(key)).owned, true);
  assert.equal(f.stops, 0);
});

test('login and every command registration must finish before reporting ready, and reconnects are visible', async t => {
  const f = await bridge(t);
  const client = new EventEmitter(), calls = [];
  const login = Promise.withResolvers(), last = Promise.withResolvers(), started = Promise.withResolvers();
  client.login = () => login.promise;
  client.guilds = {fetch:async () => ({commands:{create:async command => {
    calls.push(command);
    if (command === 'two') { started.resolve(); await last.promise; }
  }}})};
  f.life.login();
  const start = connectStudioBot({client, events, guildId:'fixture', token:'synthetic', commands:['one','two'], lifecycle:f.life});
  f.online = true;
  client.emit('ready');
  assert.equal((await f.status(key)).phase, 'login');
  login.resolve();
  await started.promise;
  assert.deepEqual(await f.status(key), {ok:true, ready:false, managed:true, owned:true, phase:'registering'});
  last.resolve();
  await start;
  assert.deepEqual(calls, ['one','two']);
  assert.equal((await f.status(key)).ready, true);
  f.online = false;
  assert.deepEqual(await f.status(key), {ok:true, ready:false, managed:true, owned:true, phase:'reconnecting'});
  assert.deepEqual(f.log, ['KIKU_STUDIO_STATUS=login','KIKU_STUDIO_STATUS=registering','KIKU_STUDIO_STATUS=ready']);
});

test('an active call, job or asynchronous bridge write prevents shutdown and new writes are blocked after acceptance', async t => {
  const pending = Promise.withResolvers(), started = Promise.withResolvers();
  const f = await bridge(t, owner, {'/api/job':async () => { started.resolve(); await pending.promise; return {ok:true}; }});
  f.busy = true;
  assert.deepEqual(await f.stop(key), {status:409, body:{ok:false,error:'busy'}});
  f.busy = false;
  const job = f.request('/api/job', 'POST', {});
  await started.promise;
  assert.equal((await f.stop(key)).status, 409);
  assert.equal(f.stops, 0);
  pending.resolve();
  assert.equal((await job).status, 200);
  assert.deepEqual(await f.stop(key), {status:200, body:{ok:true,stopping:true}});
  assert.equal((await f.request('/api/job', 'POST', {})).status, 503);
  assert.equal((await f.status(key)).phase, 'stopping');
  assert.equal((await f.stop(key)).status, 200);
  assert.equal(f.stops, 1);
});

test('stop can drain its own HTTP response while the bridge shuts down', async t => {
  const f = await bridge(t);
  let closed;
  f.onStop = () => { closed = f.close(); };
  assert.deepEqual(await f.stop(key), {status:200, body:{ok:true, stopping:true}});
  await closed;
  assert.equal(f.stops, 1);
});

test('a missing parent cancels startup, respects busy hosts and prevents further command registration', async t => {
  const session = {key, parent:100};
  let aborted = false;
  const watcher = watchStudioParent(session, () => { aborted = true; }, () => false);
  watcher.check();
  watcher.close();
  assert.equal(aborted, true);
  const f = fixture(t, session);
  f.parentAlive = false;
  f.life.login();
  assert.equal(f.stops, 1);
  const busy = fixture(t, session);
  busy.busy = true;
  busy.parentAlive = false;
  busy.life.ready();
  assert.equal(busy.stops, 0);
  const during = await bridge(t);
  const client = new EventEmitter(), calls = [];
  client.login = async () => client.emit('ready');
  client.guilds = {fetch:async () => ({commands:{create:async name => { calls.push(name); await during.stop(key); }}})};
  await connectStudioBot({client, events, guildId:'test', token:'synthetic', commands:['first','second'], lifecycle:during.life});
  assert.deepEqual(calls, ['first']);
  assert.equal(during.life.stopping, true);
  assert.ok(!during.log.includes('KIKU_STUDIO_STATUS=ready'));
});

test('closing the owner during a call defers shutdown until the host is idle', async t => {
  const f = fixture(t, {key, parent:100});
  f.online = true;
  f.life.ready();
  f.busy = true;
  f.parentAlive = false;
  await new Promise(resolve => setTimeout(resolve, 600));
  assert.equal(f.stops, 0);
  f.busy = false;
  for (let i=0; i<30 && !f.stops; i++) await new Promise(resolve => setTimeout(resolve, 100));
  assert.equal(f.stops, 1);
  assert.equal(f.life.stopping, true);
});

test('startup failures map to safe status codes without arbitrary output or credentials', async t => {
  const f = fixture(t);
  for (const [error, status] of [
    [{code:'TokenInvalid'}, 'token'], [{status:401}, 'token'], [{code:4014}, 'intents'],
    [new Error('Used disallowed intents'), 'intents'], [{code:50001}, 'guild'],
    [{code:'EADDRINUSE'}, 'port'], [{code:'ENOTFOUND'}, 'network'], [new Error(key), 'startup'],
  ]) assert.equal(startupStatus(error), status);
  studioMarker(owner, key, line => f.log.push(line));
  assert.deepEqual(f.log, ['KIKU_STUDIO_STATUS=startup']);
  const client = new EventEmitter();
  const start = () => connectStudioBot({client, events, token:'synthetic', guildId:'test', commands:['one'], lifecycle:f.life});
  client.login = async () => client.emit('disconnected', {code:4014});
  await assert.rejects(start(), e => startupStatus(e) === 'intents');
  client.login = async () => client.emit('ready');
  client.guilds = {fetch:async () => { throw new Error(key); }};
  await assert.rejects(start(), e => startupStatus(e) === 'guild' && !e.message.includes(key));
  assert.equal(client.listenerCount('ready'), 0);
  assert.equal(client.listenerCount('disconnected'), 0);
  assert.ok(!f.log.includes('KIKU_STUDIO_STATUS=ready'));
});
