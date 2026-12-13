import {test} from 'node:test';
import assert from 'node:assert/strict';
import {EventEmitter, once} from 'node:events';
import {PassThrough} from 'node:stream';
import {join, dirname} from 'node:path';
import {mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {DRAMA3, DRAMA3_CONFIG, S2PRO, S2PRO_CONFIG, dramaEnv} from '../src/models/drama3-tts.js';
import {ModelManager} from '../src/models/manager.js';
import {TtsVoices} from '../src/tts-voices.js';
import {studioRoster} from '../src/models/studio-roster.js';
import {recommend} from '../src/recommend.js';

function setup(t, respond, model=DRAMA3, extraArgs=[]) {
  const root = mkdtempSync(join(tmpdir(),'kiku-drama-'));
  t.after(()=>rmSync(root,{recursive:true,force:true}));
  const dataDir = join(root,'profile');
  const python = join(root,'python');
  const fish = join(root,'fish');
  const weights = join(root,'external');
  const s2 = model === S2PRO;
  const codec = s2 ? join(root,'shared','codec.pth') : null;
  const file = (path, text='') => {
    mkdirSync(dirname(path),{recursive:true});
    writeFileSync(path,text);
  };
  const events = new EventEmitter();
  const messages = [];
  let starts = 0;
  function spawnImpl(exe,args,{env}) {
    starts++;
    assert.equal(exe,python);
    assert.deepEqual(args,['-u','-P','-B',join(root,'setup',s2?'s2pro_worker.py':'drama3_worker.py'),
      weights,...(codec?[codec]:[]),...extraArgs]);
    assert.equal(env.PYTHONPATH,fish);
    assert.equal(env.HF_HUB_OFFLINE,'1');
    assert.equal(env.FISH_DRAMA3_CUDA_GRAPH,'0');
    const child = Object.assign(new EventEmitter(),{
      stdin:new PassThrough(),stdout:new PassThrough(),stderr:new PassThrough(),
      kill() { this.killed=true; this.emit('exit',1); },
    });
    child.stdin.on('data',chunk=>{
      const body=JSON.parse(chunk);
      messages.push(body);
      events.emit('sent',child);
      const result=respond?.(body);
      if(result) child.stdout.write(JSON.stringify({id:body.id,...result})+'\n');
    });
    return child;
  }
  const open = () => new TtsVoices({root,dataDir,spawnImpl,fetchImpl:()=>assert.fail('unexpected API request')});
  const empty = open();
  file(join(dataDir,s2?S2PRO_CONFIG:DRAMA3_CONFIG),JSON.stringify({python,paths:[fish],weights,codec,revision:model.revision}));
  file(python);
  file(join(root,'setup','drama3_worker.py'));
  if(s2) {
    file(join(root,'setup','s2pro_worker.py'));
    file(join(fish,'fish_speech','models','text2semantic','llama.py'));
  }
  file(join(fish,'fish_speech','models','text2semantic','fish_omni','generate.py'));
  const ready = () => {
    const voice = open();
    // Exercise selection and worker I/O without writing multi-GB fixtures.
    const worker = voice.localFish(model.voiceId);
    worker.issue=()=> '';
    worker.installed=()=>true;
    return voice;
  };
  return {empty,open,ready,events,messages,starts:()=>starts,weights,root};
}

for (const model of [DRAMA3,S2PRO]) test(model.voiceId+' keeps role preferences local, independent and fail-closed',t=>{
  const f=setup(t,null,model), v=f.ready();
  v.selectModel(model.voiceId);
  const initial=v.view().fishSettings;
  assert.equal(initial.conversation,true);
  assert.equal(initial.brain,false);
  assert.equal(initial.sharedTextAvailable,false);
  v.setFishPreference(model.voiceId,'brain',true);
  assert.equal(v.view().fishSettings.conversation,true);
  v.setFishPreference(model.voiceId,'conversation',false);
  const reopened=f.ready().view().fishSettings;
  assert.equal(reopened.conversation,false);
  assert.equal(reopened.brain,true);
  assert.equal(reopened.sharedTextAvailable,false);
  assert.throws(()=>v.setFishPreference(model.voiceId,'brain','yes'));
  assert.throws(()=>v.setFishPreference(model.voiceId,'sharedTextAvailable',true));
  assert.throws(()=>v.setFishPreference('api-fish','conversation',true));
  assert.throws(()=>v.setFishPreference(model.voiceId,'split',true));
  assert.equal(f.starts(),0);
});

test('only opt-in Drama 3 gets trusted stripe paths and reports single-drive recovery',async t=>{
  const args=['private.stripe'];
  const f=setup(t,()=>({pcm:Buffer.alloc(4096,1).toString('base64'),device:'cuda',rate:44100,ssdDrives:1}),DRAMA3,args);
  const v=f.ready();
  v.drama.readyStripes=()=>args;
  v.drama.stripeCount=1;
  v.selectModel('drama-3');
  assert.equal(v.view().fishSettings.split,false);
  v.workerBusy=true;
  assert.throws(()=>v.setFishPreference('drama-3','split',true),/Wait/);
  v.workerBusy=false;
  v.setFishPreference('drama-3','split',true);
  assert.equal(f.ready().view().fishSettings.split,true);
  await Array.fromAsync(v.synthesize('Hello',{language:'en'}));
  assert.deepEqual(f.messages,[{id:1,text:'Hello'}]);
  assert.equal(v.view().fishSettings.drives,1);
  assert.ok(!JSON.stringify(v.view()).includes('private.stripe'));
  v.setFishPreference('drama-3','split',false);
  assert.equal(v.worker,null);
});

test('empty Triton variables get a private default and provider secrets stay out of the worker',t=>{
  for (const [name,value] of Object.entries({TRITON_HOME:'',TRITON_CACHE_DIR:'',KIKU_FISH_API_KEY:'example'})) {
    const saved=process.env[name];
    t.after(()=>{ if (saved==null) delete process.env[name]; else process.env[name]=saved; });
    process.env[name]=value;
  }
  const env=dramaEnv([]);
  assert.ok(env.TRITON_CACHE_DIR.endsWith(join('Kiku','Drama3','cache')));
  assert.equal(env.KIKU_FISH_API_KEY,undefined);
});

test('Drama 3 is an opt-in pinned download, distinct from the Fish API',t=>{
  const f = setup(t);
  const local = v=>v.view().models.find(m=>m.id===DRAMA3.voiceId);
  assert.equal(DRAMA3.files.filter(m=>m.name.endsWith('.safetensors')).length,15);
  assert.equal(DRAMA3.files.reduce((n,m)=>n+m.size,0),41495467385);
  assert.ok(DRAMA3.files.every(m=>/^[a-f0-9]{64}$/.test(m.sha256)));
  assert.equal(local(f.empty).downloadId,DRAMA3.id);
  assert.equal(local(f.empty).installed,false);
  assert.equal(local(f.empty).runtimeReady,false);
  assert.equal(local(f.open()).runtimeReady,true);
  assert.equal(local(f.open()).available,false);
  assert.match(local(f.open()).configurationIssue,/external/);
  assert.throws(()=>f.open().selectTestVoice('drama-3'),/external/);
  assert.notEqual(f.ready().view().model,DRAMA3.voiceId);
  assert.equal(f.starts(),0);
});

for (const model of [DRAMA3,S2PRO]) test(model.voiceId+' keeps the CUDA budget and requires explicit selection',async t=>{
  const f=setup(t,null,model);
  const ttsVoices=f.ready();
  const manager={list:async()=>[],benchmarks:async()=>({}),installed:()=>false,dirFor:()=>''};
  const {models}=await studioRoster({manager,power:{languageMode:'auto'},ttsVoices,
    asrModels:{list:()=>[],hub:{},env:{}},textModels:{list:()=>[]},embedding:{list:()=>[]}});
  const voice=models.find(m=>m.id===model.id);
  assert.equal(voice.path,f.weights);
  assert.equal(voice.deviceLabel,'CUDA');
  assert.equal(voice.installed,true);
  assert.equal(voice.runtimeReady,true);
  assert.equal(voice.vramEstimateMb,model===DRAMA3?9216:8192);
  assert.equal(voice.manualDownload,true);
  assert.deepEqual(voice.resources,model.resources);
  assert.equal(voice.resources.storageBytes,model.files.reduce((sum,f)=>sum+f.size,0));
  assert.equal(voice.resources.freeRamMiB,10240);
  assert.deepEqual(ttsVoices.view().models.find(m=>m.id===model.voiceId).resources,voice.resources);
  assert.equal(voice.resources.ssdOffload,model===DRAMA3);
  if (model===DRAMA3) {
    assert.equal(voice.resources.cacheLimitMiB,4608);
    assert.deepEqual(voice.resources.readEstimateGiB,[17,44]);
  } else {
    assert.equal(voice.resources.offloadedLayers,15);
    assert.equal(voice.resources.ramWeightsMiB,2888);
    assert.equal(voice.resources.readEstimateGiB,undefined);
  }
  const catalog=['asr','dialog'].map(role=>({id:role,role,installed:true,pipelines:['cascade'],languages:['en'],vramEstimateMb:0})).concat(voice);
  const params={pipeline:'cascade',language:'en',catalog,gpu:{free:11000,total:12288}};
  assert.deepEqual(recommend(params).models,[]);
  assert.ok(recommend({...params,preferred:voice.id}).models.includes(voice.id));
  assert.equal(f.starts(),0);
});

for (const model of [DRAMA3,S2PRO]) test(model.voiceId+' survives restart, reuses CUDA and sends plain text only',async t=>{
  const f=setup(t,()=>({pcm:Buffer.alloc(4096,1).toString('base64'),device:'cuda',rate:44100}),model);
  f.ready().selectTestVoice(model.voiceId);
  const v=f.ready();
  assert.equal(v.state.model,model.voiceId);
  assert.equal(v.usesApi,false);
  assert.equal(v.isPiper(model.voiceId),false);
  assert.equal(await v.warmPiper(),false);
  for(const [text,language] of [['Found it.','en'],['Gefunden.','de']]) {
    const chunks=await Array.fromAsync(v.synthesize(text,{language}));
    assert.equal(chunks[0].length,2*Math.round(2048*24000/44100));
    assert.deepEqual(f.messages.at(-1),{id:f.messages.length,text});
  }
  await assert.rejects(Array.fromAsync(v.synthesize('Hello',{language:'fr'})),/does not support/);
  assert.equal(v.workerDevice,'cuda');
  assert.equal(f.starts(),1);
  v.stopWorker();
});

test('S2-Pro is a pinned local download independent of the Fish API and Drama 3',async t=>{
  const f=setup(t,null,S2PRO);
  const local=v=>v.view().models.find(m=>m.id===S2PRO.voiceId);
  assert.equal(S2PRO.files.length,11);
  assert.equal(S2PRO.files.filter(m=>m.name.endsWith('.safetensors')).length,2);
  assert.equal(S2PRO.resources.storageBytes,11008083526);
  assert.ok(S2PRO.files.every(m=>/^[a-f0-9]{64}$/.test(m.sha256)));
  assert.equal(local(f.empty).downloadId,'tts-s2-pro');
  assert.equal(local(f.empty).runtimeReady,false);
  assert.equal(local(f.empty).external,false);
  const configured=f.open();
  assert.equal(local(configured).runtimeReady,true);
  assert.equal(configured.drama.runtimeReady(),false);
  assert.equal(local(configured).installed,false);
  assert.equal(local(configured).external,true);
  assert.equal(local(configured).api,undefined);
  assert.throws(()=>configured.selectTestVoice('s2-pro'),/external S2-Pro files/);
  assert.equal(f.starts(),0);

  // Verify a real pinned file and the URL without contacting the Hub.
  const license=S2PRO.files.find(file=>file.name==='LICENSE.md');
  const contents=readFileSync(new URL('../licenses/fish-audio/S2-Pro.md',import.meta.url),'utf8').replace(/\r\n/g,'\n');
  const manager=new ModelManager({root:f.root,fetchImpl:async url=>{
    assert.equal(url,'https://huggingface.co/fishaudio/s2-pro/resolve/'+S2PRO.revision+'/LICENSE.md?download=true');
    return new Response(contents);
  }});
  const downloaded=await manager.downloadFile(S2PRO,license);
  assert.equal(downloaded.path,join(f.root,'models','tts','s2-pro','LICENSE.md'));
  assert.equal(manager.installed(S2PRO),false);
  writeFileSync(downloaded.path,Buffer.alloc(license.size));
  await assert.rejects(manager.downloadFile(S2PRO,license),/SHA-256/);
});

test('cancellation stops the in-flight Drama worker without launching a fallback',async t=>{
  const f=setup(t);
  const v=f.ready();
  v.selectModel('drama-3');
  const controller=new AbortController();
  const sent=once(f.events,'sent');
  const job=Array.fromAsync(v.synthesize('Found it.',{signal:controller.signal}));
  const [child]=await sent;
  controller.abort();
  await assert.rejects(job,/aborted/);
  assert.equal(child.killed,true);
  assert.equal(v.worker,null);
  assert.equal(f.starts(),1);
});

test('a malformed or CPU Drama result cannot be played',async t=>{
  const f=setup(t,()=>({device:'cpu',rate:44100,pcm:'AAAA'}));
  const v=f.ready();
  v.selectModel('drama-3');
  await assert.rejects(Array.fromAsync(v.synthesize('Found it.')),/Invalid Drama 3 audio/);
  assert.equal(v.worker,null);
  assert.equal(f.starts(),1);
});
