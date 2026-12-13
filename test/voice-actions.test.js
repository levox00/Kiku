import { test } from 'node:test';
import assert from 'node:assert/strict';
import { ChannelType, Client, Guild, MessageFlags, PermissionFlagsBits as P } from 'discord.js';
import { applyVoiceAction } from '../src/voice-actions.js';
import { VoiceRecovery } from '../src/voice-recovery.js';
import { DatabaseSync } from 'node:sqlite';

const permissions = P.MoveMembers | P.MuteMembers | P.DeafenMembers
  | P.SendMessages | P.ModerateMembers | P.KickMembers | P.BanMembers;
const serious = { category: 'serious', warning: 'Please stop. {points} points.', points: 2, timeoutMinutes: 10 };
const seriousActions = ['count', 'warn', 'timeout', 'kick', 'ban'];

// Exercise discord.js role ordering, channel overrides, and outgoing REST
// payloads with synthetic gateway data and no Discord login or network I/O.
function fixture(t, { botPermissions = permissions, speakerPermissions = 0n, sourceOverrides = [], destinationOverrides = [] } = {}) {
  const client = new Client({ intents: [] });
  t.after(() => client.destroy());
  client.user = { id: '99' };
  const speaker = { user: { id: '20', username: 'speaker', bot: false }, roles: ['12'] };
  const bot = { user: { id: '99', username: 'kiku', bot: true }, roles: ['11'] };
  const guild = new Guild(client, {
    id: '10', name: 'Test', owner_id: '90',
    roles: [
      { id: '10', name: '@everyone', position: 0, permissions: String(P.Connect | P.ViewChannel) },
      { id: '11', name: 'Kiku', position: 2, permissions: String(botPermissions) },
      { id: '12', name: 'Member', position: 1, permissions: String(speakerPermissions) },
      { id: '13', name: 'Higher', position: 3, permissions: '0' },
    ],
    channels: [
      { id: '30', type: ChannelType.GuildVoice, name: 'Source', permission_overwrites: sourceOverrides },
      { id: '31', type: ChannelType.GuildVoice, name: 'Target', permission_overwrites: destinationOverrides },
      { id: '32', type: ChannelType.GuildStageVoice, name: 'Stage', permission_overwrites: [] },
    ],
    members: [bot, speaker],
    voice_states: [bot, speaker].map(m => ({ user_id: m.user.id, channel_id: '30', mute: false, deaf: false })),
  });
  client.guilds.cache.set(guild.id, guild);
  const writes = [];
  client.rest.get = async () => speaker;
  client.rest.patch = async (path, { body, reason }) => {
    writes.push({ path, body: JSON.parse(JSON.stringify(body)), reason });
    return speaker;
  };
  client.rest.post = async (path, { body, files }) => {
    writes.push({ method: 'post', path, body: JSON.parse(JSON.stringify(body)), files });
    return { id: '40', channel_id: '30', type: 0, author: bot.user, content: body.content };
  };
  client.rest.delete = async (path, { reason }) => { writes.push({ method: 'delete', path, reason }); };
  client.rest.put = async (path, { body, reason }) => { writes.push({ method: 'put', path, body, reason }); };
  const session = {
    owner: '20', guildId: guild.id, channelId: '30', closed: false,
    connection: { state: { status: 'ready' } }, mics: new Map([['20', {}]]),
  };
  const run = (options = {}) => applyVoiceAction({
    client, session, userId: '20', action: 'move', channelId: '31',
    category: 'funny', operators: new Set(), ...options,
  });
  return { run, writes, guild, session, client, speaker };
}

function timed(t,options={}) {
  const x = fixture(t,{botPermissions:permissions | P.ViewAuditLog,...options});
  const {client,guild} = x;
  const store = {db:new DatabaseSync(':memory:')};
  const cfg = {enabled:true,scope:'funny',mute:true,deafen:true,move:true,
    muteSeconds:5,deafenSeconds:7,moveSeconds:9,resume:true};
  const voice = guild.voiceStates.cache.get('20');
  voice.sessionId = 'synthetic-session';
  const event = change => {
    const before = {...voice};
    Object.assign(voice,change);
    client.emit('voiceStateUpdate',before,voice);
  };
  guild.members.fetchMe = async () => guild.members.me;
  let now = 100000;
  const notes = [];
  const deps = {client,store,operators:new Set(),settings:()=>cfg,now:()=>now,report:(_g,_p,n)=>notes.push(n)};
  let recovery;
  const restart = () => {
    recovery?.close();
    recovery = new VoiceRecovery(deps);
    recovery.start(work=>work.catch(assert.fail));
    clearInterval(recovery.timer);
    return recovery;
  };
  restart();
  t.after(()=>{recovery.close(); store.db.close();});
  const run = (action,extra) => x.run({action,recovery,...extra});
  const advance = async ms => { now += ms; await recovery.tick(); };
  return {...x,run,cfg,event,notes,restart,advance,recovery,voice,store};
}

for (const [action, state, expected, duration] of [
  ['mute',{serverMute:true},{mute:false},5000],
  ['deafen',{serverDeaf:true},{deaf:false},7000],
  ['move',{channelId:'31'},{channel_id:'30'},9000],
]) {
  test('timed '+action+' recovers once even after the caller ends Kiku’s session',async t=>{
    const f = timed(t);
    assert.equal(await f.run(action),'applied');
    f.event(state);
    f.session.closed = true;
    f.guild.voiceStates.cache.delete('99');
    f.event({selfMute:true});
    await f.advance(duration-1);
    assert.equal(f.writes.length,1);
    assert.equal(f.recovery.rows('10')[0].detail,'1');
    assert.doesNotMatch(JSON.stringify(f.recovery.rows('10')),/synthetic-session|#/);
    await f.advance(1);
    await f.advance(60000);
    assert.equal(f.writes.length,2,JSON.stringify(f.notes));
    assert.deepEqual(f.writes.at(-1).body,expected);
    assert.equal(f.voice.selfMute,true);
    assert.equal(f.recovery.rows('10')[0].detail,'0');
  });
}

test('recovery cannot claim prior mutes, failures, excluded categories or switched-off jobs',async t=>{
  const f = timed(t);
  f.event({serverMute:true});
  assert.equal(await f.run('mute'),'already-set');
  f.event({serverMute:false});
  assert.equal(await f.run('mute',{category:'serious'}),'applied');
  assert.equal(f.recovery.rows('10')[0].detail,'0');
  assert.equal(await f.run('mute'),'applied');
  f.event({serverMute:true});
  f.cfg.enabled=false;
  f.recovery.reconfigure('10');
  f.cfg.enabled=true;
  await f.advance(5000);
  assert.equal(f.writes.length,2);
  f.event({serverMute:false});
  f.client.rest.patch=async()=>{throw Error('offline');};
  assert.equal(await f.run('mute'),'discord-error');
  assert.equal(f.recovery.rows('10')[0].detail,'0');
});

test('manual unmute and remute, audience changes and lost roles cancel timers',async t=>{
  for (const change of [
    f=>{f.event({serverMute:false}); f.event({serverMute:true});},
    f=>{f.event({channelId:'31'}); f.event({channelId:'30'});},
    f=>f.event({sessionId:'new'}),
    f=>{f.speaker.roles=['13'];},
    f=>{f.guild.members.me.roles.cache.get('11').permissions={has:()=>false};},
    f=>f.event({serverDeaf:true}),
    f=>{f.guild.ownerId='20';},
  ]) {
    const f = timed(t);
    assert.equal(await f.run('mute'),'applied');
    f.event({serverMute:true});
    change(f);
    await f.advance(5000);
    assert.equal(f.writes.length,1);
  }
});

test('a user moving on, a full original room or a deleted return channel cancels the move',async t=>{
  for (const change of [
    f=>f.event({channelId:null}),
    f=>{f.event({channelId:'32'}); f.event({channelId:'31'});},
    f=>f.guild.channels.cache.delete('30'),
    f=>Object.defineProperty(f.guild.channels.cache.get('30'),'full',{value:true}),
  ]) {
    const f = timed(t);
    await f.run('move');
    f.event({channelId:'31'});
    change(f);
    await f.advance(9000);
    assert.equal(f.writes.length,1);
  }
});

test('after restart only matching audit evidence and the same voice session can restore a timer',async t=>{
  for(const mode of ['own','move','merged','staff','other-bot','unverified','changed','disabled']){
    const f = timed(t);
    const move = ['move','merged'].includes(mode);
    await f.run(move ? 'move' : 'mute');
    f.event(move ? {channelId:'31'} : {serverMute:true});
    f.cfg.resume = mode !== 'disabled';
    const own={executorId:mode==='other-bot'?'98':'99',targetId:'20',reason:f.writes[0].reason,
      changes:[{key:'mute',new:true}],extra:{channel:{id:'31'},count:mode==='merged'?2:1}};
    const staff={...own,executorId:'5',reason:'staff'};
    f.guild.fetchAuditLogs=async()=>({entries:mode==='staff'?[staff,own]:mode==='unverified'?[]:[own]});
    f.restart();
    if (mode==='changed') f.voice.sessionId='other';
    await f.advance(9000);
    assert.equal(f.writes.length,['own','move'].includes(mode)?2:1,mode);
  }
});

test('recovery rechecks state after async role lookup and never replays failed REST writes',async t=>{
  const f = timed(t);
  await f.run('mute');
  f.event({serverMute:true});
  f.guild.members.fetchMe=async()=>{ f.event({serverMute:false}); return f.guild.members.me; };
  await f.advance(5000);
  assert.equal(f.writes.length,1);
  const g = timed(t);
  await g.run('mute');
  g.event({serverMute:true});
  let attempts=0;
  g.client.rest.patch=async()=>{attempts++; throw Error('offline');};
  await g.advance(5000);
  await g.advance(5000);
  assert.equal(attempts,1);
  assert.match(g.notes.at(-1),/manually/);
});

for (const [action, body] of [
  ['move', { channel_id: '31' }], ['disconnect', { channel_id: null }],
  ['mute', { mute: true }], ['deafen', { deaf: true }],
]) {
  test(`voice moderation sends only the speaker's ${action} to Discord`, async t => {
    const { run, writes } = fixture(t);
    assert.equal(await run({ action, category: 'serious' }), 'applied');
    assert.deepEqual(writes, [{ path: '/guilds/10/members/20', body, reason: 'Kiku voice moderation (serious)' }]);
  });
}

test('invalid actions and categories, missing mics and disconnected calls never write', async t => {
  const { run, writes, session } = fixture(t);
  for (const action of ['off', 'ban', 'toString', ['mute']]) assert.equal(await run({ action }), 'invalid-rule');
  assert.equal(await run({ category: 'untrusted text' }), 'invalid-rule');
  assert.equal(await run({ userId: '21' }), 'inactive');
  session.connection.state.status = 'disconnected';
  assert.equal(await run(), 'inactive');
  assert.deepEqual(writes, []);
});

test('bot, guild owner, operator, equal or higher roles and moderators are protected', async t => {
  const { run, speaker, guild, writes } = fixture(t);
  assert.equal(await run({ operators: new Set(['20']) }), 'protected');
  guild.ownerId = '20';
  assert.equal(await run(), 'protected');
  guild.ownerId = '90';
  for (const id of ['11', '13']) {
    speaker.roles = [id];
    assert.equal(await run(), 'protected');
  }
  speaker.roles = [];
  speaker.user.bot = true;
  assert.equal(await run(), 'protected');
  assert.deepEqual(writes, []);
  for (const options of [
    { speakerPermissions: P.Administrator }, { speakerPermissions: P.ModerateMembers },
    { sourceOverrides: [{ type: 1, id: '20', allow: String(P.MuteMembers), deny: '0' }] },
  ]) {
    const f = fixture(t, options);
    assert.equal(await f.run(), 'protected');
    assert.deepEqual(f.writes, []);
  }
});

test('refreshing roles rechecks the same call, mic, voice channel and policy before any write', async t => {
  for (const change of [
    f => { f.session.closed = true; },
    f => { f.session.mics.set('20', {}); },
    f => { f.guild.voiceStates.cache.get('20').channelId = '31'; },
    f => { f.guild.voiceStates.cache.get('99').channelId = null; },
    f => { f.current = false; },
  ]) {
    const f = fixture(t);
    f.current = true;
    f.client.rest.get = async () => { change(f); return f.speaker; };
    assert.equal(await f.run({ isCurrent: () => f.current }), 'inactive');
    assert.deepEqual(f.writes, []);
  }
});

test('channel overrides cannot be bypassed to moderate or move into a restricted room', async t => {
  const deny = (id, permission) => [{ type: 1, id, allow: '0', deny: String(permission) }];
  for (const [action, permission] of [
    ['move', P.MoveMembers], ['disconnect', P.MoveMembers], ['mute', P.MuteMembers], ['deafen', P.DeafenMembers],
  ]) {
    const f = fixture(t, { sourceOverrides: deny('99', permission) });
    assert.equal(await f.run({ action }), 'missing-permission');
    assert.deepEqual(f.writes, []);
  }
  for (const destinationOverrides of [deny('20', P.Connect), deny('20', P.ViewChannel), deny('99', P.Connect), deny('99', P.MoveMembers)]) {
    const f = fixture(t, { destinationOverrides });
    assert.equal(await f.run(), 'missing-permission');
    assert.deepEqual(f.writes, []);
  }
});

test('rejects missing, same, stage and full rooms and skips existing server flags', async t => {
  const { run, guild, writes } = fixture(t);
  for (const channelId of ['30', '32', 'not-here']) assert.equal(await run({ channelId }), 'invalid-destination');
  guild.channels.cache.get('31').userLimit = 1;
  guild.voiceStates.cache.set('21', { channelId: '31', member: { id: '21' } });
  assert.equal(await run(), 'invalid-destination');
  Object.assign(guild.voiceStates.cache.get('20'), { serverMute: true, serverDeaf: true });
  for (const action of ['mute', 'deafen']) assert.equal(await run({ action }), 'already-set');
  assert.deepEqual(writes, []);
});

test('lookup and action failures return a fixed status without leaking Discord errors', async t => {
  for (const method of ['get', 'patch']) {
    const f = fixture(t);
    f.client.rest[method] = async () => { throw new Error('private data'); };
    assert.equal(await f.run(), 'discord-error');
    assert.deepEqual(f.writes, []);
  }
});

test('Funny never counts points, warns, times out, kicks or bans a speaker', async t => {
  const { run, writes } = fixture(t);
  for (const action of seriousActions) {
    assert.equal(await run({ ...serious, category: 'funny', action }), 'invalid-rule');
  }
  assert.deepEqual(writes, []);
});

test('a count checks speaker eligibility but requires no moderation privileges or Discord write', async t => {
  const { run, writes, speaker } = fixture(t, { botPermissions: 0n });
  assert.equal(await run({ ...serious, action: 'count' }), 'applied');
  speaker.roles = ['13'];
  assert.equal(await run({ ...serious, action: 'count' }), 'protected');
  assert.deepEqual(writes, []);
});

test('a warning only pings the speaker in the current voice chat and never posts speech or embeds', async t => {
  const { run, writes } = fixture(t);
  const warning = 'Stop. {points} points. @everyone @here <@21> <@!22> <@&23> <@20> https://example.org';
  assert.equal(await run({ ...serious, action: 'warn', warning, text: 'private transcript', channelId: '31' }), 'applied');
  assert.equal(writes.length, 1);
  const [{ method, path, body, files }] = writes;
  assert.equal(method, 'post');
  assert.equal(path, '/channels/30/messages');
  assert.equal(body.content, '<@20> Stop. 2 points. ＠everyone ＠here <＠21> <＠!22> <＠&23> <＠20> https://example.org');
  assert.deepEqual(body.allowed_mentions, { parse: [], users: ['20'], replied_user: false });
  assert.equal(body.flags, MessageFlags.SuppressEmbeds);
  assert.equal(body.embeds, undefined);
  assert.equal(body.tts, false);
  assert.deepEqual(files, []);
});

test('warning templates support plain text and repeatable placeholders with validated integer points', async t => {
  const { run, writes } = fixture(t);
  const warn = (warning, points) => run({ category: 'serious', action: 'warn', warning, points });
  for (const text of ['', ' \t\r\n', null, ['warn'], 'x'.repeat(301)]) assert.equal(await warn(text), 'invalid-rule');
  for (const points of [undefined, '5', -1, 2.7, Infinity, '0 <@21>']) {
    assert.equal(await warn('Points {points}', points), 'invalid-rule');
  }
  assert.deepEqual(writes, []);
  assert.equal(await warn('x'.repeat(300)), 'applied');
  assert.equal(await warn('{points} / {points}', 3), 'applied');
  assert.deepEqual(writes.map(w => w.body.content), ['<@20> ' + 'x'.repeat(300), '<@20> 3 / 3']);
});

test('timeouts accept 1 minute to 28 days and never shorten a longer timeout', async t => {
  const { run, speaker, writes } = fixture(t);
  const timeout = timeoutMinutes => run({ ...serious, action: 'timeout', timeoutMinutes });
  for (const minutes of [undefined, 0, -1, 1.1, '10', 40321]) assert.equal(await timeout(minutes), 'invalid-rule');
  speaker.communication_disabled_until = new Date(Date.now() + 3600000).toISOString();
  assert.equal(await timeout(30), 'already-set');
  assert.deepEqual(writes, []);
  for (const minutes of [40320, 1]) {
    const start = Date.now();
    assert.equal(await timeout(minutes), 'applied');
    const { path, body, reason } = writes.at(-1);
    assert.equal(path, '/guilds/10/members/20');
    assert.equal(reason, 'Kiku voice moderation (serious)');
    const scheduled = Date.parse(body.communication_disabled_until) - minutes * 60000;
    assert.ok(scheduled >= start && scheduled <= Date.now());
    speaker.communication_disabled_until = null;
  }
});

test('kick and ban target the current speaker only and preserve all message history', async t => {
  for (const [action, expected] of [
    ['kick', { method: 'delete', path: '/guilds/10/members/20' }],
    ['ban', { method: 'put', path: '/guilds/10/bans/20', body: { delete_message_seconds: 0 } }],
  ]) {
    const { run, writes } = fixture(t);
    assert.equal(await run({ ...serious, action, targetId: '21', deleteMessageSeconds: 86400 }), 'applied');
    assert.deepEqual(writes, [{ ...expected, reason: 'Kiku voice moderation (serious)' }]);
  }
});

test('serious actions respect channel send restrictions and require actual guild moderation rights', async t => {
  for (const [action, permission] of [
    ['warn', P.SendMessages], ['kick', P.KickMembers], ['ban', P.BanMembers], ['timeout', P.ModerateMembers],
  ]) {
    const f = fixture(t, {
      botPermissions: action === 'warn' ? permissions : permissions & ~permission,
      sourceOverrides: [{ type: 1, id: '99', allow: action === 'warn' ? '0' : String(permission),
        deny: action === 'warn' ? String(permission) : '0' }],
    });
    assert.equal(await f.run({ ...serious, action }), 'missing-permission');
    assert.deepEqual(f.writes, []);
  }
});

test('serious actions reject protected, substituted, unattached and stale speakers', async t => {
  for (const action of seriousActions) {
    const { run, writes, client, speaker } = fixture(t);
    const apply = options => run({ ...serious, action, ...options });
    assert.equal(await apply({ operators: new Set(['20']) }), 'protected');
    assert.equal(await apply({ userId: '21' }), 'inactive');
    speaker.roles = ['13'];
    assert.equal(await apply(), 'protected');
    speaker.roles = ['12'];
    client.rest.get = async () => ({ ...speaker, user: { ...speaker.user, id: '21' } });
    assert.equal(await apply(), 'inactive');
    let active = true;
    client.rest.get = async () => { active = false; return speaker; };
    assert.equal(await apply({ isCurrent: () => active }), 'inactive');
    assert.deepEqual(writes, []);
  }
});

test('new Discord write failures are redacted', async t => {
  for (const [action, method] of [['warn', 'post'], ['timeout', 'patch'], ['kick', 'delete'], ['ban', 'put']]) {
    const f = fixture(t);
    f.client.rest[method] = async () => { throw new Error('private data'); };
    assert.equal(await f.run({ ...serious, action }), 'discord-error');
    assert.deepEqual(f.writes, []);
  }
});
