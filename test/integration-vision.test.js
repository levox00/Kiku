import {test} from 'node:test';
import assert from 'node:assert/strict';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {mkdir, mkdtemp, rm, utimes, writeFile} from 'node:fs/promises';
import {ChannelType} from 'discord.js';
import {IntegrationVision, visionSection, validateVision} from '../src/integration-vision.js';

const guildId = '10000000000000001';
const channelId = '10000000000000002';
const userId = '10000000000000003';
const botId = '10000000000000004';
const attachmentId = '10000000000000005';
const cdn = 'https://cdn.discordapp.com/attachments/' + channelId + '/' + attachmentId + '/sample.png?ex=example&hm=example';
const visionUrl = 'http://127.0.0.1:8089/v1/chat/completions';
const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=', 'base64');
const jpeg = Buffer.from('ffd8ffe000104a46494600010100000100010000ffd9','hex');
const webp = Buffer.from('52494646080000005745425056503820','hex');
const result = content => Response.json({choices:[{message:{content}}]});

function fixture(options = {}) {
  const guild = {available:true, id:guildId, channels:{cache:new Map()}, voiceStates:{cache:new Map()}};
  const channel = {guild, id:channelId, type:ChannelType.GuildVoice, name:'Studio', permissionsFor:() => ({has:() => true})};
  guild.channels.cache.set(channelId, channel);
  for (const id of [userId,botId]) guild.voiceStates.cache.set(id, {id,channelId});
  const client = {user:{id:botId}, guilds:{cache:new Map([[guildId,guild]])}};
  const session = {guildId, channelId, pipeline:'cascade', mics:new Map([[userId,{}]]), connection:{state:{status:'ready'}}};
  const config = {enabled:true, snapshotEnabled:true, snapshotChannel:channelId, snapshotPrompt:'Keep it short.',
    language:'en', snapshotCooldown:30, localFrameEnabled:false};
  const replies = [], spoken = [], requests = [], reports = [];
  const operators = new Set([userId]);
  const file = {id:attachmentId, url:cdn, contentType:'image/png', size:png.length};
  const member = {guild,id:userId,user:{id:userId,bot:false}};
  const ctx = {guild, channel, member, userId, source:'chat', text:'Schau mal!', eventId:'event', isCurrent:() => true,
    message:{channelId,author:member.user,attachments:new Map([[file.id,file]])}, reply:async line => replies.push(line)};
  const vision = new IntegrationVision({
    client, session:() => session, settings:() => config, operators, visionUrl, visionModel:'local-model',
    report:(...args) => reports.push(args), speak:async v => { spoken.push(v); return true; }, ...options,
    fetchImpl:async (url, opts) => {
      requests.push({url, opts});
      if (options.fetchImpl) return options.fetchImpl(url, opts);
      if (url === cdn) return new Response(png, {headers:{'content-type':file.contentType}});
      return result('A tiny picture.');
    },
  });
  return {vision, config, guild, channel, operators, session, ctx, file, requests, replies, reports, spoken};
}

test('Gaming image features default off and require an explicit channel', () => {
  const {guild, channel, config, vision} = fixture();
  const fields = visionSection({guild}).fields;
  assert.equal(fields.find(f => f.key === 'snapshotEnabled').default, false);
  assert.equal(fields.find(f => f.key === 'localFrameEnabled').default, false);
  assert.equal(fields.find(f => f.key === 'snapshotChannel').default, 'none');
  assert.throws(() => validateVision({...config,snapshotChannel:'none'}, guild), /channel/);
  channel.type = ChannelType.GuildText;
  assert.throws(() => validateVision({...config,localFrameEnabled:true}, guild), /voice channel/);
  assert.doesNotThrow(() => validateVision({...config,enabled:false,snapshotChannel:'none'}, guild));
  assert.ok(['Spielbild', 'Schau mal!', 'look at this', 'Meme?'].every(v => vision.matches(v)));
  assert.ok(!vision.matches('I saw a meme') && !vision.matches('schau mal https://example.com'));
});

test('only the single attached image reaches the chosen loopback model, with no CDN URL or identity', async () => {
  let time = 0;
  const f = fixture({now:() => time});
  assert.equal(await f.vision.handle(f.ctx), true);
  assert.deepEqual(f.requests.map(r => r.url), [cdn,visionUrl]);
  for (const {opts} of f.requests) {
    assert.equal(opts.redirect,'error');
    assert.equal(opts.credentials,'omit');
    assert.ok(opts.signal instanceof AbortSignal);
  }
  const body = JSON.parse(f.requests[1].opts.body);
  assert.equal(body.model, 'local-model');
  assert.match(body.messages[0].content,/Respond in German/);
  assert.equal(body.messages[1].content[1].image_url.url, 'data:image/png;base64,' + png.toString('base64'));
  assert.ok(![cdn, userId, channelId, f.ctx.text].some(v => f.requests[1].opts.body.includes(v)));
  assert.deepEqual(f.replies, ['A tiny picture.']);
  assert.equal(f.spoken.length, 0);
  assert.ok(!JSON.stringify(f.reports).includes('A tiny picture.'));
  await f.vision.handle(f.ctx);
  assert.equal(f.requests.length, 2);
  time += 30_000;
  await f.vision.handle(f.ctx);
  assert.equal(f.requests.length, 4);
});

test('JPEG and WebP uploads work and model mentions, links and Discord IDs are suppressed', async () => {
  for (const [mime, bytes] of [['image/jpeg',jpeg],['image/webp',webp]]) {
    const f = fixture({fetchImpl:async url => url === cdn
      ? new Response(bytes,{headers:{'content-type':mime}}) : result('@everyone https://example.com ' + userId)});
    Object.assign(f.file,{contentType:mime, size:bytes.length});
    await f.vision.handle(f.ctx);
    assert.equal(f.requests.length, 2);
    assert.equal(f.replies.length, 1);
    assert.doesNotMatch(f.replies[0], /@|https|\d{17}/);
  }
});

test('wrong source, disabled features, unavailable context and nonlocal endpoints never fetch', async () => {
  for (const mutate of [
    f => { f.config.enabled = false; }, f => { f.config.snapshotEnabled = false; },
    f => { f.config.snapshotChannel = 'other'; }, f => { f.ctx.isCurrent = () => false; },
    f => { f.ctx.member.user.bot = true; }, f => { f.ctx.source = 'voice'; },
    f => { f.ctx.text = 'mention my game'; }, f => { f.ctx.message.author = {id:botId}; },
    f => { f.ctx.message.attachments.clear(); }, f => { f.ctx.message.attachments.set('other', f.file); },
    f => { f.file.size = 4 * 1024 * 1024 + 1; }, f => { f.file.contentType = 'image/gif'; },
    f => { f.channel.permissionsFor = () => ({has:() => false}); },
  ]) {
    const f = fixture();
    mutate(f);
    await f.vision.handle(f.ctx);
    assert.equal(f.requests.length, 0);
  }
  for (const url of ['', 'https://example.com/v1/chat/completions', 'http://127.0.0.1:9000/private',
    'http://name:password@127.0.0.1/v1/chat/completions', 'http://localhost.example.com/v1/chat/completions']) {
    const f = fixture({visionUrl:url});
    await f.vision.handle(f.ctx);
    assert.equal(f.requests.length, 0);
  }
  const f = fixture({visionModel:''});
  await f.vision.handle(f.ctx);
  assert.equal(f.requests.length, 0);
});

test('attachments must be on the Discord CDN, from the exact source channel and upload', async () => {
  for (const url of [cdn.replace('https:', 'http:'),cdn.replace('cdn.', 'media.'),cdn.replace('.com/', '.com.example/'),
    cdn.replace(channelId, botId), cdn.replace(attachmentId,userId), cdn.replace('attachments','other'),
    cdn.replace('sample', 'folder%2fsample'),cdn.replace('cdn.', 'name@cdn.'),'file:///local.png']) {
    const f = fixture();
    f.file.url = url;
    await f.vision.handle(f.ctx);
    assert.equal(f.requests.length, 0);
  }
});

test('redirects, incorrect MIME, magic, oversized headers and excess streaming bytes never reach the model', async () => {
  const pngHeaders = {'content-type':'image/png'};
  for (const response of [
    Response.redirect('https://example.com/'),
    new Response(png,{headers:{'content-type':'image/gif'}}),
    new Response(Buffer.alloc(png.length),{headers:pngHeaders}),
    new Response(png,{headers:{...pngHeaders, 'content-length':'5000000'}}),
    new Response(new ReadableStream({start(controller) {
      controller.enqueue(png);
      controller.enqueue(Buffer.alloc(10));
      controller.close();
    }}), {headers:pngHeaders}),
  ]) {
    const f = fixture({fetchImpl:async () => response});
    await f.vision.handle(f.ctx);
    assert.equal(f.requests.length, 1);
    assert.equal(f.replies.length, 0);
    assert.ok(!JSON.stringify(f.reports).includes(cdn));
  }
});

test('in-flight requests stop on a settings change, channel loss or shutdown', async () => {
  for (const when of ['download','model','close']) {
    const f = fixture({fetchImpl:async url => {
      if (url === cdn) {
        if (when === 'download') f.vision.settings = () => ({...f.config,enabled:false});
        return new Response(png,{headers:{'content-type':'image/png'}});
      }
      if (when === 'model') f.ctx.isCurrent = () => false;
      if (when === 'close') f.vision.close();
      return result('Should never be delivered.');
    }});
    await f.vision.handle(f.ctx);
    assert.equal(f.requests.length, when === 'download' ? 1 : 2);
    assert.equal(f.replies.length, 0);
    if (when === 'close') assert.equal(f.requests[1].opts.signal.aborted, true);
  }
});

test('only the active operator can request their own fresh game frame by voice', async t => {
  const dataDir = await mkdtemp(join(tmpdir(),'kiku-game-frame-'));
  t.after(() => rm(dataDir, {recursive:true,force:true}));
  const dir = join(dataDir,'game-shares',guildId,userId);
  const file = join(dir,'frame.jpg');
  const now = Date.now();
  await mkdir(dir,{recursive:true});
  await writeFile(file,jpeg);
  const reset = async age => utimes(file, new Date(now-age), new Date(now-age));
  await reset(1_000);
  const voice = options => {
    const f = fixture({dataDir,now:() => now,...options});
    f.config.localFrameEnabled = true;
    Object.assign(f.ctx,{source:'voice', text:'Spielbild', message:undefined});
    return f;
  };
  const f = voice();
  await f.vision.handle(f.ctx);
  assert.deepEqual(f.requests.map(r => r.url),[visionUrl]);
  assert.ok(f.requests[0].opts.body.includes('data:image/jpeg;base64,'));
  assert.equal(f.spoken[0].text, 'A tiny picture.');
  assert.equal(f.replies.length,0);
  for (const mutate of [
    x => x.operators.clear(), x => x.session.mics.clear(), x => { x.session.closed = true; },
    x => { x.ctx.text = 'schau mal'; }, x => { x.ctx.source = 'chat'; },
    x => { x.config.localFrameEnabled = false; }, x => x.guild.voiceStates.cache.delete(botId),
    x => { x.session.channelId = 'different'; }, x => { x.session.connection.state.status = 'disconnected'; },
    x => { x.session.pipeline = 'semi-full-duplex'; }, x => { x.guild.voiceStates.cache.get(userId).mute = true; },
    x => {
      const otherId = '10000000000000006';
      x.operators.add(otherId);
      x.ctx.member.id = x.ctx.userId = otherId;
      x.session.mics.set(otherId, {});
      x.guild.voiceStates.cache.set(otherId,{id:otherId,channelId});
    },
  ]) {
    const other = voice();
    mutate(other);
    await other.vision.handle(other.ctx);
    assert.equal(other.requests.length,0);
  }
  for (const age of [16_000,-2_000]) {
    await reset(age);
    const old = voice();
    await old.vision.handle(old.ctx);
    assert.equal(old.requests.length,0);
  }
  await reset(1_000);
  const changed = voice({fetchImpl:async () => {
    changed.guild.voiceStates.cache.set('new',{id:'new',channelId});
    return result('Should never be spoken.');
  }});
  await changed.vision.handle(changed.ctx);
  assert.equal(changed.spoken.length,0);
});
