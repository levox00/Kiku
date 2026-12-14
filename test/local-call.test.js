import {test} from 'node:test';
import assert from 'node:assert/strict';
import {EventEmitter} from 'node:events';
import {PassThrough} from 'node:stream';
import {spawnSync} from 'node:child_process';
import {mkdtempSync, rmSync, mkdirSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {loadConfig} from '../setup/config.mjs';
import {LiveCalls} from '../src/live.js';
import {FRAME_BYTES} from '../src/live-audio.js';
import {startLocal, audioPipe, localIdentity, LOCAL_SERVER, LOCAL_SPEAKER} from '../src/local-call.js';
import {callMemory} from '../src/call-memory.js';

const temp=t=>{
  const dir=mkdtempSync(join(tmpdir(),'kiku-mic-'));
  t.after(()=>rmSync(dir,{recursive:true,force:true,maxRetries:4}));
  return dir;
};

test('local launch needs no .env and passes no Discord credentials',t=>{
  const root=temp(t);
  mkdirSync(join(root,'setup'));
  writeFileSync(join(root,'setup','studio-host.mjs'),'');
  assert.throws(()=>loadConfig(root),/Missing/);
  assert.equal(loadConfig(root,{local:true}).token,'');
  writeFileSync(join(root,'.env'),'DISCORD_TOKEN=fixture\nDISCORD_GUILD_ID=12345678901234567\nBOT_ENTRY=custom.js');
  const app=loadConfig(root,{local:true});
  assert.equal(app.token,'');
  assert.equal(app.guild,'');
  assert.equal(app.localBrainGuild,'12345678901234567');
  assert.deepEqual(app.operators,[]);
  assert.equal(app.entry,join(root,'setup','studio-host.mjs'));
});

for(const configuredGuild of ['', '12345678901234567'])
test('host needs no login and pins the saved microphone owner '+(configuredGuild?'with':'without')+' a guild',t=>{
  const dir=temp(t);
  const host=new URL('../setup/studio-host.mjs',import.meta.url);
  const source=`
    import assert from 'node:assert/strict';
    import {readFileSync} from 'node:fs';
    import {Client} from 'discord.js';
    import {Server} from 'node:http';
    import {once,EventEmitter} from 'node:events';
    import {PassThrough} from 'node:stream';
    import cp from 'node:child_process';
    import {syncBuiltinESMExports} from 'node:module';
    import {LiveCalls} from './src/live.js';
    import {BrainClient} from './src/brain-client.js';
    import {LOCAL_SERVER,LOCAL_SPEAKER} from './src/local-call.js';
    const owner='300000000000000001',other='300000000000000002';
    const scope=(process.env.KIKU_LOCAL_BRAIN_GUILD||LOCAL_SERVER)+':'+owner;
    const grants=[],segments=[],snapshots=[];
    BrainClient.prototype.grant=async args=>grants.push(args);
    BrainClient.prototype.ingestCallSegment=async args=>segments.push(args);
    BrainClient.prototype.snapshot=async args=>{snapshots.push(args);return {nodes:[],edges:[],revision:1};};
    process.chdir(process.env.HARU_DATA_DIR);
    // Keep the real host, lease, bridge and packet handlers. Replace hardware
    // and inference in this disposable process before the first request.
    const spawn=cp.spawn;
    let worker,live,captured=false;
    cp.spawn=(exe,args,options)=>{
      if(args?.[0]!=='--local-audio')return spawn(exe,args,options);
      worker=Object.assign(new EventEmitter(),{stdin:new PassThrough(),stdout:new PassThrough(),kill(){this.killed=true;}});
      worker.stdin.once('data',()=>setImmediate(()=>worker.stdout.write(Buffer.from([0]))));
      return worker;
    };
    syncBuiltinESMExports();
    const original=LiveCalls.prototype.status;
    LiveCalls.prototype.status=function(...args){live=this;return original.apply(this,args);};
    const listen=Server.prototype.listen;
    let server;
    Server.prototype.listen=function(port,address,cb){
      server=this;
      return listen.call(this,0,'127.0.0.1',cb);
    };
    Client.prototype.login=()=>process.exit(2);
    const realFetch=globalThis.fetch;
    let lookups=0;
    globalThis.fetch=async (url,opts)=>{
      if(String(url).startsWith('http://127.0.0.1:'))return realFetch(url,opts);
      assert.match(url,/^https:\\/\\/api\\.fish\\.audio\\/model[?]/);
      assert.equal(opts.headers.authorization,'Bearer fixture-token');
      assert.equal(opts.body,undefined);
      lookups++;
      return Response.json({items:[{_id:'one',title:'Demo'}]});
    };
    await import(${JSON.stringify(host.href)});
    if(!server.listening)await once(server,'listening');
    const base='http://127.0.0.1:'+server.address().port+'/api/';
    const headers={authorization:'Bearer '+readFileSync('control-token','utf8').trim(),'content-type':'application/json'};
    const get=async path=>(await fetch(base+path,{headers})).json();
    const status=await get('discord');
    assert.equal(status.localOnly,true);
    assert.equal(status.ready,true);
    assert.equal((await get('settings')).ok,true);
    assert.equal((await get('status')).call.inCall,false);
    assert.equal((await fetch(base+'call/local',{method:'POST'})).status,401);
    const bad=await fetch(base+'call/local',{method:'POST',headers,body:'{}'});
    assert.equal(bad.ok,true);
    const after=await get('status');
    assert.equal(after.call.inCall,false);
    assert.match(after.join.error,/microphone/);
    live.ensureCascadeModels=async()=>{};
    live.notifyBrain=()=>{};
    live.studio.store.bootstrap(scope);
    if(process.env.KIKU_LOCAL_BRAIN_GUILD)live.studio.store.setPrefs(scope,{autoMemory:true});
    live.studio.store.notePerson(scope,{userId:owner,name:'Jules'});
    live.asr.prewarmCohere=()=>{};
    live.asr.tap=(id,pcm,name)=>{captured={id,name};};
    const post=async(path,payload)=>(await fetch(base+path,{method:'POST',headers,body:JSON.stringify(payload)})).json();
    const catalogBody={action:'catalog',id:'api-fish'};
    assert.equal((await fetch(base+'tts',{method:'POST',body:JSON.stringify(catalogBody)})).status,401);
    const previous=(await get('tts')).model;
    const library=await post('tts',catalogBody);
    assert.deepEqual(library.catalog.voices,[{id:'one',name:'Demo',group:'Mine'}]);
    assert.ok(!JSON.stringify(library).includes('fixture-token'));
    assert.equal((await get('tts')).model,previous);
    assert.equal(lookups,2);
    const memory='brain/local-memory';
    assert.equal((await fetch(base+memory)).status,401);
    assert.equal((await fetch(base+memory,{method:'POST',body:'{}'})).status,401);
    assert.equal((await (await fetch(base+'settings')).json()).localMemory,undefined);
    const initial=(await get('settings')).localMemory;
    assert.equal(initial.available,true);
    assert.equal(initial.enabled,false);
    assert.equal(initial.userId,'');
    assert.equal((await post(memory,{userId:'',enabled:true})).localMemory.enabled,true);
    const linked=(await post('target-user',{userId:owner})).localMemory;
    assert.equal(linked.userId,owner);
    assert.equal((await post(memory,{userId:'',enabled:false})).ok,undefined);
    if(process.env.KIKU_LOCAL_BRAIN_GUILD){
      assert.equal(linked.available,false);
      assert.match(linked.reason,/callstatus/);
      assert.ok((await post(memory,{userId:owner,enabled:false})).error);
      assert.equal(live.studio.store.prefs(scope).autoMemory,true);
    }else{
      assert.equal(linked.enabled,false);
      assert.equal((await post(memory,{userId:owner,enabled:true})).localMemory.enabled,true);
    }
    const started=await post('call/local',{device:'default',pid:process.pid,userId:other,guildId:other});
    assert.ok(started.call.local && started.pending);
    for(let n=0;n<20&&!live.lease.current?.audioPipe;n++)await new Promise(r=>setTimeout(r,10));
    assert.equal((await get('status')).call.ready,true);
    assert.equal(live.lease.current.guildId,LOCAL_SERVER);
    assert.equal(live.lease.current.owner,owner);
    assert.deepEqual(grants,[{scope,userId:owner,name:'Jules'}]);
    assert.equal(live.canListen(other),false);
    assert.equal((await post('target-user',{userId:other})).localMemory.userId,owner);
    assert.equal(live.asr.scopeFor(owner),scope);
    assert.equal(live.cascade.scopeFor(other),'');
    live.cascade.ingest({userId:owner},'My cat is called Mochi.');
    live.cascade.ingest({userId:other},'Someone else.');
    await get('brain/snapshot');
    assert.equal(snapshots.at(-1).scope,scope);
    assert.deepEqual(snapshots.at(-1).users,[owner]);
    assert.equal(segments.length,1);
    assert.equal(segments[0].scope,scope);
    assert.equal(segments[0].speaker,owner);
    assert.ok(segments[0].session.startsWith('local:'));
    if(!process.env.KIKU_LOCAL_BRAIN_GUILD){
      assert.equal((await post(memory,{userId:owner,enabled:false})).localMemory.enabled,false);
      live.cascade.ingest({userId:owner},'This must not be stored.');
      await new Promise(resolve=>setImmediate(resolve));
      assert.equal(segments.length,1);
    }
    worker.stdout.write(Buffer.concat([Buffer.from([1]),Buffer.alloc(960,40)]));
    assert.deepEqual(captured,{id:owner,name:'Jules'});
    assert.ok((await get('status')).call.level>0);
    assert.equal((await (await fetch(base+'status')).json()).call.level,undefined);
    assert.equal((await post('call/local/end',{})).call.inCall,false);
    assert.equal((await post('target-user',{userId:''})).localMemory.enabled,true);
    await get('brain/snapshot');
    assert.equal(snapshots.at(-1).scope,LOCAL_SERVER+':'+LOCAL_SPEAKER);
    assert.ok(worker.killed);
    console.log('Local host verified');
    process.exit(0);
  `;
  const r=spawnSync(process.execPath,['--input-type=module','-e',source],{encoding:'utf8',timeout:30000,windowsHide:true,
    env:{PATH:process.env.PATH,SystemRoot:process.env.SystemRoot,TEMP:dir,TMP:dir,HOME:dir,
         KIKU_LOCAL_HOST:'1',KIKU_LOCAL_BRAIN_GUILD:configuredGuild,KIKU_FISH_API_KEY:'fixture-token',KIKU_STUDIO_SESSION:'a'.repeat(32),HARU_DATA_DIR:dir,CUDA_VISIBLE_DEVICES:'-1'}});
  assert.ifError(r.error);
  assert.equal(r.status,0,r.stderr.slice(-1400));
  assert.match(r.stdout,/Local host verified/);
});

test('audio pipe reassembles partial PCM, clocks output and closes on abort',async()=>{
  const child=Object.assign(new EventEmitter(),{stdin:new PassThrough(),stdout:new PassThrough(),kill(){this.killed=true;}});
  const controller=new AbortController(), frames=[];
  const pcm=Buffer.alloc(FRAME_BYTES,7);
  const pipe=audioPipe({device:'wasapi:demo',signal:controller.signal,onMic:x=>frames.push(x),
    onPull:()=>pcm,onFailure:assert.fail,spawnImpl:(_,args)=>{
      assert.deepEqual(args,['--local-audio','wasapi:demo']);
      return child;
    }});
  assert.equal(child.stdin.read().toString(),'KIKU');
  child.stdout.write(Buffer.from([0,1,7]));
  await pipe;
  assert.equal(frames.length,0);
  child.stdout.write(Buffer.concat([pcm.subarray(1),Buffer.from([2])]));
  assert.deepEqual(frames,[pcm]);
  assert.deepEqual(child.stdin.read(),pcm);
  controller.abort();
  assert.ok(child.killed);
});

function fixture(t) {
  const events=[];
  const asr={enabled:true,speakers:new Map(),resume:()=>true,tap(user,pcm){events.push('mic');this.speakers.set(user,{streamId:'current'});},detach(){events.push('detached');}};
  const cascade={beginSession(){events.push('begin');},onTranscript(){events.push('final');},endSession(){events.push('end');}};
  const live=new LiveCalls({client:new EventEmitter(),asr,cascade,log:()=>{},studio:{store:{bootstrap(){},notePerson(){}}},
    ensureCascadeModels:async()=>{},moderation:{onFinal(){events.push('discord');}}});
  live.integrations={chat:{voiceChanged(){events.push('discord');}}};
  t.after(()=>live.shutdown());
  return {live,events};
}
const opts={device:'default',pid:process.pid};
test('a missing or invalid saved owner stays entirely private, even with a configured server',()=>{
  for(const targetUserId of [undefined,'','123','not-an-id',LOCAL_SPEAKER,LOCAL_SERVER,123456789012345678]){
    assert.deepEqual(localIdentity({targetUserId,guildId:'12345678901234567'}),{owner:LOCAL_SPEAKER,brainGuildId:LOCAL_SERVER});
  }
});

test('local memory processing respects opt-in, revocation and the exact offline owner scope',async t=>{
  const {live}=fixture(t);
  const identity={targetUserId:'300000000000000001',guildId:'300000000000000002'};
  const scope=identity.guildId+':'+identity.targetUserId;
  const {store}=live.studio;
  const calls=[],sessions=[];
  let enabled=false,revoked=false;
  store.prefs=key=>({autoMemory:enabled&&key===scope});
  store.profileRevoked=()=>revoked;
  live.studio.noteSession=(...args)=>sessions.push(args);
  const client={grant:async()=>{},ingestCallSegment:async args=>calls.push(args),status:async()=>({}),process:async args=>calls.push(args)};
  const memory=callMemory({current:()=>live,store,client,liveProcessing:true,batchMs:5});
  live.onConsent=memory.onConsent;
  const s=await startLocal(live,{...opts,identity,open:async()=>({close(){}})});
  const segment={speaker:s.owner,scope,session:'local:1',text:'My bike is blue.',atMs:Date.now()};
  await memory.ingest(segment);
  assert.equal(calls.length,0);
  enabled=true;
  await memory.changed({domain:'autoMemory',userId:s.owner,guildId:identity.guildId});
  segment.atMs=Date.now();
  await memory.ingest({...segment,scope:LOCAL_SERVER+':'+s.owner});
  await memory.ingest(segment);
  await new Promise(resolve=>setTimeout(resolve,30));
  assert.deepEqual(calls,[segment,{scope,session:'local:1',timeoutMs:125000}]);
  revoked=true;
  await memory.ingest(segment);
  assert.equal(calls.length,2);
  revoked=false;
  s.mics.get(s.owner).activeMs=2500;
  await live.stop(s,'done');
  assert.deepEqual(sessions,[[identity.guildId,s.owner,2]]);
});
test('one-person call isolates Discord and clocks synthetic mic and Cascade playback',async t=>{
  const {live,events}=fixture(t);
  let audio;
  await assert.rejects(startLocal(live,{...opts,output:'--other'}),/playback/);
  const s=await startLocal(live,{...opts,output:'wasapi:headset',open:async args=>{audio=args;return {close(){events.push('closed');}};}});
  assert.equal(live.status('','').ready,true);
  assert.equal(live.status('123','').inCall,false);
  assert.equal(live.staleSession({}),false);
  await live.leave({});
  await assert.rejects(startLocal(live,opts),/Finish/);
  const pcm=Buffer.alloc(FRAME_BYTES,40);
  audio.onMic(pcm);
  assert.ok(s.level>0);
  const segment={userId:LOCAL_SPEAKER,text:'hello',streamId:'current'};
  live.onTranscript({...segment,streamId:'old'});
  live.onTranscript(segment);
  await live.playCascade(Buffer.concat([pcm,pcm,pcm]));
  assert.equal(audio.output,'wasapi:headset');
  assert.match(live.status('','').audioStatus,/recognized/);
  assert.deepEqual(audio.onPull(),pcm);
  assert.ok(live.status('','').outputLevel>0);
  assert.match(live.status('','').audioStatus,/playback/);
  await live.stop(s,'done');
  audio.onMic(pcm);
  live.onTranscript(segment);
  assert.deepEqual(events,['begin','mic','final','closed','end','detached']);
  assert.equal(live.busy,false);
});

test('cancelling during model setup never opens input',async t=>{
  const {live}=fixture(t);
  let release,opened=false;
  live.ensureCascadeModels=()=>new Promise(resolve=>{release=resolve;});
  const starting=startLocal(live,{...opts,open:async()=>{opened=true;}});
  await live.stop(live.lease.current,'cancel');
  release();
  await starting;
  assert.equal(opened,false);
  assert.equal(live.busy,false);
});
