import { test } from 'node:test';
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { Client, Guild, PermissionFlagsBits as P } from 'discord.js';
import { VoiceModeration } from '../src/moderation.js';
import { startControlBridge } from '../setup/control-bridge.mjs';

const guildId = '111111111111111111', otherId = '222222222222222222', botId = '333333333333333333';
const access = P.ViewChannel | P.Connect | P.Speak;
const voice = P.MuteMembers | P.DeafenMembers | P.SendMessages | P.MoveMembers;
const server = P.ModerateMembers | P.KickMembers | P.BanMembers;
const overwrite = (deny, allow = 0n) => [{ id: botId, type: 1, deny: String(deny), allow: String(allow) }];

// Real discord.js permissions and role order with synthetic gateway data.
// The only allowed REST read in these tests is a mocked bot member refresh.
function fixture(t, options = {}) {
  const dataDir = mkdtempSync(join(tmpdir(), 'kiku-permissions-'));
  const client = new Client({ intents: [] });
  t.after(async () => { await client.destroy(); rmSync(dataDir, { recursive:true, force:true, maxRetries:4 }); });
  const bot = { user:{ id:botId, username:'Bot', bot:true }, roles:['11'], joined_at:'2025-01-01T00:00:00Z' };
  client.user = bot.user;
  const requests = [];
  client.rest.request = async () => { throw new Error('Unexpected REST request'); };
  client.rest.get = async path => {
    requests.push(path);
    if (path !== '/guilds/' + guildId + '/members/' + botId) throw new Error('Unexpected member');
    return { ...bot, roles:['12'] };
  };
  const add = (id, { flags = voice | server, source = [], target = [], connected = true, otherRole = 1 } = {}) => {
    const channel = n => String((id === guildId ? 30 : 50) + n);
    const guild = new Guild(client, {
      id, name:'Studio', owner_id:'999999999999999999', members:[bot],
      roles:[
        {id, name:'@everyone', position:0, permissions:String(access)},
        {id:'11', name:'Kiku', position:2, permissions:String(flags)},
        {id:'12', name:'Private role name', position:otherRole, permissions:'0'},
      ],
      channels:[
        {id:channel(0),name:'Source',type:2,permission_overwrites:source},
        {id:channel(1),name:'Room',type:2,permission_overwrites:target},
        {id:channel(2),name:'Stage',type:13,permission_overwrites:[]},
        {id:channel(3),name:'Chat',type:0,permission_overwrites:[]},
      ],
      voice_states: connected ? [{user_id:botId,channel_id:channel(0)}] : [],
    });
    client.guilds.cache.set(id,guild);
    return guild;
  };
  const guild = add(guildId,options);
  const mod = new VoiceModeration({ client, dataDir });
  const view = () => mod.control({method:'GET'}).servers[0].permissions;
  return { mod, guild, view, add, requests, dataDir };
}

test('all supported actions show bot rights independently of saved rules and guard against guaranteed pings', t => {
  const {view,requests} = fixture(t);
  const {actions,channels,sourceChannelId,roles} = view();
  assert.equal(sourceChannelId,'30');
  assert.equal(roles.status,'ok');
  assert.deepEqual(Object.keys(actions).sort(), ['ban','deafen','disconnect','kick','move','mute','points','timeout','warn']);
  for (const [action,check] of Object.entries(actions)) {
    assert.equal(check.status,'ok',action);
    assert.ok(check.required.includes('View Channel') && check.required.includes('Connect'));
  }
  assert.deepEqual(actions.warn.required, ['View Channel','Connect','Send Messages']);
  assert.match(actions.warn.detail,/Notifications depend/);
  assert.match(actions.points.detail,/each enabled step/);
  assert.deepEqual(channels.map(c => [c.id,c.status]), [['30','limited'],['31','ok']]);
  assert.equal(requests.length,0);
});

test('effective source permissions, guild-only flags and destination access stay separate', t => {
  const {actions,channels} = fixture(t,{flags:voice, source:overwrite(P.MuteMembers | P.SendMessages, server),
    target:overwrite(P.Connect)}).view();
  for (const [name,permission] of [['mute','Mute Members'], ['warn','Send Messages'], ['timeout','Timeout Members'],
    ['kick','Kick Members'], ['ban','Ban Members'], ['move','Connect']]) {
    assert.equal(actions[name].status,'missing',name);
    assert.ok(actions[name].detail.includes(permission),name);
  }
  assert.equal(channels[1].status,'missing');
  assert.equal(actions.disconnect.status,'ok');
  assert.equal(actions.deafen.status,'ok');
  const denied = fixture(t,{source:overwrite(P.DeafenMembers | P.MoveMembers)}).view();
  for (const action of ['move','disconnect','deafen']) assert.equal(denied.actions[action].status,'missing');
  assert.match(denied.channels[1].detail,/current voice channel/);
});

test('without an active voice channel, permissions reflect all rooms and moves need a distinct source', t => {
  const {guild,view} = fixture(t,{connected:false, target:overwrite(P.Speak | P.SendMessages)});
  const result = view();
  assert.equal(result.sourceChannelId,'');
  assert.equal(result.actions.warn.status,'limited');
  assert.match(result.actions.warn.detail,/1 of 2/);
  assert.equal(result.channels[0].status,'missing');
  assert.equal(result.channels[1].status,'ok', 'Speak is only needed to start a call');
  guild.channels.cache.delete('31');
  assert.equal(view().actions.warn.status,'ok');
  assert.equal(view().actions.move.status,'limited');
  guild.channels.cache.delete('30');
  assert.equal(view().actions.warn.status,'limited');
});

test('full destinations, higher roles and missing channel data produce independent, redacted warnings', t => {
  const {guild,view} = fixture(t,{otherRole:5});
  const room = guild.channels.cache.get('31');
  room.userLimit = 1;
  guild.voiceStates.cache.set('42', {channelId:room.id, member:{id:'42'}});
  assert.equal(view().roles.status,'limited');
  assert.equal(view().actions.move.status,'limited');
  assert.match(view().channels[1].detail,/full/);
  room.permissionsFor = () => { throw new Error('Sensitive details'); };
  assert.equal(view().actions.move.status,'unknown');
  assert.equal(view().actions.disconnect.status,'ok');
  assert.doesNotMatch(JSON.stringify(view()), /Private role name|Sensitive details|333333333333333333/);
  guild.members.cache.delete(botId);
  const missing = view();
  for (const row of [...Object.values(missing.actions), ...missing.channels, missing.roles]) assert.equal(row.status,'unknown');
});

test('administrator bypasses overwrites but does not bypass the role order', t => {
  const {view,guild} = fixture(t,{flags:P.Administrator,source:overwrite(access | voice),target:overwrite(access | voice)});
  assert.ok(Object.values(view().actions).every(c => c.status === 'ok'));
  guild.roles.cache.delete('11');
  assert.equal(view().roles.status,'limited');
  assert.notEqual(view().actions.points.status, 'ok');
});

test('private refresh checks only the chosen bot membership and handles failed Discord reads without leaking errors', async t => {
  const {mod,add,requests,dataDir,guild} = fixture(t);
  add(otherId);
  const bridge = startControlBridge({ dataDir,port:0,log:()=>{},handlers:{'/api/moderation':r => mod.control(r)} });
  if (!bridge.server.listening) await once(bridge.server,'listening');
  t.after(() => bridge.close());
  const url = 'http://127.0.0.1:' + bridge.port + '/api/moderation?refreshPermissions=';
  const headers = {Authorization:'Bearer ' + readFileSync(bridge.tokenFile,'utf8')};
  assert.equal((await fetch(url + guildId)).status,401);
  assert.equal((await fetch(url + 'invalid',{headers})).ok,false);
  assert.deepEqual(requests,[]);
  const refresh = async () => (await fetch(url + guildId,{headers})).json();
  const {servers} = await refresh();
  assert.deepEqual(requests,['/guilds/' + guildId + '/members/' + botId]);
  assert.deepEqual(servers.map(s => s.permissions.actions.kick.status),['missing','ok']);
  const fetchMe = guild.members.fetchMe;
  guild.members.fetchMe = async () => { throw new Error('Private Discord error'); };
  const failed = await refresh();
  assert.deepEqual(failed.servers.map(s => s.permissions.actions.kick.status),['unknown','ok']);
  assert.doesNotMatch(JSON.stringify(failed), /Private Discord error/);
  const post = mod.control({method:'POST',body:{guildId,settings:servers[0].settings}});
  assert.equal(post.servers[0].permissions.actions.kick.status,'unknown');
  guild.members.fetchMe = fetchMe;
  assert.equal((await refresh()).servers[0].permissions.actions.kick.status,'missing');
});
