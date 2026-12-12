import { test } from 'node:test';
import assert from 'node:assert/strict';
import { ChannelType, Client, Guild, PermissionFlagsBits as P } from 'discord.js';
import { applyVoiceAction } from '../src/voice-actions.js';

// Exercise discord.js role ordering, channel overrides, and outgoing REST
// payloads with synthetic gateway data and no Discord login or network I/O.
function fixture(t, { speakerPermissions = 0n, sourceOverrides = [], destinationOverrides = [] } = {}) {
  const client = new Client({ intents: [] });
  t.after(() => client.destroy());
  client.user = { id: '99' };
  const speaker = { user: { id: '20', username: 'speaker', bot: false }, roles: ['12'] };
  const bot = { user: { id: '99', username: 'kiku', bot: true }, roles: ['11'] };
  const guild = new Guild(client, {
    id: '10', name: 'Test', owner_id: '90',
    roles: [
      { id: '10', name: '@everyone', position: 0, permissions: String(P.Connect | P.ViewChannel) },
      { id: '11', name: 'Kiku', position: 2, permissions: String(P.MoveMembers | P.MuteMembers | P.DeafenMembers) },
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
