import { test } from 'node:test';
import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { PassThrough } from 'node:stream';
import { mkdtempSync, mkdirSync, rmSync, writeFileSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { AsrHub } from '../src/asr.js';
import { ASR_MODELS } from '../src/models/asr-catalog.js';
import { AsrModels } from '../src/models/asr-manager.js';
import { NEMOTRON_BACKEND, NEMOTRON_ID } from '../src/nemotron.js';

const native = ASR_MODELS.find(m=>m.id===NEMOTRON_ID);
const silence = ms=>Buffer.alloc(48*ms);
const speech = ms=>Buffer.alloc(48*ms, 8);

function fixture(t) {
  const calls = [], candidates = [], finals = [];
  const spawnImpl = (exe,args,options)=>{
    const child = Object.assign(new EventEmitter(), { exe, args, options,
      stdin:new PassThrough(), stdout:new PassThrough(), stderr:new PassThrough() });
    child.stdin.resume();
    child.kill=()=>{child.signalCode='SIGTERM';child.emit('exit',null,'SIGTERM');};
    calls.push(child);
    return child;
  };
  const hub = new AsrHub({spawnImpl, enabled:()=>true, language:()=>'de', log:()=>{},
    onFinal:value=>finals.push(value), onCandidate:value=>candidates.push(value)});
  hub.nemotron = {python:'python.exe', worker:'nemotron_asr.py', device:'cpu'};
  hub.backend = NEMOTRON_BACKEND;
  hub.model = 'native';
  t.after(()=>hub.close());
  const msg = (type,extra={})=>hub.message(hub.speakers.get('u'),JSON.stringify({
    type, item_id:'1', audio_start_ms:0, audio_end_ms:200, ...extra
  }));
  function start() {
    hub.tap('u',speech(200));
    msg('ready');
    msg('speech_started');
    hub.tap('u',silence(80));
    msg('transcription.candidate',{text:'Tell me more'});
  }
  return {hub,calls,candidates,finals,msg,start};
}

test('Full precision ASR has a distinct, pinned multi-file download and preserves legacy selection', t=>{
  assert.equal(native.backend,NEMOTRON_BACKEND);
  assert.match(native.revision,/^[0-9a-f]{40}$/);
  assert.equal(native.files.length,6);
  assert.equal(native.files[0].name,'model.safetensors');
  assert.ok(native.files.every(f=>f.size>0 && /^[a-f0-9]{64}$/.test(f.sha256)));
  assert.equal(ASR_MODELS.find(m=>m.id==='asr-nemotron35').backend,'speech.cpp');
  const root=mkdtempSync(join(tmpdir(),'kiku-nemotron-'));
  t.after(()=>rmSync(root,{recursive:true,force:true}));
  const manager={dirFor:m=>join(root,m.dir),dataDir:root};
  const models=new AsrModels({root,hub:{speakers:new Map(),retiring:new Set()},manager,env:{}});
  const m={...native,files:native.files.map(f=>({...f,size:1}))};
  const dir=manager.dirFor(m);
  mkdirSync(dir,{recursive:true});
  for (const f of m.files){
    assert.equal(models.path(m),null);
    writeFileSync(join(dir,f.name),'x');
  }
  assert.equal(models.path(m),dir);
});

test('Nemotron runtime must be verified before switching or testing',async t=>{
  const root=mkdtempSync(join(tmpdir(),'kiku-nemotron-'));
  t.after(()=>rmSync(root,{recursive:true,force:true}));
  const manager={dirFor:m=>join(root,m.dir),dataDir:root};
  const hub={model:'old',language:'auto',speakers:new Map(),retiring:new Set()};
  const run=[];
  const models=new AsrModels({root,hub,manager,env:{KIKU_NEMOTRON_DEVICE:'cpu'},exec:async(...a)=>{
    run.push(a);return {stdout:'{"text":"hey"}'};
  }});
  models.path=m=>m.id===NEMOTRON_ID?'native':'legacy';
  assert.equal(models.list().find(m=>m.id===NEMOTRON_ID).runtimeReady,false);
  await assert.rejects(models.load(NEMOTRON_ID),/install-nemotron/);
  assert.equal(hub.model,'old');
  const dir=join(root,'.venv-nemotron');
  mkdirSync(join(dir,'Scripts'),{recursive:true});
  mkdirSync(join(root,'setup'));
  const exe=join(dir,'Scripts','python.exe');
  writeFileSync(exe,'stub');
  writeFileSync(join(root,'setup','nemotron_asr.py'),'stub');
  await assert.rejects(models.load(NEMOTRON_ID),/install-nemotron/);
  writeFileSync(join(dir,'kiku-runtime.txt'),'nemotron-1\n');
  await models.load(NEMOTRON_ID);
  assert.equal(hub.nemotron.device,'cpu');
  assert.equal(JSON.parse(readFileSync(models.statePath)).id,NEMOTRON_ID);
  assert.equal(hub.backend,NEMOTRON_BACKEND);
  models.testWav=()=>({wav:'file.wav',audioSec:1});
  assert.equal((await models.transcribeTest(NEMOTRON_ID)).transcript,'hey');
  assert.equal(run[0][0],exe);
  assert.deepEqual(run[0][1].slice(-6),['--device','cpu','--language','auto','--wav','file.wav']);
  hub.speakers.set('other',{});
  await assert.rejects(models.transcribeTest(NEMOTRON_ID),/active call/);
  hub.speakers.clear();
  await models.load('asr-nemotron35');
  assert.equal(hub.nemotron,null);
  assert.equal(hub.backend,'speech.cpp');
});

test('Native streaming delivers only an exact final with a matching private draft key',t=>{
  const {start,msg,hub,calls,candidates,finals}=fixture(t);
  start();
  assert.equal(calls[0].exe,'python.exe');
  assert.deepEqual(calls[0].args.slice(-6),['--model','native','--device','cpu','--language','de']);
  assert.equal(calls[0].options.shell,false);
  assert.equal(candidates[0].key,'0:200');
  assert.equal(finals.length,0);
  hub.tap('u',silence(440));
  msg('transcription.completed',{text:'Tell me more'});
  msg('transcription.completed',{text:'duplicate'});
  assert.equal(finals.length,1);
  assert.equal(finals[0].text,'Tell me more');
  assert.equal(finals[0].asrDraftKey,candidates[0].key);
  assert.equal(finals[0].nativeStream,true);
  assert.equal(finals[0].continuationProfile,true);
  assert.equal(finals[0].timeQuality,'arrival_estimate');
  assert.equal(candidates.length,1);
});

test('A complete native install is the new default without superseding explicit or saved selections', t=>{
  class Available extends AsrModels { path(m) { return m.id; } }
  const root=mkdtempSync(join(tmpdir(),'kiku-nemotron-default-'));
  t.after(()=>rmSync(root,{recursive:true,force:true}));
  const manager={dirFor:m=>join(root,m.dir),dataDir:root};
  const create=(env={})=>new Available({root,manager,env,hub:{model:env.HARU_ASR_MODEL || 'fallback'}});
  const dir=join(root,'.venv-nemotron');
  mkdirSync(join(dir,'Scripts'),{recursive:true});
  mkdirSync(join(root,'setup'));
  writeFileSync(join(dir,'Scripts','python.exe'),'stub');
  writeFileSync(join(root,'setup','nemotron_asr.py'),'stub');
  assert.equal(create().hub.model,'asr-nemotron35');
  writeFileSync(join(dir,'kiku-runtime.txt'),'nemotron-1');
  const fresh=create();
  assert.equal(fresh.hub.backend,NEMOTRON_BACKEND);
  assert.equal(fresh.hub.model,NEMOTRON_ID);
  assert.equal(fresh.hub.nemotron.device,'auto');
  writeFileSync(fresh.statePath,JSON.stringify({id:'asr-parakeet-v3'}));
  assert.equal(create().hub.model,'asr-parakeet-v3');
  assert.equal(create({HARU_ASR_MODEL:'custom'}).hub.model,'custom');
});

test('Resumed audio invalidates an offered draft even when worker events lag',t=>{
  const {start,msg,hub,candidates,finals}=fixture(t);
  start();
  hub.tap('u',speech(100));
  assert.deepEqual(candidates.map(c=>c.text),['Tell me more','']);
  msg('transcription.candidate',{text:'late'});
  hub.tap('u',silence(520));
  msg('transcription.completed',{text:'Tell me more'});
  assert.equal(finals.length,0);
  assert.equal(candidates.length,2);
});

test('A revision, speaker removal, worker loss or premature final cancels the draft',async t=>{
  for (const reason of ['revision','detached','failure','premature','superseded','revoked']) {
    await t.test(reason,t=>{
      const {start,msg,hub,candidates,finals,calls}=fixture(t);
      start();
      if(reason==='detached')hub.detach('u');
      if(reason==='failure')calls[0].emit('exit',1);
      if(reason==='superseded')msg('transcription.candidate',{text:'New candidate'});
      if(reason==='revoked')msg('transcription.candidate_revoked');
      if(reason==='premature')msg('transcription.completed',{text:'Tell me more'});
      if(reason==='revision'){
        hub.tap('u',silence(440));
        msg('transcription.completed',{text:'Actually, hold on.'});
      }
      assert.equal(candidates[1].text,'');
      assert.equal(candidates[1].key,candidates[0].key);
      if(reason==='superseded')assert.equal(candidates[2].text,'New candidate');
      assert.equal(finals.length,reason==='revision'?1:0);
    });
  }
});

test('One checkpoint at a time, prewarm can be aborted, silence follows elapsed time',t=>{
  const {hub,calls}=fixture(t);
  const c = new AbortController();
  assert.equal(hub.prewarmCohere('u',c.signal),true);
  c.abort();
  assert.equal(hub.speakers.size,0);
  assert.equal(calls[0].signalCode,'SIGTERM');
  hub.tap('u',speech(100));
  hub.tap('other',speech(100));
  assert.equal(calls.length,2);
  const sp=hub.speakers.get('u');
  const at=sp.nemotron.lastPacketAt;
  hub.fillStreamingGap(sp,at+100);
  assert.equal(sp.sent,200*48);
  hub.fillStreamingGap(sp,at+3000);
  assert.equal(sp.sent,2100*48);
});
