import { test } from 'node:test';
import assert from 'node:assert/strict';
import { EventEmitter, once } from 'node:events';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { ChannelType } from 'discord.js';
import { startControlBridge } from '../setup/control-bridge.mjs';
import { VoiceModeration } from '../src/moderation.js';
import { Store } from '../src/store.js';
import { LiveCalls } from '../src/live.js';
import { AsrHub } from '../src/asr.js';

const guildId = '111111111111111111', otherGuild = '222222222222222222';
const channelId = '333333333333333333', otherRoom = '444444444444444444';
const userId = '555555555555555555';
const rules = () => ({
  funny: { action: 'move', channelId, phrases: ['Kiku Abflug', 'Kiku eject me'] },
  serious: { action: 'mute', channelId: '', phrases: ['du Idiot', 'you idiot'] },
  funnyMinBond: 'friend', cooldownSeconds: 30, previewOnly: false,
});

function fixture(t, options = {}) {
  const dataDir = mkdtempSync(join(tmpdir(), 'kiku-rules-'));
  t.after(() => rmSync(dataDir, { recursive: true, force: true, maxRetries: 5 }));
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
    store: { friendship: () => ({ score: 30, banter: true }), friendships: () => [] },
    apply: async request => { calls.push(request); return 'applied'; }, ...options,
  });
  const mod = load();
  const save = (settings, id = guildId) => mod.control({ method: 'POST', body: { guildId: id, settings } });
  const speak = (text, args = {}) => mod.onFinal({ text, session: { guildId }, userId, isCurrent: () => true, ...args });
  return { client, dataDir, load, mod, logs, calls, save, speak, advance: ms => { time += ms; } };
}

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
  assert.equal(servers[0].settings.funny.action, 'off');
  assert.equal(servers[0].settings.serious.action, 'off');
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

test('bad settings, unsupported channels and write failures never activate new rules', t => {
  const f = fixture(t);
  f.save(rules());
  for (const patch of [
    { previewOnly: 0 }, { cooldownSeconds: 0 }, { cooldownSeconds: '60' }, { serious: null },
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
