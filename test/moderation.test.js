import { test } from 'node:test';
import assert from 'node:assert/strict';
import { EventEmitter, once } from 'node:events';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { ChannelType } from 'discord.js';
import { startControlBridge } from '../setup/control-bridge.mjs';
import { VoiceModeration } from '../src/moderation.js';
import { defaults } from '../src/moderation-rules.js';
import { Store } from '../src/store.js';
import { LiveCalls } from '../src/live.js';
import { AsrHub } from '../src/asr.js';

const guildId = '111111111111111111', otherGuild = '222222222222222222';
const channelId = '333333333333333333', otherRoom = '444444444444444444';
const userId = '555555555555555555';
const rules = () => ({
  funny: { enabled: true, action: 'move', channelId, phrases: ['Kiku Abflug', 'Kiku eject me'] },
  serious: { ...defaults().serious, enabled: true, action: 'mute', phrases: ['du Idiot', 'you idiot'] },
  funnyMinBond: 'friend', cooldownSeconds: 30, previewOnly: false,
});

function fixture(t, { persist = false, ...options } = {}) {
  const dataDir = mkdtempSync(join(tmpdir(), 'kiku-rules-'));
  const store = persist ? new Store(dataDir) : { friendship: () => ({ score: 30, banter: true }), friendships: () => [] };
  t.after(() => {
    store.close?.();
    rmSync(dataDir, { recursive: true, force: true, maxRetries: 5 });
  });
  const client = new EventEmitter();
  client.guilds = { cache: new Map() };
  for (const [id, room] of [[guildId, channelId], [otherGuild, otherRoom]]) {
    const channel = { id: room, name: 'Lounge', type: ChannelType.GuildVoice };
    const chat = { id: '666666666666666666', name: 'Chat', type: ChannelType.GuildText };
    client.guilds.cache.set(id, { id, name: 'Server', available: true,
      channels: { cache: new Map([[room, channel], [chat.id, chat]]) } });
  }
  const calls = [], logs = [];
  let time = 0;
  const load = () => new VoiceModeration({
    client, dataDir, log: line => logs.push(line), now: () => time,
    store,
    apply: async request => { calls.push(request); return 'applied'; }, ...options,
  });
  const mod = load();
  const save = (settings, id = guildId) => mod.control({ method: 'POST', body: { guildId: id, settings } });
  const speak = (text, args = {}) => mod.onFinal({ text, session: { guildId }, userId, isCurrent: () => true, ...args });
  const state = () => mod.control({ method:'GET' }).servers[0];
  return { client, dataDir, load, mod, store, state, logs, calls, save, speak, advance: ms => { time += ms; } };
}

const pointsRule = (overrides = {}) => ({
  ...defaults(), previewOnly:false,
  serious:{ ...defaults().serious, enabled:true, phrases:['Idiot','Du Idiot','Dummkopf'], ...overrides },
});
const level = (points,action,options = {}) => ({enabled:true,points,action,timeoutMinutes:5,channelId:'',...options});

test('switches disable either rule without losing its configuration, including old servers set to off', async t => {
  const f=fixture(t);
  const old={...rules(),funny:{action:'off',phrases:[]},serious:{action:'off',phrases:[]}};
  writeFileSync(join(f.dataDir,'moderation.json'), JSON.stringify({[guildId]:old}));
  const reloaded=f.load();
  assert.equal(reloaded.notice(guildId),'');
  assert.equal(reloaded.control({method:'GET'}).servers[0].settings.serious.enabled,false);
  const r=rules();
  r.serious.enabled=false;
  f.save(r);
  assert.equal(f.mod.seriousTone(guildId,'du Idiot'),false);
  assert.doesNotMatch(f.mod.notice(guildId),/mute/);
  await f.speak('du Idiot');
  await f.speak('Kiku Abflug');
  assert.deepEqual(f.calls.map(x=>x.action),['move']);
  assert.deepEqual(f.load().control({method:'GET'}).servers[0].settings.serious,r.serious);
  r.funny.enabled=false;
  r.serious.enabled=true;
  f.save(r);
  f.advance(30000);
  await f.speak('Kiku Abflug');
  await f.speak('du Idiot');
  assert.deepEqual(f.calls.map(x=>x.action),['move','mute']);
});

test('preview simulates its own escalation, never affects live totals and starts fresh after Save', async t => {
  const f=fixture(t,{persist:true});
  const config=pointsRule();
  f.save(config);
  await f.speak('du Idiot');
  const before=f.state().points;
  assert.equal(before[0].points,1);
  f.save({...config,previewOnly:true});
  const receipt=await f.speak('Idiot');
  assert.match(f.state().lastResult,/1 point · warn · Preview/);
  assert.equal(receipt,f.state().lastResult);
  await f.speak('Dummkopf');
  assert.match(f.state().lastResult,/2 points → 0 · timeout · Preview/);
  await f.speak('Idiot');
  assert.deepEqual(f.state().points,before);
  f.save({...config,previewOnly:true});
  await f.speak('Idiot');
  assert.match(f.state().lastResult,/1 point · warn · Preview/);
  assert.equal(f.calls.length,1);
  f.save(config);
  await f.speak('Idiot');
  assert.equal(f.calls[1].action,'timeout');
  assert.deepEqual(f.state().points,[]);
  assert.doesNotMatch(f.logs.join(' '),/Idiot|Dummkopf|555555555555555555/);
});

test('counts distinct whole-word occurrences once, including repeats in one final, with highest threshold only', async t=>{
  const f=fixture(t,{persist:true});
  const config=pointsRule({
    phrases:['Idiot','du','DU IDIOT','Du Idiot','Dummkopf'],
    steps:[level(4,'mute'),level(3,'deafen',{enabled:false}),level(1,'warn'),level(2,'timeout',{timeoutMinutes:17})],
    resetAfterLast:false,
  });
  f.save(config);
  assert.deepEqual(f.state().settings.serious.steps.map(x=>x.points),[1,2,3,4]);
  await f.speak('Idioten');
  assert.equal(f.calls.length,0);
  await f.speak('Du, IDIOT! Idiot. Dummkopf.');
  assert.deepEqual(f.calls.map(x=>[x.points,x.action,x.timeoutMinutes]),[[3,'timeout',17]]);
  assert.equal(f.state().points[0].points,3);
  await f.speak('Idiot');
  assert.equal(f.calls[1].action,'mute');
  await f.speak('Idiot');
  assert.equal(f.calls[2].action,'count');
  assert.equal(f.state().points[0].points,5);
  f.advance(60000);
  await f.speak('Idiot');
  assert.equal(f.calls[3].action,'mute');
});

test('custom gaps, destinations, disabled steps, zero cooldown and expiry survive reloading rules', async t=>{
  const f=fixture(t,{persist:true});
  const settings={...pointsRule({
    resetMinutes:2,resetAfterLast:false,
    steps:[level(1,'warn',{enabled:false}),level(2,'move',{channelId}),level(4,'disconnect')],
  }),cooldownSeconds:0};
  f.save(settings);
  assert.deepEqual(f.load().control({method:'GET'}).servers[0].settings,settings);
  for(let i=0;i<5;i++)await f.speak('Du Idiot!');
  assert.deepEqual(f.calls.map(x=>x.action),['count','move','count','disconnect','disconnect']);
  assert.equal(f.calls[1].channelId,channelId);
  assert.equal(f.state().points[0].points,5);
  f.advance(120000);
  assert.deepEqual(f.state().points,[]);
  await f.speak('Idiot');
  assert.equal(f.state().points[0].points,1);
});

test('extending or disabling expiry never revives old points or clears another server', async t => {
  for (const resetMinutes of [0, 60]) {
    const f = fixture(t, { persist: true });
    f.save(pointsRule({ resetMinutes: 1 }));
    await f.speak('Idiot');
    f.store.setModerationScore(otherGuild, userId, 3, 0);
    f.advance(30000);
    await f.speak('Idiot', { userId: '77' });
    f.advance(30000);
    f.save(pointsRule({ resetMinutes }));
    assert.equal(f.store.moderationScore(guildId, userId, 0), 0);
    assert.equal(f.store.moderationScore(guildId, '77', 0), 1);
    assert.equal(f.store.moderationScore(otherGuild, userId, 0), 3);
    await f.speak('Idiot');
    assert.equal(f.calls.at(-1).action, 'warn');
  }
});

test('pending warnings serialize escalation and a duplicate ASR final never counts twice', async t=>{
  const seen=[];
  let release;
  const wait = new Promise(resolve=>{release=resolve;});
  const f=fixture(t,{persist:true,apply:async req=>{
    seen.push([req.userId,req.action,req.points]);
    if(req.action==='warn' && req.userId===userId)await wait;
    return 'applied';
  }});
  f.save(pointsRule());
  const session={guildId};
  const say = (eventId,id=userId) => f.speak('Idiot',{session,eventId,userId:id});
  const first=say('one');
  await say('one');
  const second=say('two');
  await say('one','77');
  assert.deepEqual(seen,[[userId,'warn',1],['77','warn',1]]);
  release();
  await Promise.all([first,second]);
  assert.deepEqual(seen.at(-1),[userId,'timeout',2]);
  assert.equal(f.store.moderationScore(guildId,userId,0),0);
  assert.equal(f.store.moderationScore(guildId,'77',0),1);
});

test('manual resets belong to one server and invalidate pending escalations, including after reload', async t=>{
  let held,release;
  const wait=new Promise(resolve=>{release=resolve;});
  const f=fixture(t,{persist:true,apply:async req=>{
    if(req.action==='timeout'){held=req;await wait;}
    return req.isCurrent()?'applied':'inactive';
  }});
  f.save(pointsRule({resetAfterLast:false}));
  await f.speak('Idiot');
  const {key}=f.load().control({method:'GET'}).servers[0].points[0];
  const pending=f.speak('Idiot');
  const reset = (id,extra={})=>f.mod.control({method:'POST',body:{guildId:id,resetPoints:key,...extra}});
  assert.equal(held.isCurrent(),true);
  assert.throws(()=>reset(otherGuild),/reset/);
  assert.throws(()=>reset(guildId,{settings:rules()}),/reset/);
  assert.deepEqual(reset(guildId).servers[0].points,[]);
  assert.equal(held.isCurrent(),false);
  release();
  await pending;
  assert.deepEqual(f.state().points,[]);
  assert.throws(()=>reset(guildId),/reset/);
});

test('protected speakers, stale sessions and failed Discord requests never advance the ladder', async t=>{
  for(const result of ['protected','inactive','missing-permission','discord-error']){
    const f=fixture(t,{persist:true,apply:async()=>result});
    f.save(pointsRule());
    await f.speak('Idiot');
    assert.deepEqual(f.state().points,[]);
  }
});

test('kick and ban need explicit confirmation on each live save, never in preview or for a disabled step', async t=>{
  for(const action of ['kick','ban']){
    const f=fixture(t,{persist:true});
    for(const settings of [pointsRule({action}),pointsRule({steps:[level(1,action)]})]){
      f.save({...settings,previewOnly:true});
      assert.throws(()=>f.save(settings),/Confirm/);
      assert.equal(f.state().settings.previewOnly,true);
      f.mod.control({method:'POST',body:{guildId,settings,confirmDestructive:true}});
      assert.match(f.load().notice(guildId),new RegExp(action));
      await f.speak('Idiot');
      assert.equal(f.calls.at(-1).action,action);
      assert.throws(()=>f.save(settings),/Confirm/);
    }
    f.save(pointsRule({steps:[level(1,'warn'),level(2,action,{enabled:false})]}));
    assert.doesNotMatch(f.mod.notice(guildId),new RegExp(action));
  }
});

test('rejects malformed, ambiguous or unavailable active escalation rules before saving',t=>{
  const f=fixture(t);
  for(const patch of [
    {enabled:'yes'}, {action:'off'}, {action:'count'}, {action:'unknown'}, {warning:' '}, {warning:'x'.repeat(301)},
    {timeoutMinutes:0},{timeoutMinutes:40321},{resetAfterLast:1},{resetMinutes:-1},{resetMinutes:525601},
    {steps:[]},{steps:null},{steps:[null]}, {steps:Array.from({length:9},(_,i)=>level(i+1,'mute'))},
    {steps:[level(1,'warn'),level(1,'mute')]}, {steps:[level(1,'warn',{enabled:false})]},
    {steps:[level(0,'mute')]}, {steps:[level(1.5,'mute')]}, {steps:[level(1001,'mute')]},
    {steps:[level(1,'points')]},{steps:[level(1,'timeout',{timeoutMinutes:'10'})]},
    {steps:[level(1,'timeout',{timeoutMinutes:null})]},
    {steps:[level(1,'move',{channelId:otherRoom})]},{phrases:Array(51).fill('example')},
  ])assert.throws(()=>f.save(pointsRule(patch)));
  assert.equal(f.mod.notice(guildId),'');
});

test('authenticated control saves only one server, keeps defaults disabled and restores on restart', async t => {
  const f = fixture(t);
  const bridge = startControlBridge({ dataDir: f.dataDir, port: 0, log: () => {},
    handlers: { '/api/moderation': args => f.mod.control(args) } });
  if (!bridge.server.listening) await once(bridge.server, 'listening');
  t.after(() => bridge.close());
  const url = `http://127.0.0.1:${bridge.port}/api/moderation`;
  const headers = { Authorization: 'Bearer ' + readFileSync(bridge.tokenFile, 'utf8') };
  const post = { method: 'POST', body: JSON.stringify({ guildId, settings: rules() }) };
  assert.equal((await fetch(url)).status, 401);
  assert.equal((await fetch(url, post)).status, 401);
  const { servers } = await (await fetch(url, { headers })).json();
  assert.equal(servers[0].settings.previewOnly, true);
  assert.equal(servers[0].settings.funny.enabled, false);
  assert.equal(servers[0].settings.serious.enabled, false);
  assert.equal(servers[0].settings.serious.action, 'points');
  assert.deepEqual(servers[0].settings.serious.steps.map(s => [s.points, s.action]), [[1,'warn'],[2,'timeout']]);
  assert.deepEqual(servers[0].voiceChannels, [{ id: channelId, name: 'Lounge' }]);
  assert.equal(f.mod.notice(guildId), '');
  await f.speak('Kiku Abflug');
  assert.equal(f.calls.length, 0);
  const saved = await (await fetch(url, { ...post, headers })).json();
  assert.deepEqual(saved.servers[0].settings, rules());
  assert.deepEqual(saved.servers[1], servers[1]);
  assert.deepEqual(f.load().control({ method: 'GET' }), saved);
  assert.match(f.mod.notice(guildId), /mute or move/);
  assert.equal(f.mod.notice(otherGuild), '');
});

test('the private Studio endpoint saves a ladder and only accepts a reset for the selected server', async t => {
  const f = fixture(t, { persist: true });
  const bridge = startControlBridge({ dataDir: f.dataDir, port: 0, log: () => {},
    handlers: { '/api/moderation': args => f.mod.control(args) } });
  if (!bridge.server.listening) await once(bridge.server, 'listening');
  t.after(() => bridge.close());
  const url = `http://127.0.0.1:${bridge.port}/api/moderation`;
  const headers = { Authorization: 'Bearer ' + readFileSync(bridge.tokenFile, 'utf8') };
  const post = (body, auth = true) => fetch(url, {
    method: 'POST', headers: auth ? headers : {}, body: JSON.stringify(body),
  });
  const settings = pointsRule({ warning: 'Bitte bleib höflich. {points} ⚠️' });
  const saved = await (await post({ guildId, settings })).json();
  assert.deepEqual(saved.servers[0].settings, settings);
  await f.speak('Idiot');
  const response = await (await fetch(url, { headers })).json();
  const [{ key, points }] = response.servers[0].points;
  assert.equal(points, 1);
  assert.equal(response.servers[1].points.length, 0);
  assert.equal(JSON.stringify(response).includes(userId), false);
  assert.equal((await post({ guildId, resetPoints: key }, false)).status, 401);
  assert.equal((await post({ guildId: otherGuild, resetPoints: key })).ok, false);
  assert.equal(f.state().points[0].points, 1);
  const cleared = await (await post({ guildId, resetPoints: key })).json();
  assert.deepEqual(cleared.servers[0].points, []);
  assert.deepEqual(f.load().control({ method: 'GET' }).servers[0].settings, settings);
});

test('bad settings, unsupported channels and write failures never activate new rules', t => {
  const f = fixture(t);
  f.save(rules());
  for (const patch of [
    { previewOnly: 0 }, { cooldownSeconds: -1 }, { cooldownSeconds: '60' }, { serious: null },
    { funnyMinBond: 'stranger' }, { funnyMinBond: ['friend'] }, { funnyMinBond: 'toString' },
    ...[{ action: 'kick' }, { channelId: '' }, { channelId: otherRoom }, { channelId: '666666666666666666' },
      { phrases: ['x'] }, { phrases: [',,'] }, { phrases: ['!!!'] }, { phrases: ['a'.repeat(65)] },
      { phrases: [null] }, { phrases: [] }, { phrases: Array(13).fill('test') },
    ].map(fields => ({ funny: { ...rules().funny, ...fields } })),
  ]) assert.throws(() => f.save({ ...rules(), ...patch }));
  assert.throws(() => f.save(rules(), '777777777777777777'), /server/);
  mkdirSync(join(f.dataDir, 'moderation.json.tmp'));
  assert.throws(() => f.save({ ...rules(), previewOnly: true }), /save/);
  assert.deepEqual(f.mod.control({ method: 'GET' }).servers[0].settings, rules());
  const file = join(f.dataDir, 'moderation.json');
  for (const value of ['{', JSON.stringify({ [guildId]: { ...rules(), previewOnly: 'false' } })]) {
    writeFileSync(file, value);
    assert.equal(f.load().notice(guildId), '');
  }
});

test('preview logs only the rule and action, without running Discord or consuming a live cooldown', async t => {
  const f = fixture(t);
  f.save({ ...rules(), previewOnly: true });
  assert.match(f.mod.notice(guildId), /preview/);
  await f.speak('Kiku, ABFLUG!');
  assert.equal(f.calls.length, 0);
  assert.deepEqual(f.logs, ['[Moderation] Funny · move · Preview only']);
  const servers = f.mod.control({ method: 'GET' }).servers;
  assert.equal(servers[0].lastResult, 'Funny · move · Preview only');
  assert.equal(servers[1].lastResult, '');
  f.save(rules());
  await f.speak('Kiku Abflug!');
  assert.equal(f.calls[0].channelId, channelId);
  assert.equal(f.calls[0].userId, userId);
  assert.equal(Object.hasOwn(f.calls[0], 'text'), false);
});

test('funny requires an entire utterance, serious uses whole words and wins overlaps', async t => {
  const f = fixture(t);
  const r = rules();
  r.funny.phrases.push('you idiot', 'Kiku tschüss');
  f.save(r);
  for (const text of ['er sagte Kiku Abflug', 'Kiku Abflug Alex', 'du Idiotisch', 'you idiots',
    'Kiku, disconnect Alex', 'Kiku, move <@123> to some channel']) await f.speak(text);
  await f.speak('du Idiot', { session: { guildId: otherGuild } });
  await f.speak('du Idiot', { isCurrent: () => false });
  assert.deepEqual(f.calls, []);
  await f.speak('KIKU, tschu\u0308ss!');
  await f.speak('You idiot.', { userId: 'second' });
  await f.speak('HeY, DU – Idiot!', { userId: 'third' });
  assert.deepEqual(f.calls.map(x => [x.userId, x.category, x.action]), [
    [userId, 'funny', 'move'], ['second', 'serious', 'mute'], ['third', 'serious', 'mute'],
  ]);
});

test('existing rules default to friends and every Funny threshold is inclusive', async t => {
  const member = { score: 0, banter: true };
  const f = fixture(t, { store: { friendship: () => member, friendships: () => [] } });
  const legacy = rules();
  delete legacy.funnyMinBond;
  delete legacy.funny.enabled;
  legacy.serious = { action:'mute', channelId:'', phrases:['du Idiot','you idiot'] };
  writeFileSync(join(f.dataDir, 'moderation.json'), JSON.stringify({ [guildId]: legacy }));
  assert.deepEqual(f.load().control({ method: 'GET' }).servers[0].settings, rules());
  for (const [level, min] of [['anyone', 0], ['acquaintance', 10], ['friend', 30], ['close', 60]]) {
    f.save({ ...rules(), funnyMinBond: level });
    const before = f.calls.length;
    if (min) {
      member.score = min - 0.1;
      await f.speak('Kiku Abflug');
      assert.match(f.logs.at(-1), /Below the friendship minimum/);
      assert.equal(f.calls.length, before);
    }
    member.score = min;
    await f.speak('Kiku Abflug');
    assert.equal(f.calls.length, before + 1);
    assert.equal(f.load().control({ method: 'GET' }).servers[0].settings.funnyMinBond, level);
    f.advance(30000);
  }
});

test('earned friendship and banter opt-out gate Funny while Serious still applies', async t => {
  const f = fixture(t);
  const store = new Store(f.dataDir);
  try {
    f.mod.store = store;
    const key = guildId + ':' + userId;
    store.notePerson(key, { userId, name: 'Alex', transcript: 'private speech' });
    f.save({ ...rules(), previewOnly: true });
    await f.speak('Kiku Abflug');
    assert.match(f.logs.at(-1), /Below the friendship minimum/);
    for (let i=0; i<5; i++) store.recordSession(key, 1200);
    await f.speak('Kiku Abflug');
    assert.match(f.logs.at(-1), /Preview only/);
    assert.equal(f.mod.seriousTone(guildId, 'du Idiot'), false);
    const { servers } = f.save(rules());
    assert.deepEqual(servers[0].bonds, [
      { name: 'Alex', score: 30, level: 'friend', sessions: 5, seconds: 6000, banter: true },
    ]);
    assert.deepEqual(servers[1].bonds, []);
    assert.equal(f.mod.seriousTone(guildId, 'hey du Idiot'), true);
    assert.equal(f.mod.seriousTone(otherGuild, 'hey du Idiot'), false);
    await f.speak('Kiku Abflug');
    assert.deepEqual(f.calls.map(x => x.category), ['funny']);
    const pending = f.calls[0];
    assert.equal(pending.isCurrent(), true);
    store.setPrefs(key, { banter: false });
    assert.equal(pending.isCurrent(), false);
    f.advance(30000);
    f.save({ ...rules(), funnyMinBond: 'anyone' });
    await f.speak('Kiku Abflug');
    assert.match(f.logs.at(-1), /Banter off/);
    await f.speak('du Idiot');
    assert.deepEqual(f.calls.map(x => x.category), ['funny', 'serious']);
    assert.equal(f.calls[1].isCurrent(), true);
    store.resetBond(key);
    store.setPrefs(key, { banter: true });
    f.advance(30000);
    f.save(rules());
    await f.speak('Kiku Abflug');
    assert.match(f.logs.at(-1), /Below the friendship minimum/);
    assert.equal(f.calls.length, 2);
  } finally { store.close(); }
});

test('Funny uses one earned score and opt-out across servers but keeps names, rules and cooldowns local', async t => {
  const f = fixture(t);
  const store = new Store(f.dataDir);
  try {
    f.mod.store = store;
    const first = guildId + ':' + userId, second = otherGuild + ':' + userId;
    const speakThere = () => f.speak('Kiku Abflug', { session: { guildId: otherGuild } });
    const there = rules();
    there.funny.channelId = otherRoom;
    there.cooldownSeconds = 10;
    store.notePerson(first, { userId, name: 'Alex', transcript: 'private on first server' });
    for (let i = 0; i < 5; i++) store.recordSession(first, 1200);
    f.save(rules());
    const before = f.save({ ...there, funnyMinBond: 'close' }, otherGuild);
    assert.deepEqual(before.servers[1].bonds, [], 'an account known elsewhere is not a local speaker');

    store.notePerson(second, { userId, name: 'Robin', transcript: 'private on second server' });
    const earned = { score: 30, level: 'friend', sessions: 5, seconds: 6000, banter: true };
    const { servers } = f.mod.control({ method: 'GET' });
    assert.deepEqual(servers[0].bonds, [{ name: 'Alex', ...earned }]);
    assert.deepEqual(servers[1].bonds, [{ name: 'Robin', ...earned }]);
    await speakThere();
    assert.match(f.logs.at(-1), /Below the friendship minimum/);
    await f.speak('Kiku Abflug');
    f.save(there, otherGuild);
    await speakThere();
    assert.deepEqual(f.calls.map(x => [x.session.guildId, x.channelId]), [
      [guildId, channelId], [otherGuild, otherRoom],
    ]);

    store.setPrefs(first, { banter: false });
    assert.equal(f.calls[0].isCurrent(), false);
    assert.equal(f.calls[1].isCurrent(), false);
    await speakThere();
    assert.match(f.logs.at(-1), /Banter off/);
    await f.speak('Kiku Abflug');
    assert.match(f.logs.at(-1), /Banter off/);
    store.setPrefs(second, { banter: true });
    assert.equal(store.friendship(guildId, userId).banter, true);
    f.advance(10000);
    await f.speak('Kiku Abflug');
    await speakThere();
    assert.deepEqual(f.calls.map(x => x.channelId), [channelId, otherRoom, otherRoom]);
  } finally { store.close(); }
});

test('idle decay, new sessions and a reset on either server update Funny eligibility on both', async t => {
  const f = fixture(t);
  const store = new Store(f.dataDir);
  try {
    f.mod.store = store;
    const first = guildId + ':' + userId, second = otherGuild + ':' + userId;
    const there = rules();
    there.funny.channelId = otherRoom;
    f.save(rules());
    f.save(there, otherGuild);
    for (const key of [first, second]) store.notePerson(key, { userId, name: 'Alex' });
    for (let i = 0; i < 5; i++) store.recordSession(i % 2 ? first : second, 1200);
    assert.equal(store.prefs(first).bond.familiarity, 30);
    store.setPrefs(first, { bond: { ...store.prefs(first).bond, lastAt: Date.now() - 4 * 86400000 } });
    const scores = () => f.mod.control({ method: 'GET' }).servers.map(server => server.bonds[0].score);
    const speakBoth = async () => {
      for (const id of [guildId, otherGuild]) await f.speak('Kiku Abflug', { session: { guildId: id } });
    };
    assert.deepEqual(scores(), [28.8, 28.8]);
    await speakBoth();
    assert.equal(f.calls.length, 0);
    store.recordSession(second, 1200);
    assert.deepEqual(scores(), [34.8, 34.8]);
    await speakBoth();
    assert.deepEqual(f.calls.map(x => x.channelId), [channelId, otherRoom]);
    store.resetBond(first);
    assert.equal(f.calls[1].isCurrent(), false);
    assert.deepEqual(scores(), [0, 0]);
    f.advance(30000);
    await speakBoth();
    assert.equal(f.calls.length, 2);
    assert.match(f.logs.at(-1), /Below the friendship minimum/);
  } finally { store.close(); }
});

test('a failed friendship read blocks only Funny and never discloses a private error', async t => {
  const f = fixture(t, { store: { friendship() { throw new Error('Private error'); }, friendships: () => [] } });
  f.save(rules());
  await f.speak('Kiku Abflug');
  assert.match(f.logs.at(-1), /Friendship unavailable/);
  assert.doesNotMatch(f.logs.at(-1), /Private error/);
  await f.speak('du Idiot');
  assert.deepEqual(f.calls.map(x => x.category), ['serious']);
  assert.equal(f.calls[0].isCurrent(), true);
});

test('a live attempt holds the per-speaker cooldown across both rules and reconnects', async t => {
  const f = fixture(t);
  f.save(rules());
  await Promise.all([f.speak('Kiku Abflug'), f.speak('du Idiot'), f.speak('du Idiot', { userId: 'second' })]);
  f.advance(29999);
  await f.speak('du Idiot');
  assert.equal(f.calls.length, 2);
  f.advance(1);
  await f.speak('du Idiot');
  assert.equal(f.calls.length, 3);
  const second = rules();
  second.funny.channelId = otherRoom;
  f.save(second, otherGuild);
  await f.speak('Kiku Abflug', { session: { guildId: otherGuild } });
  assert.equal(f.calls[3].channelId, otherRoom);
});

test('mic stream, listening permission, session and policy must remain current throughout Discord lookup', async t => {
  for (const reason of ['stream', 'filter', 'mic', 'stop', 'settings', 'timeout']) {
    let finish;
    const result = new Promise(resolve => { finish = resolve; });
    const f = fixture(t, { apply: async request => {
      assert.equal(request.isCurrent(), true);
      finish(request);
      return 'inactive';
    } });
    f.save(rules());
    const asr = { enabled: true, speakers: new Map([[userId, { streamId: 'original' }]]) };
    const live = new LiveCalls({ client: f.client, asr, moderation: f.mod, cascade: { onTranscript: () => 'dialogue' } });
    const session = live.lease.begin(guildId, userId, 'source');
    session.mics.set(userId, {});
    assert.equal(live.onTranscript({ userId, text: 'du Idiot', streamId: 'original' }), 'dialogue');
    const request = await result;
    if (reason === 'stream') asr.speakers.clear();
    if (reason === 'filter') live.canListen = () => false;
    if (reason === 'mic') session.mics.set(userId, {});
    if (reason === 'stop') live.lease.release(session);
    if (reason === 'settings') f.save({ ...rules(), previewOnly: true });
    if (reason === 'timeout') f.advance(11000);
    assert.equal(request.isCurrent(), false, reason);
    live.lease.release(session);
    await live.shutdown();
  }
});

test('ASR item IDs deduplicate deliveries without dropping a repeated insult in a new segment', async t => {
  const f = fixture(t, { persist: true });
  f.save(pointsRule());
  const asr = new AsrHub({ enabled: () => true, onFinal: segment => live.onTranscript(segment) });
  const live = new LiveCalls({ client: f.client, asr, moderation: f.mod });
  const session = live.lease.begin(guildId, userId, 'source');
  session.mics.set(userId, {});
  const sp = { userId, streamId: 'live', seq: 0, utterances: new Map(), timeline: { interval: () => null } };
  asr.speakers.set(userId, sp);
  try {
    for (const id of ['one', 'one', 'two']) {
      asr.message(sp, JSON.stringify({ type: 'transcription.completed', item_id: id, text: 'Du Idiot!' }));
    }
    await Promise.all(f.mod.pending.values());
    assert.deepEqual(f.calls.map(x => [x.action, x.points]), [['warn', 1], ['timeout', 2]]);
    assert.deepEqual(f.state().points, []);
  } finally {
    live.lease.release(session);
    await live.shutdown();
  }
});

test('only final speech reaches rules, alongside dialogue in Cascade and transcribed duplex calls', async t => {
  for (const pipeline of ['cascade', 'semi-full-duplex']) {
    const f = fixture(t);
    f.save(rules());
    const heard = [];
    const asr = new AsrHub({ enabled: () => true, onFinal: seg => live.onTranscript(seg) });
    const live = new LiveCalls({ client: f.client, asr, moderation: f.mod,
      cascade: { onTranscript: seg => heard.push(seg.text) } });
    const session = live.lease.begin(guildId, userId, 'source');
    session.pipeline = pipeline;
    session.mics.set(userId, {});
    const sp = { userId, streamId: 'live', seq: 0, utterances: new Map(), timeline: { interval: () => null } };
    asr.speakers.set(userId, sp);
    const emit = (type, text) => asr.message(sp, JSON.stringify({ type, text, item_id: 'segment' }));
    emit('transcription.candidate', 'du Idiot');
    emit('transcription.partial', 'du Idiot');
    emit('transcription.completed', 'all good');
    live.onTranscript({ userId, text: 'Kiku Abflug', streamId: 'stale' });
    assert.equal(f.calls.length, 0);
    emit('transcription.completed', 'Du Idiot!');
    assert.equal(f.calls.length, 1);
    assert.equal(f.calls[0].action, 'mute');
    assert.equal(heard.at(-1), 'Du Idiot!');
    live.lease.release(session);
    await live.shutdown();
  }
});

test('reports, quotes and requests to stop do not trigger rules or a second context decision',async t=>{
  const f=fixture(t);
  const settings=rules();
  f.mod.rules.set(guildId,settings);
  const session={guildId,channelId};
  const cfg={enabled:true,tools:'auto',toolVoice:true,contextSerious:true,contextFunny:true};
  for(const text of ['He called me “you idiot” earlier.', 'I never said you idiot.',
    'Bitte sag nicht du Idiot.', 'Sie hat zu mir du Idiot gesagt.', 'How do you translate "you idiot"?',
    '„Kiku Abflug“','"Kiku eject me"']){
    await f.speak(text,{session});
    assert.deepEqual(f.mod.contextChoices({session,userId,text},cfg),[],text);
  }
  assert.equal(f.logs.length,0);
  assert.equal(f.calls.length,0);
  await f.speak('He said “you idiot”. You idiot!',{session});
  assert.equal(f.calls.length,1);
});
