import test from 'node:test';
import assert from 'node:assert/strict';
import { callMemory } from '../src/call-memory.js';
import { Studio } from '../src/studio.js';
import { LiveCalls, liveCommands } from '../src/live.js';

const info = { guildId:'10', userId:'21', scope:'10:21', domain:'autoMemory' };
const segment = { scope:info.scope, speaker:info.userId, atMs:101, text:'My project is called Forest.' };

function setup(options={}) {
  const guest = { name:'Guest' };
  const mics = new Map([['20', {name:'Caller'}], ['21', guest]]);
  const live = { lease:{current:{guildId:'10', mics}}, asr:{enabled:true}, canListen:()=>true };
  const settings = { '10:21':{autoMemory:false}, '10:20':{autoMemory:true} };
  const store = {
    prefs:key=>settings[key],
    setPrefs:(key, patch)=>Object.assign(settings[key],patch),
    profileRevoked:()=>false,
  };
  const granted = [], saved = [];
  const client = {
    grant:async args=>granted.push(args),
    ingestCallSegment:async args=>saved.push(args),
  };
  const memory = callMemory({ current:()=>live, store, client, now:()=>100, ...options });
  return { live, guest, mics, store, granted, saved, memory, client };
}

test('Discord schedules a scoped CPU batch after ingestion, coalesces turns and respects withdrawal',async()=>{
  const f=setup({liveProcessing:true,batchMs:8});
  const runs=[];
  f.client.status=async()=>({scheduler:{processing:false}});
  f.client.process=async args=>runs.push(args);
  f.store.setPrefs(info.scope,{autoMemory:true});
  await f.memory.changed(info);
  const input={...segment,session:'discord:10:100'};
  await f.memory.ingest(input);
  await f.memory.ingest(input);
  assert.equal(runs.length,0);
  await new Promise(resolve=>setTimeout(resolve,35));
  assert.deepEqual(runs,[{scope:info.scope,session:input.session,timeoutMs:125000}]);
  await f.memory.ingest(input);
  f.store.setPrefs(info.scope,{autoMemory:false});
  await new Promise(resolve=>setTimeout(resolve,35));
  assert.equal(runs.length,1);
});

function guestStatus(f){
  const studio=Object.assign(Object.create(Studio.prototype),{store:f.store,runtime:f.memory});
  const calls=new LiveCalls({client:{on(){}},studio,asr:f.live.asr});
  calls.lease=f.live.lease;
  Object.assign(calls.lease.current,{owner:'20',group:true,pipeline:'cascade',state:'Listening'});
  return async (options={})=>{
    let response;
    const i={guildId:info.guildId,user:{id:info.userId},isChatInputCommand:()=>true,commandName:'callstatus',
      options:{getBoolean:key=>options[key]??null},
      deferReply:async({flags})=>{assert.equal(flags,64);i.deferred=true;},
      editReply:async body=>{response=body;}};
    await calls.handle(i);
    return JSON.stringify(response.components);
  };
}

test('private call status enables only the guest’s future Brain transcripts and can stop them mid-call',async()=>{
  assert.equal(liveCommands.find(c=>c.name==='callstatus').options.find(o=>o.name==='memory').type,5);
  const f=setup(),status=guestStatus(f);
  assert.match(await status(),/Off for you on this server/);
  assert.deepEqual(f.granted,[]);
  assert.match(await status({memory:true}),/Saved and applied/);
  assert.match(await status(),/On for you on this server/);
  await status({memory:true});
  assert.deepEqual(f.granted,[{scope:info.scope,userId:info.userId,name:'Guest'}]);
  await f.memory.ingest({...segment,atMs:99});
  await f.memory.ingest(segment);
  assert.deepEqual(f.saved,[segment]);
  assert.match(await status({memory:false}),/Off for you on this server/);
  await f.memory.ingest(segment);
  assert.deepEqual(f.saved,[segment]);
  assert.equal(f.store.prefs('10:20').autoMemory,true);
});

test('call status cannot re-enable revoked profiles or conflate debug and memory consent',async()=>{
  const f=setup(),status=guestStatus(f);
  assert.match(await status({memory:true,debug:true}),/separately/);
  f.store.profileRevoked=()=>true;
  assert.match(await status({memory:true}),/revoked/);
  assert.equal(f.store.prefs(info.scope).autoMemory,false);
  assert.deepEqual(f.granted,[]);
});

test('Memory Studio activates only the joined guest who opted in, including mid-call', async()=>{
  const { memory, granted, saved, store } = setup();
  const ui = Object.assign(Object.create(Studio.prototype), {
    store, runtime:memory, defer:async()=>{}, memories:(_,params,status)=>status,
  });
  const actor = { s:info.scope, guild:info.guildId, user:info.userId };
  memory.onConsent(info);
  await memory.ingest(segment);
  assert.deepEqual(granted,[]);
  assert.deepEqual(saved,[]);
  assert.match(await ui.toggleAutoMemory(actor), /Saved and applied/);
  assert.deepEqual(granted,[{scope:'10:21',userId:'21',name:'Guest'}]);
  await memory.ingest({...segment,atMs:99});
  await memory.ingest({...segment,speaker:'20'});
  await memory.ingest({...segment,scope:'11:21'});
  await memory.ingest(segment);
  assert.deepEqual(saved,[segment]);
  await ui.toggleAutoMemory(actor);
  await memory.ingest(segment);
  assert.deepEqual(saved,[segment]);
  assert.equal(store.prefs('10:20').autoMemory,true);
});

test('roster, revoked, filtered, inactive or different-server users cannot receive grants', async()=>{
  for (const change of [
    f=>f.mics.delete('21'), f=>f.live.lease.current.closed=true,
    f=>f.store.profileRevoked=()=>true, f=>f.live.canListen=()=>false,
    f=>f.live.asr.enabled=false, f=>f.live.lease.current.guildId='11',
  ]) {
    const f=setup();
    f.store.setPrefs(info.scope,{autoMemory:true});
    change(f);
    assert.deepEqual(await f.memory.changed(info),{applied:false});
    f.memory.onConsent(info);
    await f.memory.ingest(segment);
    assert.deepEqual(f.granted,[]);
    assert.deepEqual(f.saved,[]);
  }
});

test('a microphone readmitted by the listening list drops earlier segments', async()=>{
  const f=setup();
  f.store.setPrefs(info.scope,{autoMemory:true});
  f.memory.onConsent({...info,resumed:true});
  await f.memory.ingest({...segment,atMs:90});
  await f.memory.ingest(segment);
  assert.deepEqual(f.saved,[segment]);
});

test('a late grant is unusable after opt-out, list change or mic replacement', async()=>{
  for (const change of [
    f=>f.mics.set('21',{name:'Guest'}),
    f=>f.live.canListen=()=>false,
    f=>f.store.profileRevoked=()=>true,
    f=>f.store.setPrefs(info.scope,{autoMemory:false}),
  ]) {
    const f=setup();
    const deferred=Promise.withResolvers();
    f.client.grant=()=>deferred.promise;
    f.store.setPrefs(info.scope,{autoMemory:true});
    f.memory.onConsent(info);
    const writing=f.memory.ingest(segment);
    change(f);
    deferred.resolve();
    await writing;
    assert.deepEqual(f.saved,[]);
  }
});

test('independent microphones can write to their own scopes, waiting for each grant', async()=>{
  const f=setup();
  const waiting=Promise.withResolvers();
  f.client.grant=({userId})=>userId==='21'?waiting.promise:Promise.resolve();
  f.store.setPrefs(info.scope,{autoMemory:true});
  f.memory.onConsent(info);
  f.memory.onConsent({guildId:'10',userId:'20'});
  const guestWrite=f.memory.ingest(segment);
  const owner={...segment,speaker:'20',scope:'10:20'};
  await f.memory.ingest(owner);
  assert.deepEqual(f.saved,[owner]);
  waiting.resolve();
  await guestWrite;
  assert.deepEqual(f.saved,[owner,segment]);
  assert.equal((await f.memory.changed({...info,domain:'memory'})).applied,false);
  assert.equal((await f.memory.changed({...info,scope:'10:20'})).applied,false);
});

test('builder status reflects the scoped commit and never reports a failure as an empty result',async()=>{
  const f=setup({liveProcessing:true,batchMs:2});
  const session='discord:10:100';
  f.client.status=async()=>({scheduler:{}});
  f.client.ingestCallSegment=async()=>({id:9});
  f.store.setPrefs(info.scope,{autoMemory:true});
  await f.memory.changed(info);
  const grant=f.memory.grantFor(info.scope,info.userId);
  for(const [result,expected] of [[{commit:{cursor:9,created:0,filtered:0}},'empty'],
      [{commit:{cursor:9,filtered:1}},'filtered'],[{error:'secret'},'retry'],[{skipped:'quarantined'},'blocked']]){
    const done=Promise.withResolvers();
    f.client.process=async()=>{assert.equal(grant.builder,'processing');done.resolve();return {results:[
      {scope:'wrong',session,error:'unrelated'},{scope:info.scope,session,...result}]}};
    await f.memory.ingest({...segment,session});
    assert.equal(grant.builder,'pending');
    const timer=setTimeout(()=>done.reject(Error('no batch')),1000);
    await done.promise;
    clearTimeout(timer);
    await new Promise(resolve=>setImmediate(resolve));
    assert.equal(grant.builder,expected);
  }
});
