import {test} from 'node:test';
import assert from 'node:assert/strict';
import {EventEmitter} from 'node:events';
import {mkdtemp,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {PassThrough} from 'node:stream';
import {Store} from '../src/store.js';
import {LiveCalls} from '../src/live.js';
import {brainBridgeHandlers} from '../setup/brain-bridge.mjs';
import {createServiceBrainEventStream} from '../setup/brain-service-stream.mjs';

const server='100000000000000001', other='100000000000000002', channelId='200000000000000001';
const owner='300000000000000001', guest='300000000000000002', late='300000000000000003', bot='300000000000000004';
const scope=id=>server+':'+id;
const request=(path,auth=true)=>({url:new URL(path,'http://localhost'),auth});

async function fixture(t){
  const dir=await mkdtemp(join(tmpdir(),'kiku-profiles-'));
  const store=new Store(dir);
  store.db.exec('CREATE TABLE people(scope TEXT,user_id TEXT,allowed INTEGER,PRIMARY KEY(scope,user_id))');
  const client=new EventEmitter(), members=new Map(), channel={id:channelId,guildId:server,members};
  const guild={id:server,channels:{cache:new Map([[channelId,channel]])},members:{cache:members}};
  client.user={id:bot};
  client.guilds={cache:new Map([[server,guild]])};
  function add(id,displayName='Guest'){
    const member={id,guild,displayName,user:{id,bot:id===bot},voice:{channelId,serverMute:false}};
    members.set(id,member);
    return member;
  }
  add(owner,'Owner');add(guest);add(bot,'Kiku');
  const joinAs=id=>({user:members.get(id).user,member:members.get(id),guild,guildId:server});
  const conn=new EventEmitter(),player=new EventEmitter(),consents=[],changes=[];
  conn.receiver={subscribe:()=>new PassThrough({objectMode:true})};
  conn.subscribe=()=>true;
  player.play=()=>{};
  const voice={
    joinVoiceChannel:()=>conn,entersState:async()=>{},EndBehaviorType:{Manual:0},
    VoiceConnectionStatus:{Ready:'ready',Disconnected:'disconnected',Destroyed:'destroyed'},
    createAudioPlayer:()=>player,createAudioResource:()=>({}),AudioPlayerStatus:{Idle:'idle'},StreamType:{Opus:0},
  };
  class Opus{static Application={VOIP:0};setBitrate(){}delete(){}decode(bytes){return bytes;}}
  const listen={all:true,ids:new Set()};
  const live=new LiveCalls({
    client,voice,OpusScript:Opus,channelFor:()=>channel,studio:{store,sessionInputs:async()=>({})},
    cascade:{enabled:true},canListen:id=>listen.all||listen.ids.has(id),log:()=>{},
    onConsent:({userId})=>consents.push(userId),onProfilesChanged:id=>changes.push(id),
  });
  t.after(async()=>{await live.shutdown();store.close();await rm(dir,{recursive:true,force:true,maxRetries:5});});
  return {store,joinAs,add,live,listen,client,guild,consents,changes,
    start:()=>live.start(joinAs(owner),{group:true}),people:id=>store.list(scope(id),'person')};
}

test('Studio everyone mode taps present and arriving humans separately, respects leave and filters',async t=>{
  const f=await fixture(t);
  const seen=[];
  f.live.listenEveryone=()=>f.listen.all;
  const s=await f.start();
  f.live.asr={enabled:true,tap:(id,bytes)=>seen.push([id,bytes[0]])};
  assert.deepEqual([...s.mics.keys()],[owner,guest]);
  const m=f.add(late);
  const update=old=>f.client.emit('voiceStateUpdate',old,{guild:f.guild,id:late,channelId,serverMute:m.voice.serverMute});
  update({channelId:null});
  f.live.syncProfiles();
  assert.deepEqual([...s.mics.keys()],[owner,guest,late]);
  for(const [id,value] of [[owner,1],[guest,2],[late,3]])
    s.mics.get(id).subscription.emit('data',Buffer.alloc(3840,value));
  assert.deepEqual(seen,[[owner,1],[guest,2],[late,3]]);
  assert.equal(f.store.prefs(scope(guest)).autoMemory,false);
  assert.equal(f.people(guest).length,1);
  await f.live.leave(f.joinAs(guest));
  f.live.syncProfiles();
  assert.ok(!s.mics.has(guest));
  m.voice.serverMute=true;update({channelId});
  assert.ok(!s.mics.has(late));
  m.voice.serverMute=false;update({channelId,serverMute:true});
  assert.ok(s.mics.has(late));
  f.listen.all=false;
  f.live.syncProfiles();
  assert.deepEqual([...s.mics.keys()],[owner]);
  f.listen.all=true;
  f.live.syncProfiles();
  assert.deepEqual([...s.mics.keys()],[owner,late]);
  await f.live.join(f.joinAs(guest),async()=>{});
  assert.ok(s.mics.has(guest));
});

test('first guest upgrades solo Cascade safely and only multi-speaker ASR subscribes guests',async t=>{
  const f=await fixture(t);
  f.live.listenEveryone=()=>true;
  f.guild.members.cache.delete(guest);
  const events=[];
  f.live.cascade={enabled:true,audienceChanged:()=>events.push('reset'),beginSession:v=>events.push(v.group)};
  const s=await f.live.start(f.joinAs(owner));
  f.add(guest);
  f.client.emit('voiceStateUpdate',{channelId:null},{guild:f.guild,id:guest,channelId});
  assert.deepEqual(events,[false,'reset',true]);
  assert.ok(s.group && s.mics.has(guest));
  f.live.asr={enabled:true,backend:'nemotron-stream'};
  f.live.syncProfiles();
  assert.deepEqual([...s.mics.keys()],[owner]);
});

test('group startup initializes an empty personal profile per allowed human without subscribing guests',async t=>{
  const f=await fixture(t);
  const s=await f.start();
  assert.deepEqual([...s.mics.keys()],[owner]);
  assert.deepEqual(f.consents,[owner]);
  assert.deepEqual(f.people(bot),[]);
  assert.equal(f.people(owner).length,1);
  const [profile]=f.people(guest);
  assert.equal(profile.name,'Guest');
  assert.equal(profile.userId,guest);
  assert.equal(profile.transcript,'');
  assert.equal(f.store.prefs(scope(guest)).autoMemory,false);
  assert.deepEqual(f.store.list(scope(guest),'memory'),[]);
  assert.equal(f.store.db.prepare('SELECT count(*) n FROM people').get().n,0);
  f.live.syncProfiles();
  assert.deepEqual(f.people(guest),[profile]);
  assert.deepEqual(f.changes,[server,server]);
});

test('listen changes and late voice states respect the active server, channel, account and allow-list',async t=>{
  const f=await fixture(t);
  f.listen.all=false;
  f.listen.ids.add(owner);
  const s=await f.start();
  assert.deepEqual(f.people(guest),[]);
  f.listen.ids.add(guest);
  f.live.syncProfiles();
  assert.equal(f.people(guest).length,1);
  f.listen.ids.delete(guest);
  assert.deepEqual(f.live.callProfiles(scope(owner)).map(p=>p.userId),[owner]);
  const m=f.add(late);
  const arrive=(guild=f.guild)=>f.client.emit('voiceStateUpdate',{channelId:null},{guild,id:late,channelId});
  arrive();
  assert.deepEqual(f.people(late),[]);
  f.listen.all=true;
  arrive({id:other});
  assert.deepEqual(f.people(late),[]);
  for(const key of ['bot','system']){
    m.user[key]=true;arrive();assert.deepEqual(f.people(late),[]);m.user[key]=false;
  }
  m.user.id=guest;arrive();assert.deepEqual(f.people(late),[]);m.user.id=late;
  m.voice.channelId=null;arrive();assert.deepEqual(f.people(late),[]);m.voice.channelId=channelId;
  m.voice.serverMute=true;arrive();assert.deepEqual(f.people(late),[]);m.voice.serverMute=false;
  m.guild={id:other};arrive();assert.deepEqual(f.people(late),[]);m.guild=f.guild;
  arrive();
  assert.equal(f.people(late).length,1);
  assert.deepEqual([...s.mics.keys()],[owner]);
  assert.deepEqual(f.consents,[owner]);
});

test('leave and revoked consent survive a filter refresh, explicit rejoin creates no duplicate',async t=>{
  const f=await fixture(t);
  const revoked=f.add(late);
  f.store.db.prepare('INSERT INTO people VALUES (?,?,0)').run(scope(revoked.id),revoked.id);
  const s=await f.start();
  assert.deepEqual(f.people(late),[]);
  await f.live.join(f.joinAs(guest),async()=>{});
  assert.deepEqual(f.consents,[owner,guest]);
  await f.live.leave(f.joinAs(guest));
  f.live.syncProfiles();
  assert.deepEqual(f.live.callProfiles(scope(owner)).map(p=>p.userId),[owner]);
  assert.deepEqual([...s.mics.keys()],[owner]);
  await f.live.join(f.joinAs(guest),async()=>{});
  assert.equal(f.people(guest).length,1);
  assert.ok(f.live.callProfiles(scope(owner)).some(p=>p.userId===guest));
  await f.live.join(f.joinAs(late),async()=>{});
  assert.deepEqual(f.people(late),[]);
  assert.deepEqual(f.consents,[owner,guest,guest]);
});

test('a passive guest can opt out before being added, an excluded microphone receives no grant',async t=>{
  const f=await fixture(t);
  f.listen.all=false;
  await f.start();
  assert.deepEqual(f.consents,[]);
  assert.deepEqual(f.people(owner),[]);
  await f.live.leave(f.joinAs(guest));
  f.listen.all=true;
  f.live.syncProfiles();
  assert.deepEqual(f.people(guest),[]);
  assert.deepEqual(f.consents,[owner]);
  assert.equal(f.people(owner).length,1);
});

test('a microphone resumed by the listen filter rechecks consent without reattaching it',async t=>{
  const f=await fixture(t),grants=[];
  f.live.onConsent=info=>grants.push(info);
  const s=await f.start(),mic=s.mics.get(owner);
  f.listen.all=false;
  f.live.syncProfiles();
  assert.equal(grants.length,1);
  f.listen.ids.add(owner);
  f.live.syncProfiles();
  f.live.syncProfiles();
  assert.equal(grants.length,2);
  assert.equal(grants[1].resumed,true);
  assert.equal(grants[1].userId,owner);
  assert.equal(s.mics.get(owner),mic);
  assert.equal(f.people(owner).length,1);
});

test('desktop profiles are name-only, never cross servers or become service people or event cursors',async t=>{
  const f=await fixture(t);
  await f.start();
  f.store.notePerson(scope(guest),{userId:guest,name:'Guest',transcript:'private detail'});
  f.store.notePerson(other+':'+guest,{userId:guest,name:'Elsewhere'});
  f.store.notePerson(scope(owner),{userId:late,name:'Mismatched'});
  const person={id:'person:'+owner,kind:'person',user_id:owner,label:'Original'};
  const client={
    snapshot:async()=>({nodes:[person],edges:[],revision:33}),
    person:async()=>assert.fail('profile must not request service details'),
  };
  const handlers=brainBridgeHandlers({client,defaultScope:()=>scope(owner),profilesFor:s=>f.live.callProfiles(s)});
  const snapshot=handlers['/api/brain/snapshot'],path='/api/brain/snapshot';
  const view=await snapshot(request(path+'?limit=4000'));
  assert.equal(view.revision,33);
  assert.deepEqual(view.nodes,[person,{id:'profile:'+guest,kind:'person',label:'Guest',subtype:'profile'}]);
  assert.deepEqual(view.edges,[]);
  for(const query of ['?scope='+scope(owner),'?scope='+other+':'+owner,'?users='+owner,'?user='+owner]){
    assert.deepEqual((await snapshot(request(path+query))).nodes,[person]);
  }
  assert.deepEqual((await snapshot(request(path,false))).nodes,[person]);
  assert.deepEqual((await handlers['/api/brain/service/snapshot'](request(path))).nodes,[person]);
  const details=handlers['/api/brain/node/*'],node='/api/brain/node/profile:';
  assert.deepEqual(await details(request(node+guest)),{ok:true,person:{display_name:'Guest'},memories:[]});
  await assert.rejects(details(request(node+late)),/unavailable/);
  await assert.rejects(details(request(node+guest+'?scope='+scope(owner))),/unavailable/);
  f.store.db.prepare('INSERT INTO people VALUES (?,?,0)').run(scope(guest),guest);
  assert.deepEqual((await snapshot(request(path))).nodes,[person]);
  await assert.rejects(details(request(node+guest)),/unavailable/);
});

test('profile refresh reconnects only the matching desktop stream and never injects a Rust event',async t=>{
  const cursors=[];
  const stream=createServiceBrainEventStream({defaultScope:()=>scope(owner),
    client:{events:async args=>{cursors.push(args.after);return {events:[]};}}});
  t.after(()=>stream.close());
  function connect(extra=''){
    const res=new EventEmitter();
    res.text='';res.writeHead=(_,headers)=>{res.connection=headers.Connection;};
    res.write=text=>{res.text+=text;return true;};res.end=()=>{res.ended=true;};
    stream.handle({...request('/api/brain/events/stream?since=33'+extra),req:{headers:{}},res});
    return res;
  }
  const overview=connect(),scoped=connect('&scope='+scope(owner)),filtered=connect('&users='+owner);
  assert.equal(overview.connection,'close');
  assert.equal(scoped.connection,'keep-alive');
  stream.refreshProfiles(other);
  assert.equal(stream.subscribers,3);
  stream.refreshProfiles(server);
  assert.equal(stream.subscribers,2);
  assert.equal(overview.ended,true);
  assert.equal(overview.text,': connected\n\n');
  assert.ok(!scoped.ended&&!filtered.ended);
  connect();
  assert.deepEqual(cursors,[33,33,33,33]);
});
