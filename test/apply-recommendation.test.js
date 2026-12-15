import {test} from 'node:test';
import {once} from 'node:events';
import {startControlBridge} from '../setup/control-bridge.mjs';
import {studioRoster} from '../src/models/studio-roster.js';
import {createRecommendationHandler} from '../src/recommendation-service.js';
import assert from 'node:assert/strict';
import {truncateSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, unlinkSync, writeFileSync} from 'node:fs';
import {join, dirname} from 'node:path';
import {tmpdir} from 'node:os';
import {AsrHub} from '../src/asr.js';
import {AsrModels} from '../src/models/asr-manager.js';
import {TextModels} from '../src/models/text-manager.js';
import {DEFAULT_DIALOG_ID} from '../src/models/text-catalog.js';
import {TtsVoices} from '../src/tts-voices.js';
import {VOXCPM2} from '../src/models/voxcpm2-tts.js';
import {applyCascadeSelection} from '../src/apply-recommendation.js';

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(),'kiku-apply-'));
  t.after(()=>rmSync(root,{recursive:true,force:true}));
  const dataDir = join(root,'data');
  function write(name,value='stub') {
    const path = join(root,name);
    mkdirSync(dirname(path),{recursive:true});
    writeFileSync(path,value);
    return path;
  }
  const manager = {dataDir,dirFor:m=>join(root,'models',m.dir)};
  const exe = write('speech.exe');
  const weights = write('speech.cpp/models/parakeet-tdt-0.6b-v3-q8_0.gguf');
  truncateSync(weights,668107680);
  write('vendor/llama.cpp/llama-server.exe');
  write('data/cascade-text-models.json',JSON.stringify({dialog:'dialog-qwen35-4b-q6',brain:'brain-qwen35-2b-q6'}));
  const reference = write('data/tts-references/authorized.wav');
  write('data/tts-voices.json',JSON.stringify({
    model:'amy',voxMode:'reference',activeReferences:{voxcpm2:'a'},
    references:[{model:'voxcpm2',file:'authorized.wav',id:'a'}],
    activePrompts:{voxcpm2:'p'},promptPresets:[{id:'p',model:'voxcpm2',text:'Soft and warm'}],
  }));
  const spawn = t.mock.fn(()=>{ throw Error('A selection must never start a worker'); });
  function reopen() {
    const hub = new AsrHub({spawnImpl:spawn});
    const asrModels = new AsrModels({root,manager,hub,exe,env:{LOCALAPPDATA:root}});
    const textModels = new TextModels({root,manager,spawnImpl:spawn});
    const ttsVoices = new TtsVoices({root,dataDir,spawnImpl:spawn});
    // Keep the real managers and settings paths. No inference or model files.
    textModels.installed=()=>true;
    ttsVoices.available=()=>true;
    return {asrModels,textModels,ttsVoices};
  }
  const managers = reopen();
  const ids = ['asr-parakeet-v3',DEFAULT_DIALOG_ID,VOXCPM2.id];
  const roster = [
    managers.asrModels.list().find(m=>m.id===ids[0]),
    managers.textModels.list().find(m=>m.id===ids[1]),
    {...VOXCPM2,installed:true,runtimeReady:true},
  ];
  const files = [managers.asrModels.statePath,managers.textModels.statePath,managers.ttsVoices.file];
  const snapshot = ()=>files.map(p=>existsSync(p)?readFileSync(p,'utf8'):null);
  return {...managers,ids,roster,weights,reference,reopen,snapshot,spawn,dataDir};
}

test('the desktop bridge can save a real roster suggestion in an isolated Studio profile',async t=>{
  const f=fixture(t);
  const {asrModels,textModels,ttsVoices}=f;
  const manager=asrModels.manager;
  Object.assign(manager,{
    list:async()=>[],benchmarks:async()=>({}),exe:asrModels.exe,installed:()=>false,
  });
  ttsVoices.voxRuntime=()=>true;
  ttsVoices.extraWeights=m=>m.id===VOXCPM2.id;
  const settings={pipeline:'cascade',language:'auto',reserveMb:512};
  const roster=()=>studioRoster({manager,power:{languageMode:'auto'},asrModels,textModels,ttsVoices,
    embedding:{list:()=>[]}});
  const route=createRecommendationHandler({
    snapshot:()=>settings, modelRoster:roster, probe:async()=>({free:10300,total:12288,util:4}),
    busy:()=>false, apply:(ids,rows)=>applyCascadeSelection({...f,ids,roster:rows}),
  });
  const bridge=startControlBridge({dataDir:f.dataDir,port:0,handlers:{'/api/models/recommend':route},log:()=>{}});
  try {
    if(!bridge.server.listening) await once(bridge.server,'listening');
    const url=new URL('/api/models/recommend','http://127.0.0.1:'+bridge.port);
    url.search='pipeline=cascade&profile=responsive&language=de&installedOnly=1&voiceMode=both&speakers=group&gpuVoiceOnly=1';
    const before=f.snapshot();
    const result=await (await fetch(url)).json();
    assert.equal(result.choices[0].ready,true);
    assert.deepEqual(result.models,f.ids);
    assert.doesNotMatch(JSON.stringify(result),/authorized\.wav|Soft and warm|tts-references/);
    const post={method:'POST',body:JSON.stringify({revision:result.revision,models:result.models})};
    assert.equal((await fetch(url,post)).status,401);
    assert.deepEqual(f.snapshot(),before);
    const headers={authorization:'Bearer '+readFileSync(bridge.tokenFile,'utf8').trim()};
    const saved=await (await fetch(url,{...post,headers})).json();
    assert.deepEqual(saved,{ok:true,selected:true,models:f.ids});
    const next=await (await fetch(url)).json();
    assert.equal(next.choices[0].selected,true);
    assert.equal(f.reopen().ttsVoices.state.voxMode,'reference');
    assert.equal(f.spawn.mock.calls.length,0);
  } finally {await bridge.close();}
});

test('one click saves a complete selection across restarts while preserving the CPU Brain, voice mode and presets',t=>{
  const f=fixture(t);
  const previous = structuredClone(f.ttsVoices.state);
  assert.deepEqual(applyCascadeSelection(f),{selected:true,models:f.ids});
  for (const {asrModels,textModels,ttsVoices} of [f,f.reopen()]) {
    assert.equal(asrModels.hub.model,f.weights);
    assert.equal(asrModels.hub.backend,'speech.cpp');
    assert.deepEqual(textModels.selected,{brain:'brain-qwen35-2b-q6',dialog:DEFAULT_DIALOG_ID});
    assert.deepEqual(ttsVoices.state,{...previous,model:'voxcpm2',activeReference:'a'});
    assert.equal(ttsVoices.configurationIssue(),'');
    assert.equal(ttsVoices.worker,null);
    assert.equal(textModels.running.size,0);
  }
  assert.deepEqual(applyCascadeSelection({...f,roster:{models:f.roster}}).models,f.ids);
  assert.equal(f.spawn.mock.callCount(),0);
});

test('a saved ASR with missing weights can be replaced even when the hub fell back at startup',t=>{
  const f=fixture(t);
  writeFileSync(f.asrModels.statePath,JSON.stringify({id:'asr-nemotron35-stream'}));
  const session={...f,...f.reopen()};
  assert.equal(session.asrModels.list().find(m=>m.active).id,f.ids[0]);
  assert.deepEqual(applyCascadeSelection(session).models,f.ids);
  assert.deepEqual(JSON.parse(f.snapshot()[0]),{id:f.ids[0]});
  assert.equal(f.reopen().asrModels.hub.model,f.weights);
  assert.equal(applyCascadeSelection(session).selected,true);
});

test('tracks direct ASR selections and rejects a different process replacing or deleting the saved choice',async t=>{
  const f=fixture(t);
  await f.asrModels.load(f.ids[0]);
  assert.equal(applyCascadeSelection(f).selected,true);
  const path=f.asrModels.statePath;
  writeFileSync(path,JSON.stringify({id:'asr-nemotron35-stream'}));
  const other={...f,...f.reopen()};
  // The new disk value matches the fallback hub and the requested model.
  // Only the original on-disk ID can distinguish this concurrent edit.
  for (const change of [()=>writeFileSync(path,JSON.stringify({id:f.ids[0]})),()=>unlinkSync(path)]) {
    change();
    const before=f.snapshot();
    assert.throws(()=>applyCascadeSelection(other),/Restart Studio/);
    assert.deepEqual(f.snapshot(),before);
  }
});

test('migrates the legacy active reference when changing voices and detects competing preset edits',t=>{
  const f=fixture(t);
  const prior={...JSON.parse(f.snapshot()[2]),model:'voxcpm2',activeReference:'a',activeReferences:{}};
  const save=voice=>writeFileSync(f.ttsVoices.file,JSON.stringify(voice));
  save(prior);
  const session={...f,...f.reopen(),ids:[...f.ids.slice(0,2),'tts-amy'],
    roster:[...f.roster.slice(0,2),{id:'tts-amy',role:'tts',installed:true,pipelines:['cascade'],support:{status:'supported'}}]};
  assert.deepEqual(session.ttsVoices.state.activeReferences,{voxcpm2:'a'});
  save({...prior,activeReferences:{voxcpm2:'b'}});
  const before=f.snapshot();
  assert.throws(()=>applyCascadeSelection(session),/Restart Studio/);
  assert.deepEqual(f.snapshot(),before);
  save(prior);
  assert.equal(applyCascadeSelection(session).selected,true);
  const {ttsVoices}=f.reopen();
  assert.equal(ttsVoices.state.model,'amy');
  assert.equal(ttsVoices.state.activeReference,'');
  assert.equal(ttsVoices.reference('voxcpm2').id,'a');
  assert.deepEqual(ttsVoices.state.promptPresets,prior.promptPresets);
});

test('rejects invalid roles, background models, unsupported profiles, missing runtimes and stale IDs',t=>{
  const f=fixture(t), before=f.snapshot();
  for(const ids of [null,[],[f.ids[0]],f.ids.slice().reverse(),[f.ids[0],'brain-qwen35-2b-q6',f.ids[2]]]) {
    assert.throws(()=>applyCascadeSelection({...f,ids}),/Refresh/);
  }
  for(const patch of [{support:{status:'blocked'}},{configurationIssue:'No WAV'},{runtimeReady:false},
    {installed:false},{pipelines:['semi-full-duplex']},{role:'brain'}]) {
    const roster=f.roster.map((m,i)=>i===1?{...m,...patch}:m);
    assert.throws(()=>applyCascadeSelection({...f,roster}),/Refresh/);
  }
  assert.throws(()=>applyCascadeSelection({...f,roster:[...f.roster,f.roster[0]]}),/Refresh/);
  assert.throws(()=>applyCascadeSelection({...f,
    roster:[f.roster[0],f.roster[1],{...f.roster[2],voiceId:'amy'}]}),/Refresh/);
  const fake='tts-invented';
  assert.throws(()=>applyCascadeSelection({...f,ids:[f.ids[0],f.ids[1],fake],
    roster:[f.roster[0],f.roster[1],{...f.roster[2],id:fake}]}),/Refresh/);
  assert.deepEqual(f.snapshot(),before);
});

test('rechecks files and voice configuration after the recommendation was calculated',t=>{
  for(const invalidate of [
    f=>unlinkSync(f.weights), f=>unlinkSync(f.asrModels.exe),
    f=>unlinkSync(f.textModels.runtimePath()), f=>{f.textModels.installed=()=>false;},
    f=>unlinkSync(f.reference), f=>{f.ttsVoices.available=()=>false;},
  ]) {
    const f=fixture(t),before=f.snapshot();
    invalidate(f);
    assert.throws(()=>applyCascadeSelection(f),/Refresh|runtime/);
    assert.deepEqual(f.snapshot(),before);
  }
});

test('never interrupts loaded workers and refuses to replace active speech paths',t=>{
  for(const busy of [
    f=>f.textModels.running.set('dialog',{id:'dialog-qwen35-4b-q6'}),
    f=>{f.ttsVoices.worker={kill:()=>assert.fail()};f.ttsVoices.workerModel='amy';},
    f=>{f.ttsVoices.workerBusy=true;}, f=>f.asrModels.hub.speakers.set('u',{}),
    f=>f.asrModels.hub.retiring.add({}),
  ]) {
    const f=fixture(t),before=f.snapshot();
    busy(f);
    assert.throws(()=>applyCascadeSelection(f),/Unload|Wait/);
    assert.deepEqual(f.snapshot(),before);
  }
});

test('rollback restores previous bytes, missing files and in-memory selections on a late failure',t=>{
  const f=fixture(t),before=f.snapshot();
  const {hub}=f.asrModels,oldModel=hub.model,oldBackend=hub.backend;
  const oldVoice=f.ttsVoices.state, oldText=f.textModels.selection;
  const select=f.asrModels.select.bind(f.asrModels);
  f.asrModels.select=(...args)=>{select(...args);throw Error('private path');};
  assert.throws(()=>applyCascadeSelection(f),/previous selections were kept/);
  assert.deepEqual(f.snapshot(),before);
  assert.equal(hub.model,oldModel);
  assert.equal(hub.backend,oldBackend);
  assert.equal(f.ttsVoices.state,oldVoice);
  assert.equal(f.textModels.selection,oldText);
  assert.ok(!readdirSync(f.dataDir).some(name=>name.endsWith('.tmp')));
});

test('does not overwrite a changed or malformed local settings file',t=>{
  const f=fixture(t);
  for (const value of ['invalid secret data',JSON.stringify({brain:'new-choice'})]) {
    writeFileSync(f.textModels.statePath,value);
    const before=f.snapshot();
    assert.throws(()=>applyCascadeSelection(f),/Restart Studio|previous selections were kept/);
    assert.deepEqual(f.snapshot(),before);
  }
});
