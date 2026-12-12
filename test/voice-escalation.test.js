import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { Client, Guild, ChannelType, PermissionFlagsBits as P } from 'discord.js';
import { VoiceModeration } from '../src/moderation.js';
import { Store } from '../src/store.js';

test('voice finals escalate from warning to timeout within cooldown and never score moderators', async t => {
  const dataDir = await mkdtemp(join(tmpdir(), 'kiku-escalation-'));
  const store = new Store(dataDir);
  const client = new Client({ intents: [] });
  t.after(async () => {
    await client.destroy();
    store.close();
    await rm(dataDir, { recursive: true, force: true, maxRetries: 5 });
  });

  const guildId = '111111111111111111', channelId = '30';
  const members = [
    { user: { id: '99', username: 'Kiku', bot: true }, roles: ['11'] },
    { user: { id: '20', username: 'Speaker', bot: false }, roles: [] },
    { user: { id: '21', username: 'Moderator', bot: false }, roles: ['12'] },
  ];
  client.user = members[0].user;
  const guild = new Guild(client, {
    id: guildId, name: 'Test', owner_id: '90', members,
    roles: [
      { id: guildId, position: 0, permissions: String(P.ViewChannel | P.Connect) },
      { id: '11', position: 2, permissions: String(P.ModerateMembers | P.SendMessages) },
      { id: '12', position: 1, permissions: String(P.ModerateMembers) },
    ],
    channels: [{ id: channelId, type: ChannelType.GuildVoice, name: 'Call', permission_overwrites: [] }],
    voice_states: members.map(m => ({ user_id: m.user.id, channel_id: channelId })),
  });
  client.guilds.cache.set(guildId, guild);
  const writes = [];
  client.rest.request = async () => { throw new Error('Unexpected REST request'); };
  client.rest.get = async path => members.find(m => path.endsWith('/' + m.user.id));
  client.rest.post = async (path, { body }) => {
    writes.push([path, body.content]);
    return { id: '40', channel_id: channelId, type: 0, author: client.user, content: body.content };
  };
  client.rest.patch = async (path, { body }) => {
    writes.push([path, Date.parse(body.communication_disabled_until)]);
    return members[1];
  };

  const now = Date.now(), logs = [];
  const mod = new VoiceModeration({ dataDir, client, store, now: () => now, log: line => logs.push(line) });
  const server = () => mod.control({ method: 'GET' }).servers[0];
  const { settings } = server();
  settings.previewOnly = false;
  settings.cooldownSeconds = 60;
  Object.assign(settings.serious, { enabled: true, warning: 'Please stop. Points {points}.', resetAfterLast: false });
  settings.serious.steps[1].timeoutMinutes = 3;
  mod.control({ method: 'POST', body: { guildId, settings } });
  const session = { guildId, channelId, connection: { state: { status: 'ready' } }, mics: new Map([['20', {}], ['21', {}]]) };
  const say = (eventId, userId = '20') => mod.onFinal({ session, userId, eventId, text: 'You idiot!', isCurrent: () => true });

  await say('a', '21');
  assert.match(server().lastResult, /protected/);
  assert.deepEqual(server().points, []);
  assert.deepEqual(writes, []);

  // Two distinct utterances arrive together with a duplicate ASR delivery.
  await Promise.all([say('a'), say('a'), say('b')]);
  assert.deepEqual(writes[0], ['/channels/30/messages', '<@20> Please stop. Points 1.']);
  assert.equal(writes[1][0], `/guilds/${guildId}/members/20`);
  assert.ok(writes[1][1] >= now + 180000 && writes[1][1] <= Date.now() + 180000);
  assert.equal(store.moderationScore(guildId, '20', 0), 2);
  await say('c');
  assert.equal(writes.length, 2, 'repeating the same tier respects cooldown');
  assert.deepEqual(server().points.map(p => p.points), [3]);
  assert.doesNotMatch(logs.join(' '), /idiot|Please stop|<@20>/i);
});
