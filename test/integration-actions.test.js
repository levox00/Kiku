import { test } from 'node:test';
import assert from 'node:assert/strict';
import { DatabaseSync } from 'node:sqlite';
import { Client, Guild, ChannelType, PermissionFlagsBits as P } from 'discord.js';
import { IntegrationActions, actionPage, validate } from '../src/integration-actions.js';
import { parseAction } from '../src/integration-actions-rules.js';

// Use real discord.js payloads, permissions and role ordering with no gateway
// login or HTTP. Only the REST boundary and incoming interactions are simulated.
function fixture(t, options = {}) {
  const db = new DatabaseSync(':memory:');
  const client = new Client({ intents: [] });
  const roles = [
    { id: '10', name: '@everyone', position: 0, permissions: String(P.ViewChannel | P.SendMessages | P.SendPolls | P.Connect | P.Speak | P.ChangeNickname) },
    { id: '11', name: 'Kiku', position: 3, permissions: String(P.ManageRoles | P.ManageChannels | P.ManageNicknames | P.MoveMembers) },
    { id: '12', name: 'Gaming host', position: 2, permissions: String(P.ManageRoles) },
    { id: '13', name: 'Minecraft', position: 1, permissions: '0' },
  ];
  const members = ['Kiku', 'Ada', 'Max', 'Robin'].map((username, index) => ({
    user: { id: String(20 + index), username, bot: index === 0 }, nick: null,
    roles: index < 2 ? [String(11 + index)] : [],
  }));
  client.user = members[0].user;
  const guild = new Guild(client, {
    id: '10', name: 'Studio', owner_id: '98', roles, members,
    channels: ['Chat', 'Call', 'A', 'B'].map((name, i) => ({
      id: String(30 + i), name, type: i ? ChannelType.GuildVoice : ChannelType.GuildText, permission_overwrites: [],
    })),
    voice_states: members.map(m => ({ user_id: m.user.id, channel_id: '31' })),
  });
  client.guilds.cache.set(guild.id, guild);
  const session = { guildId: '10', channelId: '31', owner: '21', connection: { state: { status: 'ready' } },
    mics: new Map([['21', {}], ['22', {}], ['23', {}]]) };
  const calls = [], cards = [], reports = [], replies = [];
  client.rest.request = async () => { throw new Error('Unexpected REST call'); };
  client.rest.get = async path => path.includes('/roles/') ? roles.find(r => path.endsWith('/' + r.id))
    : members.find(m => path.endsWith('/' + m.user.id));
  client.rest.post = async (path, { body }) => {
    calls.push({ path, body });
    if (path === '/guilds/10/channels') return { ...body, id: '50', guild_id: '10' };
    if (path === '/users/@me/channels') return { id: '51', type: ChannelType.DM, recipients: [members[1].user] };
    const message = { id: String(100 + calls.length), channel_id: path.split('/')[2], author: client.user, type: 0, content: body.content };
    if (body.components?.length) cards.push({ ...message, buttons: body.components[0].components });
    return message;
  };
  client.rest.patch = async (path, { body }) => {
    const m = members.find(m => path.endsWith('/' + m.user.id));
    if ('nick' in body) m.nick = body.nick;
    calls.push({ path, body });
    return m;
  };
  client.rest.put = async path => { calls.push({ path }); };
  const fields = actionPage({ guild }).sections.flatMap(s => s.fields);
  const defaults = Object.fromEntries(fields.map(f => [f.key, f.default]));
  const config = { ...defaults, enabled: true, requestRole: '12', chatEnabled: true, voiceEnabled: true,
    firstChannel: '32', secondChannel: '33', grantRole: '13', ...options };
  let now = Date.now(), handler;
  const env = {
    client, store: { db }, settings: () => config, now: () => now, report: (...args) => reports.push(args[2]), session: () => session,
  };
  const reload = () => { handler?.close(); handler = new IntegrationActions(env); return handler; };
  t.after(async () => { handler.close(); db.close(); await client.destroy(); });
  const ask = (text, overrides = {}) => handler.handle({
    guild, text, member: guild.members.cache.get('21'), userId: '21', source: 'chat', isCurrent: () => true,
    reply: async s => replies.push(s), channel: guild.channels.cache.get(overrides.source === 'voice' ? '31' : '30'), ...overrides,
  });
  const click = async (label, userId = '21', card = cards.at(-1), overrides = {}) => {
    const customId = card?.buttons.find(b => b.label === label)?.custom_id;
    assert.ok(customId, 'Missing button ' + label + ': ' + JSON.stringify({ cards, reports, replies }));
    let response;
    const reply = async payload => { response = payload.content; };
    const handled = await handler.interaction({ isButton: () => true, customId, guildId: guild.id, channelId: card.channel_id,
      message: { id: card.id }, user: { id: userId }, deferReply: async () => {}, editReply: reply, reply, ...overrides });
    assert.equal(handled, true);
    return response;
  };
  return { actions: reload(), advance: ms => { now += ms; }, reload, env, guild, roles, members, session,
    defaults, config, fields, ask, click, calls, cards, reports, replies };
}

test('only explicit join requests can open a call confirmation', () => {
  for (const text of ['join', '/join', 'join bitte dem Voice-Call', 'Komm mal in den VC!',
    'kannst du den Voice Call joinen?', 'Könntest du bitte in den Sprachkanal kommen?',
    'Tritt dem Voicechat bei', 'Join my voice channel please', 'Could you join the call?', 'join us']) {
    assert.deepEqual(parseAction(text), {kind:'join'}, text);
  }
  for (const text of ['bitte nicht joinen', 'join their call', 'join <#123>', 'join the call and move us',
    'Kannst du nicht in den Call kommen?', 'Max sagt komm in den Call', 'how do I join?', 'join my team', 'join my chat']) {
    assert.equal(parseAction(text), undefined, text);
  }
});

test('action schema is opt-in and bilingual commands require an explicit request', t => {
  const f = fixture(t);
  for (const field of f.fields) if (field.type === 'toggle') assert.equal(field.default, false);
  assert.equal(f.defaults.requestRole, 'operators');
  assert.throws(() => validate({ ...f.config, teamsEnabled: true, moveTeams: true, firstChannel: '33' }, f.guild));
  assert.throws(() => validate({ ...f.config, roleEnabled: true, grantRole: '12' }, f.guild));
  assert.throws(() => validate({ ...f.config, pollEnabled: true, pollChoices: 'A | a' }, f.guild));
  for (const text of ['call me Pixel', 'Nenn mich Pixel', 'Someone said make two teams', 'ban Max', 'do not give me the Minecraft role']) {
    assert.equal(f.actions.matches(text), false);
  }
  for (const text of ['Ändere meinen Discord-Namen in Pixel.', 'move us all to the second channel', 'Spitznamen-Roulette', 'Create us a private gaming channel']) {
    assert.equal(f.actions.matches(text), true);
  }
  const now = new Date(2026, 11, 12, 12).getTime();
  assert.equal(parseAction('Erinnere mich morgen um 18 Uhr ans Training.', now).due, new Date(2026, 11, 13, 18).getTime());
  assert.equal(parseAction('Remind me tomorrow at 6 pm to train', now).due, new Date(2026, 11, 13, 18).getTime());
});

test('disabled sources, changed role, revoked settings, expiration and forged buttons cannot publish a poll', async t => {
  const f = fixture(t);
  const text = 'Umfrage: Spiel? | Ja | Nein';
  assert.equal(await f.ask(text), false);
  f.config.pollEnabled = true;
  f.config.chatChannel = '31';
  assert.equal(await f.ask(text), false);
  f.config.chatChannel = '30';
  await f.ask(text);
  await f.ask(text);
  assert.equal(f.cards.length, 1, 'cooldown');
  for (const overrides of [{ guildId: '11' }, { channelId: '31' }, { message: { id: '404' } }]) {
    assert.match(await f.click('Confirm', '21', f.cards[0], overrides), /expired/);
  }
  assert.match(await f.click('Confirm', '22'), /only/);
  f.members[1].roles = [];
  assert.match(await f.click('Confirm'), /expired/);
  f.members[1].roles = ['12'];
  f.advance(31000);
  await f.ask(text);
  f.config.pollEnabled = false;
  assert.match(await f.click('Confirm'), /expired/);
  f.config.pollEnabled = true;
  f.advance(31000);
  await f.ask(text);
  f.advance(91000);
  assert.match(await f.click('Confirm'), /expired/);
  assert.equal(f.calls.filter(c => c.body?.poll).length, 0);
});

test('native polls publish only confirmed options and model output cannot choose actions or insert text', async t => {
  const f = fixture(t, { pollEnabled: true, modelChoices: true, pollChoices: 'A | B' });
  f.env.ask = async () => '{"action":"ban","answers":["X","Y"]}';
  f.reload();
  await f.ask('Mach eine Abstimmung, was wir heute spielen.');
  assert.match(await f.click('Confirm'), /posted/);
  assert.match(await f.click('Confirm'), /expired/);
  f.advance(31000);
  await f.ask('Poll Tea or coffee');
  await f.click('Confirm');
  f.advance(31000);
  f.env.ask = async () => '{"action":"poll","answers":["Tea","coffee"]}';
  f.reload();
  await f.ask('Poll Tea or coffee');
  await f.click('Confirm');
  f.advance(31000);
  await f.ask('Umfrage: @everyone | <@123> | Nein');
  await f.click('Confirm');
  const polls = f.calls.filter(c => c.body.poll).map(c => c.body.poll);
  assert.deepEqual(polls.map(p => p.answers.map(a => a.poll_media.text)), [['A','B'], ['Tea','coffee'], ['Tea','coffee'], ['‹＠123>', 'Nein']]);
  assert.equal(polls[3].question.text, '＠everyone');
  for (const c of f.calls) assert.deepEqual(c.body.allowed_mentions.parse, []);
});

test('natural polls use the message options, restore missing list items and need confirmation',async t=>{
  const f=fixture(t,{naturalRequests:true,pollEnabled:true,pollChoices:'A | B'});
  const text='Lass alle abstimmen, was wir zocken: Minecraft, Valorant oder Rocket League?';
  let request;
  f.actions.ask=async r=>{
    request=r;
    return JSON.stringify({action:'poll',question:'Was zocken wir?',options:['Minecraft','Valorant']});
  };
  await f.ask(text);
  assert.equal(request.prompt,text);
  assert.deepEqual(request.responseFormat.json_schema.schema.oneOf.map(x=>x.properties.action.enum[0]),['poll','none']);
  assert.equal(f.calls.some(c=>c.body.poll),false);
  assert.match(f.cards[0].content,/Minecraft · Valorant · Rocket League/);
  await f.click('Confirm');
  const poll=f.calls.find(c=>c.body.poll).body.poll;
  assert.equal(poll.question.text,'Was zocken wir?');
  assert.deepEqual(poll.answers.map(a=>a.poll_media.text),['Minecraft','Valorant','Rocket League']);
});

test('inline polls and roulette require no saved choices or dialogue model',async t=>{
  const f=fixture(t,{pollEnabled:true,rouletteEnabled:true});
  assert.equal(f.defaults.pollChoices,'');
  assert.equal(f.defaults.rouletteNames,'');
  validate(f.config,f.guild);
  await f.ask('Poll Dinner? Pizza, Sushi or Pasta');
  assert.match(f.cards[0].content,/Pizza · Sushi · Pasta/);
  await f.ask('Nickname roulette: Fuchs, Hase und Bär');
  assert.match(f.cards.at(-1).content,/Fuchs · Hase · Bär/);
  await f.click('Confirm');
  assert.ok(['Fuchs','Hase','Bär'].includes(f.members[1].nick));
  f.advance(31000);
  await f.ask('Spitznamen-Roulette');
  await f.ask('Umfrage Abendessen?');
  assert.equal(f.cards.length,2);
  assert.match(f.replies[0],/Namen/);
  assert.match(f.replies[1],/Antworten/);
});

test('natural requests accept indirect chat without a keyword and reject a disabled action from the model',async t=>{
  const f=fixture(t,{naturalRequests:true,pollEnabled:true});
  const text='Alle sollen mitbestimmen, Pizza oder Pasta?';
  f.actions.ask=async()=>JSON.stringify({action:'nickname',name:'Pasta'});
  await f.ask(text);
  assert.equal(f.cards.length,0);
  f.advance(31000);
  f.actions.ask=async()=>JSON.stringify({action:'poll',question:'Was essen wir?',options:['Pizza','Pasta']});
  await f.ask(text);
  assert.match(f.cards.at(-1).content,/Pizza · Pasta/);
});

test('natural private room, temporary name and roulette stay within existing permissions',async t=>{
  const f=fixture(t,{naturalRequests:true,privateEnabled:true,nicknameEnabled:true,rouletteEnabled:true,rouletteNames:'Alpha | Beta'});
  f.actions.ask=async()=>JSON.stringify({action:'private',name:'Mondbasis',group:false});
  await f.ask('Könntest du mir einen neuen Sprachkanal namens Mondbasis bauen?');
  assert.match(f.cards[0].content,/Mondbasis/);
  assert.equal(f.calls.some(c=>c.path.endsWith('/channels')),false);
  await f.click('Confirm');
  assert.equal(f.calls.find(c=>c.path==='/guilds/10/channels').body.name,'Mondbasis');
  f.advance(3000);
  f.actions.ask=async()=>JSON.stringify({action:'nickname',name:'Pixel'});
  await f.ask('Verpass mir vorübergehend den Nicknamen Pixel!');
  assert.match(f.cards.at(-1).content,/Pixel/);
  await f.click('Cancel');
  assert.equal(f.members[1].nick,null);
  f.advance(3000);
  f.actions.ask=async()=>JSON.stringify({action:'roulette',options:['Fuchs','Hase','Bär']});
  await f.ask('Such mir per Nickname Roulette einen Namen aus Fuchs, Hase und Bär aus.');
  assert.match(f.cards.at(-1).content,/Fuchs · Hase · Bär\n/);
  await f.click('Confirm');
  assert.ok(['Fuchs','Hase','Bär'].includes(f.members[1].nick));
});

test('natural action translation never runs for disabled tools, sources, roles or negation',async t=>{
  const f=fixture(t,{nicknameEnabled:true});
  let asks=0;
  f.actions.ask=async()=>{asks++;return '{"action":"none"}';};
  const text='Verpass mir den Nicknamen Pixel';
  await f.ask(text);
  f.config.naturalRequests=true;
  f.actions.toolsEnabled=()=>false;
  await f.ask(text);
  f.actions.toolsEnabled=()=>true;
  await f.ask('Kannst du eine Umfrage zu Essen erstellen?');
  await f.ask('Wähle für mich per Nickname Roulette einen neuen Namen');
  await f.ask('Ändere meinen Nicknamen bitte nicht');
  await f.ask('Wie funktioniert ein Nickname?');
  f.config.chatEnabled=false;
  await f.ask(text);
  f.config.chatEnabled=true;
  f.config.requestRole='operators';
  await f.ask(text);
  assert.equal(asks,0);
  assert.equal(f.cards.length,0);
});

test('invalid model output, invented names, settings races and stale cards cannot trigger actions',async t=>{
  const f=fixture(t,{nicknameEnabled:true,naturalRequests:true});
  const text='Verpass mir den Nicknamen Pixel';
  for (const result of ['not json', '{"action":"join"}','{"action":"nickname","name":"Admin"}',
    '{"action":"nickname","name":"Nebula"}','{"action":"nickname","name":"Pixel","target":"22"}']) {
    f.actions.ask=async()=>result;
    await f.ask(text);
    f.advance(31000);
  }
  f.actions.ask=async()=>{f.config.naturalRequests=false;return '{"action":"nickname","name":"Pixel"}';};
  await f.ask(text);
  assert.equal(f.cards.length,0);
  f.advance(31000);
  f.config.naturalRequests=true;
  f.actions.ask=async()=>'{"action":"nickname","name":"Pixel"}';
  await f.ask(text);
  f.config.nicknameEnabled=false;
  assert.match(await f.click('Confirm'),/expired/);
  assert.equal(f.members[1].nick,null);
});

test('private channel has explicit per-member access, denied everyone, and no forced moves', async t => {
  const f = fixture(t, { privateEnabled: true });
  await f.ask('Erstell uns einen privaten Gaming-Channel.', { source: 'voice' });
  assert.match(await f.click('Confirm'), /room created/);
  const { path, body } = f.calls[1];
  assert.equal(path, '/guilds/10/channels');
  assert.equal(body.type, ChannelType.GuildVoice);
  assert.equal(body.name, 'Gaming');
  assert.equal(body.permission_overwrites[0].deny, String(P.Connect | P.ViewChannel));
  assert.deepEqual(body.permission_overwrites.slice(1).map(o => o.id).sort(), ['20','21','22','23']);
  assert.equal(f.calls.length, 2);
});

test('shared room approval expires on a changed requester mic, filtered participant or new settings revision', async t => {
  const f = fixture(t, { privateEnabled: true });
  let policy = Object.freeze({ ...f.config });
  f.env.settings = () => policy;
  f.reload();
  for (const change of [
    () => { f.session.mics.set('21', {}); },
    () => { f.session.mics.get('22').filtered = true; },
    () => { policy = Object.freeze({ ...f.config }); },
  ]) {
    await f.ask('Create us a private gaming channel');
    change();
    assert.match(await f.click('Confirm'), /expired/);
    f.advance(31000);
  }
  assert.equal(f.cards.length, 3);
  assert.ok(!f.calls.some(c => c.path === '/guilds/10/channels'));
});

test('group moves require individual opt-in, current mic and requester approval', async t => {
  const f = fixture(t, { moveEnabled: true });
  await f.ask('Verschieb uns alle in den zweiten Channel.', { source: 'voice' });
  await f.click('Confirm');
  assert.match(await f.click('Opt in', '22'), /opted in/);
  await f.click('Opt in', '23');
  await f.click('Opt out', '23');
  assert.match(await f.click('Move volunteers', '23'), /only/);
  assert.match(await f.click('Move volunteers'), /Moved 1 of 1/);
  assert.deepEqual(f.calls.filter(c => c.body.channel_id).map(c => [c.path, c.body.channel_id]), [['/guilds/10/members/22', '33']]);
  f.advance(31000);
  await f.ask('Move us to A');
  await f.click('Confirm');
  await f.click('Opt in', '22');
  f.session.mics.set('22', {});
  assert.match(await f.click('Move volunteers'), /Moved 0 of 1/);
});

test('team lists contain each speaker once and offer only configured destinations', async t => {
  const f = fixture(t, { teamsEnabled: true, moveTeams: true });
  await f.ask('Mach zwei Teams!');
  await f.click('Confirm');
  const roster = f.cards.at(-1);
  assert.equal(roster.channel_id, '31');
  assert.match(roster.content, /Team 1 → <#32>/);
  assert.match(roster.content, /Team 2 → <#33>/);
  assert.deepEqual(roster.content.split('\n').slice(0,2).join('').match(/<@\d+>/g).slice(1).sort(), ['<@21>','<@22>','<@23>']);
  await f.click('Opt in', '22');
  await f.click('Move volunteers');
  const target = roster.content.split('\n').find(line => line.includes('<@22>')).match(/<#(\d+)>/)[1];
  assert.equal(f.calls.at(-1).body.channel_id, target);
});

test('a configured role requires recipient acceptance and fails closed on a permission change', async t => {
  const f = fixture(t, { roleEnabled: true });
  await f.ask('Gib Max die Minecraft-Rolle.');
  await f.click('Confirm');
  assert.match(await f.click('Accept role', '23'), /only/);
  f.roles[3].permissions = String(P.Administrator);
  assert.match(await f.click('Accept role', '22'), /unavailable/);
  assert.ok(!f.calls.some(c => c.path.includes('/roles/')));
  f.advance(31000);
  f.roles[3].permissions = '0';
  await f.guild.roles.fetch('13', { force: true });
  await f.ask('Give Max the Minecraft role');
  await f.click('Confirm');
  assert.match(await f.click('Accept role', '22'), /granted/);
  assert.equal(f.calls.at(-1).path, '/guilds/10/members/22/roles/13');
});

test('a configured cosmetic role with a later channel grant cannot be self-assigned', async t => {
  const f = fixture(t, { roleEnabled: true });
  await f.ask('Give me the Minecraft role');
  f.guild.channels.cache.get('33').permissionOverwrites.cache.set('13', { allow: { bitfield: P.ViewChannel } });
  assert.throws(() => validate(f.config, f.guild));
  assert.match(await f.click('Confirm'), /unavailable/);
  assert.ok(!f.calls.some(c => c.path.includes('/roles/')));
});

test('reminders survive handler restart, deliver by DM once and stop on revoked access', async t => {
  const f = fixture(t, { reminderEnabled: true });
  await f.ask('Erinnere mich in 5 Minuten ans Training.');
  assert.doesNotMatch(f.cards[0].content, /Training/);
  assert.match(await f.click('Confirm'), /saved/);
  const actions = f.reload();
  assert.equal(actions.rows('10')[0].detail, '1');
  f.advance(300000);
  await Promise.all([actions.tick(), actions.tick()]);
  assert.deepEqual(actions.rows('10'), []);
  const dms = () => f.calls.filter(c => c.path === '/channels/51/messages');
  assert.equal(dms()[0].body.content, '⏰ ans Training');
  await f.ask('Remind me in 1 minute to study');
  await f.click('Confirm');
  f.config.reminderEnabled = false;
  f.advance(61000);
  await actions.tick();
  assert.equal(dms().length, 1);
  assert.doesNotMatch(f.reports.join(' '), /Training|study/);
});

test('temporary nickname restores survive restart and respect later manual edits', async t => {
  const f = fixture(t, { nicknameEnabled: true, rouletteEnabled: true, rouletteNames: 'Pixel | Nebula | Kiwi | Mochi', nicknameMinutes: 1 });
  f.members[1].nick = 'Original';
  await f.ask('Discord-Nickname Pixel');
  assert.equal(f.members[1].nick, 'Original');
  assert.match(await f.click('Confirm'), /applied/);
  assert.equal(f.members[1].nick, 'Pixel');
  const actions = f.reload();
  f.config.enabled = false;
  f.advance(61000);
  await actions.tick();
  assert.equal(f.members[1].nick, 'Original');
  f.config.enabled = true;
  await f.ask('Spitznamen-Roulette');
  await f.click('Confirm');
  assert.match(f.members[1].nick, /^(Pixel|Nebula|Kiwi|Mochi)$/);
  f.members[1].nick = 'Changed by me';
  f.advance(61000);
  await actions.tick();
  assert.equal(f.members[1].nick, 'Changed by me');
  assert.deepEqual(actions.rows('10'), []);
});

test('explicit natural voice proposals avoid remote inference without bypassing review',async t=>{
  const f=fixture(t,{pollEnabled:true,naturalRequests:true});
  let asks=0;
  f.actions.ask=async()=>{asks++;throw Error('offline')};
  await f.ask('Make a poll with these choices: Tea, Coffee, Water.');
  assert.equal(asks,0);
  assert.match(f.cards.at(-1).content,/Tea · Coffee · Water/);
  assert.equal(f.calls.some(c=>c.body?.poll),false);
  await f.click('Confirm');
  assert.equal(f.calls.filter(c=>c.body?.poll).length,1);
});

test('direct proposals handle named choices and reject quotes, multiple actions and hypothetical speech',async()=>{
  const {proposeAction,possibleTools}=await import('../src/integration-action-tools.js');
  const policy={naturalRequests:true};
  for(const name of ['nickname','private','teams','reminder','poll','roulette','move'])policy[name+'Enabled']=true;
  let asks=0;
  const ask=async()=>{asks++;return '{"action":"none"}'};
  for(const [text,kind] of [
    ['Please split the current call into two teams.','teams'],
    ['Teile diesen Anruf in zwei Teams ein.','teams'],
    ['Bitte ändere meinen Spitznamen zu Berg.','nickname'],
    ['Please change my nickname to Maple.','nickname'],
    ['Make a poll with these choices: Tea, Coffee, Water.','poll'],
    ['Erstelle eine Umfrage mit folgenden Optionen: Rot, Grün, Blau.','poll'],
    ['Remind me in 15 minutes to check the oven.','reminder'],
    ['Pick a random nickname for me from Sky, Ocean and Leaf.','roulette'],
    ['Please create a private voice room called Orchard for our group.','private'],
    ['Offer everyone a move to the Lounge voice channel.','move'],
    ['Make a poll and also set my nickname to Mango.',undefined],
    ['If I asked you to make two teams, what would happen?',undefined],
    ['Alex said “change my nickname to River”.',undefined],
    ['Do not change my nickname.',undefined],
  ]){
    const allowed=possibleTools(text,policy,'voice');
    const result=await proposeAction({text,allowed,ask,hosted:true,now:0});
    assert.equal(result?.kind,kind,text);
    if(kind==='reminder')assert.equal(result.due,900000);
    if(kind==='private')assert.equal(result.group,true);
  }
  assert.equal(asks,0);
  assert.equal(parseAction('Make a poll and also set my nickname to Mango.',0),undefined);
  await proposeAction({text:'Please change my nickname to Maple.',allowed:['nickname'],ask,context:true,now:0});
  assert.equal(asks,1,'ambient tools still require their separate assessment');
});
