import {test} from 'node:test';
import assert from 'node:assert/strict';
import {EventEmitter} from 'node:events';
import {mkdtemp,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {PassThrough} from 'node:stream';
import {Store,callMemoryOn} from '../src/store.js';
import {callMemory} from '../src/call-memory.js';
import {LiveCalls} from '../src/live.js';
import {AsrHub} from '../src/asr.js';
import {Opus, WasmOpus} from '../src/opus.js';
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

for (const OpusScript of [Opus,WasmOpus]) test(OpusScript.name+' inputs stay isolated through the ASR pipes and late finals cannot cross a rejoin',async t=>{
  const f=await fixture(t);
  f.live.OpusScript=OpusScript;
  f.live.listenEveryone=()=>true;
  const s=await f.start();
  const finals=[];
  f.live.cascade.onTranscript=seg=>finals.push([seg.userId,seg.text]);
  const spawnImpl=()=>{
    const worker=new EventEmitter();
    worker.stdin=new PassThrough();
    worker.stdout=new PassThrough();
    worker.stderr=new PassThrough();
    worker.audio=[];
    worker.stdin.on('data',data=>worker.audio.push(Buffer.from(data)));
    worker.kill=()=>worker.emit('exit',0);
    return worker;
  };
  const hub=f.live.asr=new AsrHub({exe:'speech.exe',enabled:()=>true,spawnImpl,store:f.store,scopeFor:scope,
    onFinal:seg=>f.live.onTranscript(seg),log:()=>{}});
  const streams=[owner,guest].map((id,i)=>({
    id,hz:i?900:400,input:s.mics.get(id).subscription,encoder:new OpusScript(48000,2,OpusScript.Application.VOIP)
  }));
  t.after(()=>{hub.close();for(const x of streams)x.encoder.delete();});
  for(let frame=0;frame<16;frame++) for(const {input,hz,encoder} of streams){
    const stereo=Buffer.alloc(3840);
    for(let i=0;i<960;i++){
      const sample=Math.round(11000*Math.sin(2*Math.PI*hz*(frame*960+i)/48000));
      stereo.writeInt16LE(sample,i*4);
      stereo.writeInt16LE(sample,i*4+2);
    }
    input.emit('data',encoder.encode(stereo,960));
  }
  const a=hub.speakers.get(owner),b=hub.speakers.get(guest);
  assert.notEqual(a.streamId,b.streamId);
  assert.notEqual(a.child,b.child);
  assert.notEqual(a.timeline,b.timeline);
  const energy=(pcm,hz)=>{
    let x=0,y=0;
    for(let i=0;i<pcm.length/2;i++){
      const phase=2*Math.PI*i*hz/24000,sample=pcm.readInt16LE(i*2);
      x+=sample*Math.cos(phase);y+=sample*Math.sin(phase);
    }
    return Math.hypot(x,y);
  };
  for(const {id,hz} of streams){
    const pcm=Buffer.concat(hub.speakers.get(id).child.audio);
    assert.equal(pcm.length,16*960);
    assert.ok(energy(pcm,hz)>20*energy(pcm,hz===400?900:400));
  }
  const emit=(sp,text)=>sp.child.stdout.write(JSON.stringify({type:'transcription',text,final:true})+'\n');
  emit(b,'Blue');emit(a,'Green');
  await new Promise(resolve=>setImmediate(resolve));
  assert.deepEqual(finals,[[guest,'Blue'],[owner,'Green']]);
  const old=b.child;
  f.live.detachMic(s,guest);
  f.live.attachMic(s,guest);
  s.mics.get(guest).subscription.emit('data',streams[1].encoder.encode(Buffer.alloc(3840),960));
  assert.notEqual(hub.speakers.get(guest).streamId,b.streamId);
  old.stdout.write(JSON.stringify({type:'transcription',text:'Stale',final:true})+'\n');
  f.live.onTranscript({userId:guest,streamId:b.streamId,text:'Late'});
  emit(hub.speakers.get(guest),'New');
  await new Promise(resolve=>setImmediate(resolve));
  assert.deepEqual(finals.slice(2),[[guest,'New']]);
});

test('queue counts show only the authenticated desktop scope and distinguish stalled work',async()=>{
  const selected=scope(owner);
  const h=brainBridgeHandlers({defaultScope:()=>selected,client:{
    pending:async()=>({pending:[{scope:selected,session:'here',rows:3},{scope:scope(guest),session:'elsewhere',rows:5}]}),
    status:async()=>({sessions:[{scope:selected,session:'here',quarantined:true}]})
  }});
  const route=h['/api/brain/queue'];
  const path='/api/brain/queue';
  assert.deepEqual(await route(request(path)),{ok:true,waiting:3,blocked:true});
  await assert.rejects(route(request(path,false)));
  await assert.rejects(route(request(path+'?scope='+selected)));
});

test('automatic Brain covers a new caller, legacy guest and late arrival without enrolling the roster',async t=>{
  const f=await fixture(t);
  const old=scope(guest);
  // A v0.44 guest accrued session time without opening Settings.
  f.store.db.prepare('INSERT INTO prefs VALUES (?,?)').run(old,JSON.stringify({
    mode:'manual',autoMemory:false,confirmMemory:true,stable:{},adaptive:{},lastVoiceAt:123,
  }));
  const grants=[],saved=[];
  const memory=callMemory({current:()=>f.live,store:f.store,client:{
    grant:async x=>{
      f.store.db.prepare('INSERT OR REPLACE INTO people VALUES (?,?,1)').run(x.scope,x.userId);
      grants.push(x.scope);
    },
    ingestCallSegment:async x=>saved.push(x.scope),
  }});
  f.live.asr={enabled:true};
  f.live.onConsent=memory.onConsent;
  f.live.listenEveryone=()=>true;
  const session=await f.start();
  f.add(late);
  f.live.syncProfiles();
  const send=id=>memory.ingest({scope:scope(id),speaker:id,session:'discord:demo',text:'I speak French.',atMs:1000});
  for(const id of [owner,guest,late,bot])await send(id);
  assert.deepEqual(grants,[scope(owner),old,scope(late)]);
  assert.deepEqual(saved,grants);
  assert.equal(f.store.prefs(old).autoMemory,false); // no new text capture
  assert.ok(callMemoryOn(f.store.prefs(old)));
  f.store.setPrefs(old,{autoMemory:false});
  await memory.changed({domain:'autoMemory',scope:old,guildId:server,userId:guest});
  f.live.detachMic(session,guest);
  f.live.syncProfiles();
  await send(guest);
  await send(owner);
  assert.deepEqual(saved,[...grants,scope(owner)]);
  assert.equal(grants.length,3);
  assert.equal(callMemoryOn(f.store.prefs(old)),false);
  assert.equal(callMemoryOn(f.store.prefs(other+':'+guest)),true);
});

test('call memory preserves older configured profiles, revocations and explicit choices',async t=>{
  const f=await fixture(t);
  const put=f.store.db.prepare('INSERT INTO prefs VALUES (?,?)');
  put.run(scope(owner),JSON.stringify({autoMemory:false,initialized:true,lastVoiceAt:1,mode:'manual'}));
  put.run(scope(guest),JSON.stringify({autoMemory:false,lastVoiceAt:1,mode:'manual'}));
  f.store.db.prepare('INSERT INTO people VALUES (?,?,0)').run(scope(guest),guest);
  for(const id of [owner,guest])assert.equal(callMemoryOn(f.store.prefs(scope(id))),false);
  const profile=scope(late);
  f.store.bootstrap(profile);
  assert.equal(callMemoryOn(f.store.prefs(profile)),true);
  f.store.setPrefs(profile,{autoMemory:false});
  f.store.recordSession(profile,40);
  assert.equal(callMemoryOn(f.store.prefs(profile)),false);
  assert.equal(callMemoryOn(f.store.prefs('@bot')),false);
  assert.equal(callMemoryOn(f.store.prefs('00000000000000000:00000000000000001')),false);
});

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
