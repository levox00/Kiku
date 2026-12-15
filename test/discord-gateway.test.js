import test from 'node:test';
import assert from 'node:assert/strict';
import {EventEmitter,once} from 'node:events';
import {PassThrough} from 'node:stream';
import {Client,Events,GatewayIntentBits} from 'discord.js';
import {IntegrationSocial} from '../src/integration-social.js';
import {discordGatewayOptions} from '../setup/discord-gateway.mjs';

test('local mode skips the gateway and Discord always requires Rust',()=>{
  assert.deepEqual(discordGatewayOptions({localOnly:true,available:()=>assert.fail()}),{});
  const options=discordGatewayOptions({available:()=>false});
  assert.throws(()=>options.ws.buildStrategy({}),/Missing Kiku Rust gateway/);
});

function fixture(t,extraIntents=[]){
  const child=Object.assign(new EventEmitter(),{stdin:new PassThrough(),stdout:new PassThrough()});
  const sent=[];
  child.stdin.on('data',data=>sent.push(JSON.parse(data)));
  child.stdin.on('end',()=>child.emit('close',0));
  const started=Promise.withResolvers();
  let failures=0;
  const launch=(file,args,opts)=>{
    assert.match(file,/kiku-bot(?:\.exe)?$/);
    assert.deepEqual(args,['--studio-gateway-v1']);
    assert.equal(opts.env.DISCORD_TOKEN,undefined);
    assert.equal(opts.env.KIKU_9ROUTER_API_KEY,undefined);
    started.resolve();
    return child;
  };
  const client=new Client({intents:[GatewayIntentBits.Guilds,GatewayIntentBits.GuildVoiceStates,...extraIntents],
    ...discordGatewayOptions({available:()=>true,launch,onFailure:()=>failures++})});
  client.rest.get=async route=>{
    assert.equal(route,'/gateway/bot');
    return {url:'wss://example.invalid',shards:1,session_start_limit:{total:100,remaining:100,max_concurrency:1,reset_after:60000}};
  };
  t.after(()=>client.destroy());
  const write=frame=>child.stdout.write(JSON.stringify(frame)+'\n');
  const login=client.login('fixture.only.token');
  return {client,child,sent,started:started.promise,write,login,get failures(){return failures;}};
}

test('real discord.js client receives READY, raw events, heartbeats, voice commands and reconnects', {timeout:5000}, async t=>{
  const f=fixture(t);
  const {client,write,sent}=f;
  await f.started;
  assert.equal(sent.length,0);
  write({protocol:1});
  assert.deepEqual(sent.shift(),{token:'fixture.only.token',intents:129,shardCount:1,shardId:0,largeThreshold:50});
  const id='123456789012345678';
  const online=once(client,Events.ClientReady);
  write({hello:true});
  write({packet:{op:0,t:'READY',s:1,d:{user:{id,bot:true,username:'Kiku',discriminator:'0',avatar:null},guilds:[],
    application:{id,flags:0},session_id:'fixture',resume_gateway_url:'wss://example.invalid'}}});
  await Promise.all([f.login,online]);
  assert.equal(client.user.id,id);
  const shard=client.ws.shards.get(0);
  write({latency:35});
  assert.equal(shard.ping,35);
  const raw=once(client,Events.Raw);
  write({packet:{op:0,t:'VOICE_SERVER_UPDATE',s:2,d:{guild_id:id,endpoint:null,token:'fake'}}});
  assert.equal((await raw)[0].t,'VOICE_SERVER_UPDATE');
  assert.equal(shard.sessionInfo.sequence,2);
  for(const channel_id of ['234567890123456789',null]){
    const voice={op:4,d:{guild_id:id,channel_id,self_mute:false,self_deaf:false}};
    shard.send(voice);
    assert.deepEqual(sent.at(-1),voice);
  }
  write({closed:1001});
  write({hello:true});
  write({packet:{op:0,t:'RESUMED',s:3,d:{}}});
  assert.equal(shard.sessionInfo.sequence,3);
  await client.destroy();
  assert.equal(f.failures,0);
  assert.ok(f.child.stdin.writableEnded);
});

test('bad handshake aborts before sending credentials', {timeout:5000}, async t=>{
  const f=fixture(t);
  await f.started;
  f.write({protocol:0});
  await assert.rejects(f.login,/gateway stopped/);
  assert.equal(f.sent.length,0);
});

test('Discord fatal close is surfaced without starting a second connection', {timeout:5000}, async t=>{
  const f=fixture(t);
  await f.started;
  const disconnected=once(f.client,Events.ShardDisconnect);
  f.write({protocol:1});
  f.write({closed:4014});
  f.child.emit('close',1);
  assert.equal((await disconnected)[0].code,4014);
  await assert.rejects(f.login,/gateway stopped/);
  assert.equal(f.sent.length,1);
});

test('a crashed gateway after login triggers a single controlled shutdown', {timeout:5000}, async t=>{
  const f=fixture(t);
  await f.started;
  f.write({protocol:1});
  f.write({hello:true});
  const id='123456789012345678';
  f.write({packet:{op:0,t:'READY',s:1,d:{user:{id,bot:true,username:'Kiku',discriminator:'0',avatar:null},guilds:[],
    application:{id,flags:0},session_id:'fixture',resume_gateway_url:'wss://example.invalid'}}});
  await f.login;
  f.child.emit('close',1);
  f.child.stdin.emit('error',new Error('pipe closed'));
  assert.equal(f.failures,1);
});

test('Rust dispatch bridge keeps current voice members and Discord games synchronized without member intent', {timeout:5000}, async t=>{
  const f=fixture(t,[GatewayIntentBits.GuildPresences]);
  const {client,write,sent}=f;
  await f.started;
  write({protocol:1});
  assert.ok(sent.shift().intents & GatewayIntentBits.GuildPresences);
  const bot='123456789012345678', target='223456789012345678';
  const guildId='323456789012345678', channelId='423456789012345678';
  const user=id=>({id,bot:id===bot,username:id===bot?'Kiku':'Mira',discriminator:'0',avatar:null});
  const state=id=>({user_id:id,channel_id:channelId,session_id:'fixture'+id});
  const online=once(client,Events.ClientReady);
  let sequence=0;
  const dispatch=(type,data)=>write({packet:{op:0,t:type,s:++sequence,d:data}});
  write({hello:true});
  dispatch('READY',{user:user(bot),guilds:[],application:{id:bot,flags:0},session_id:'fixture',resume_gateway_url:'wss://example.invalid'});
  await Promise.all([f.login,online]);
  const joined=once(client,Events.GuildCreate);
  dispatch('GUILD_CREATE',{id:guildId,name:'Fixture',unavailable:false,
    members:[bot,target].map(id=>({user:user(id),roles:[]})),voice_states:[bot,target].map(state),
    channels:[{id:channelId,type:2,name:'Voice',permission_overwrites:[]}],presences:[]});
  const [guild]=await joined;
  assert.equal(guild.channels.cache.get(channelId).members.size,2);
  const social=Object.assign(Object.create(IntegrationSocial.prototype),{
    client,session:()=>({guildId,channelId,connection:{state:{status:'ready'}}}),now:Date.now,
    settings:()=>({enabled:true,presence:true}),data:{get:()=>({presence:true,shareGame:true})},
  });
  const update=async(activities,status='online')=>{
    const changed=once(client,Events.PresenceUpdate);
    dispatch('PRESENCE_UPDATE',{guild_id:guildId,user:{id:target},status,activities,client_status:{}});
    await changed;
    return social.callGame(target);
  };
  const game={type:0,name:'Minecraft',created_at:Date.now()};
  assert.equal(await update([game]),'Minecraft');
  assert.equal(await update([{...game,name:'Portal 2'}]),'Portal 2');
  assert.equal(await update([]),undefined);
  assert.equal(await update([game],'offline'),undefined);
  assert.equal(await update([game]),'Minecraft');
  const moved=once(client,Events.VoiceStateUpdate);
  dispatch('VOICE_STATE_UPDATE',{guild_id:guildId,...state(target),channel_id:null});
  await moved;
  assert.equal(guild.channels.cache.get(channelId).members.size,1);
  assert.equal(social.callGame(target),undefined);
});
