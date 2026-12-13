import { test } from 'node:test';
import assert from 'node:assert/strict';
import { ChannelType, Client, Guild, PermissionFlagsBits as P } from 'discord.js';
import { IntegrationSoundboard, soundboardPage } from '../src/integration-soundboard.js';

async function fixture(t, deny = null) {
  const client = new Client({ intents: [] });
  const members = ['Kiku', 'Ada'].map((username, index) => ({
    user: { id: String(20 + index), username, bot: !index }, roles: [],
  }));
  client.user = members[0].user;
  const guild = new Guild(client, {
    id: '10', name: 'Test', owner_id: '98', members,
    roles: [{ id: '10', name: '@everyone', position: 0, permissions: String(P.ViewChannel | P.Connect | P.Speak | P.UseSoundboard) }],
    channels: [{ id: '30', type: ChannelType.GuildVoice, name: 'Call',
      permission_overwrites: deny ? [{ id: deny, type: 1, allow: '0', deny: String(P.UseSoundboard) }] : [] }],
    voice_states: members.map(m => ({ user_id: m.user.id, channel_id: '30', mute: false, deaf: false,
      self_mute: false, self_deaf: false, suppress: false })),
  });
  client.guilds.cache.set(guild.id, guild);
  const writes = [], logs = [], room = guild.channels.cache.get('30');
  const guildSounds = [
    { sound_id: '321', guild_id: '10', name: 'Yay', available: true },
    { sound_id: '322', guild_id: '10', name: 'No', available: false },
    { sound_id: '333', guild_id: '11', name: 'Elsewhere', available: true },
  ];
  client.rest.request = async () => { throw new Error('Unexpected REST call'); };
  client.rest.get = async path => {
    if (path === '/soundboard-default-sounds') return [{ sound_id: '1', name: 'Clap', available: true }];
    if (path === '/guilds/10/soundboard-sounds') return { items: guildSounds };
    if (path === '/guilds/10/members/21') return members[1];
    throw new Error('Unexpected read');
  };
  client.rest.post = async (path, { body }) => { writes.push([path, JSON.parse(JSON.stringify(body))]); };
  const call = { guildId: '10', channelId: '30', mics: new Map([['21', {}]]), connection: { state: { status: 'ready' } } };
  const friendship = { score: 30, banter: true };
  let now = 1000, random = 0;
  const config = {};
  const board = new IntegrationSoundboard({
    client, settings: () => config, now: () => now, random: () => random, session: () => call,
    store: { friendship: () => friendship }, report: (guildId, page, line) => logs.push(line),
  });
  t.after(() => { board.close(); return client.destroy(); });
  await board.discover();
  const fields = soundboardPage({ guild, defaults: board.defaults }).sections.flatMap(s => s.fields);
  const defaults = Object.fromEntries(fields.map(f => [f.key, f.default]));
  Object.assign(config, defaults, { enabled: true, chatEnabled: true, voiceEnabled: true, automatic: true, sound1: '1', sound2: '321' });
  const send = (text, addressed = true, serious = false, overrides = {}) => board.handle({
    guild, channel: room, source: 'voice', text, userId: '21', isCurrent: () => true, ...overrides,
  }, addressed, serious);
  return { client, guild, guildSounds, call, board, config, fields, friendship, writes, logs, send,
    advance: ms => { now += ms; }, chance: n => { random = n; } };
}

test('soundboard discovery exposes only available local and Discord sounds, with all activation switches off', async t => {
  const f = await fixture(t);
  for (const field of f.fields) if (field.type === 'toggle') assert.equal(field.default, false);
  assert.deepEqual(f.fields.find(field => field.key === 'sound1').options.map(o => o.id), ['none', '1', '321']);
  assert.throws(() => f.board.validate({ ...f.config, sound1: '333' }, f.guild), /available/);
  assert.throws(() => f.board.validate({ ...f.config, alias2: 'Applause' }, f.guild), /different/);
  f.guildSounds.shift();
  f.advance(61000);
  await f.board.discover();
  assert.equal(f.guild.soundboardSounds.cache.has('321'), false);
  await f.send('sound Victory');
  assert.deepEqual(f.writes, []);
});

test('only explicit aliases trigger Discord soundboard requests, sharing a cooldown across chat and voice', async t => {
  const f = await fixture(t);
  assert.equal(f.board.matches('spiel den Sound Applause.'), true);
  assert.equal(f.board.matches('that sounds good'), false);
  await f.send('spiel den Sound Applause', false);
  await f.send('sound Applause and a private phrase');
  assert.deepEqual(f.writes, []);
  await Promise.all([f.send('spiel den Sound Applause!'), f.send('play sound Victory')]);
  await f.send('sound Victory', true, false, { source: 'chat' });
  f.advance(30000);
  await f.send('sound Victory', true, false, { source: 'chat' });
  assert.deepEqual(f.writes, [
    ['/channels/30/send-soundboard-sound', { sound_id: '1' }],
    ['/channels/30/send-soundboard-sound', { sound_id: '321', source_guild_id: '10' }],
  ]);
  assert.doesNotMatch(f.logs.join(' '), /private phrase|Applause/);
});

test('contextual sounds honor whole phrases, friendship, opt-out, chance and Serious matches', async t => {
  const f = await fixture(t), say = () => f.send('Hey, well done!', false);
  await f.send('well doneish', false);
  await f.send('well done', false, false, { source: 'chat' });
  await f.send('well done', false, true);
  f.friendship.banter = false;
  await say();
  f.friendship.banter = true;
  f.friendship.score = 29.9;
  await say();
  f.friendship.score = 30;
  f.chance(.25);
  await say();
  assert.deepEqual(f.writes, []);
  f.chance(.24);
  assert.equal(await say(), false, 'a reaction leaves the final available for conversation');
  assert.equal(f.writes.length, 1);
});

test('a banter opt-out or settings change while Discord checks membership prevents playback', async t => {
  const f = await fixture(t);
  const get = f.client.rest.get;
  f.client.rest.get = path => { f.friendship.banter = false; return get(path); };
  await f.send('well done', false);
  f.client.rest.get = path => { f.config.enabled = false; return get(path); };
  await f.send('sound Applause');
  assert.deepEqual(f.writes, []);
});

test('both parties need soundboard permission, voice presence, unmuted audio and a current attached mic', async t => {
  for (const id of ['20', '21']) {
    const denied = await fixture(t, id);
    await denied.send('sound Applause');
    assert.deepEqual(denied.writes, []);
    const f = await fixture(t), state = f.guild.voiceStates.cache.get(id);
    for (const flag of ['serverMute', 'selfMute', 'serverDeaf', 'selfDeaf', 'suppress']) {
      state[flag] = true;
      await f.send('sound Applause');
      state[flag] = false;
    }
    state.channelId = '31';
    await f.send('sound Applause');
    assert.deepEqual(f.writes, []);
  }
  const f = await fixture(t);
  f.call.connection.state.status = 'disconnected';
  await f.send('sound Applause');
  f.call.connection.state.status = 'ready';
  const get = f.client.rest.get;
  f.client.rest.get = path => { f.call.mics.set('21', {}); return get(path); };
  await f.send('sound Applause');
  f.call.mics.clear();
  await f.send('sound Applause');
  assert.deepEqual(f.writes, []);
});
