import {test} from 'node:test';
import assert from 'node:assert/strict';
import {EventEmitter, once} from 'node:events';
import {PassThrough} from 'node:stream';
import {join, dirname} from 'node:path';
import {mkdtempSync, mkdirSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {DRAMA3, DRAMA3_CONFIG, dramaEnv} from '../src/models/drama3-tts.js';
import {TtsVoices} from '../src/tts-voices.js';
import {studioRoster} from '../src/models/studio-roster.js';
import {recommend} from '../src/recommend.js';

function setup(t, respond) {
  const root = mkdtempSync(join(tmpdir(),'kiku-drama-'));
  t.after(()=>rmSync(root,{recursive:true,force:true}));
  const dataDir = join(root,'profile');
  const python = join(root,'python');
  const fish = join(root,'fish');
  const weights = join(root,'external');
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
    assert.equal(args.at(-1),weights);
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
  file(join(dataDir,DRAMA3_CONFIG),JSON.stringify({python,paths:[fish],weights,revision:DRAMA3.revision}));
  file(python);
  file(join(root,'setup','drama3_worker.py'));
  file(join(fish,'fish_speech','models','text2semantic','fish_omni','generate.py'));
  const ready = () => {
    const voice = open();
    // Exercise selection and worker I/O without writing a 41 GB fixture.
    voice.drama.issue=()=> '';
    voice.drama.installed=()=>true;
    return voice;
  };
  return {empty,open,ready,events,messages,starts:()=>starts,weights};
}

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

test('roster preserves the CUDA budget and requires a deliberate pin to rank Drama 3',async t=>{
  const f=setup(t);
  const ttsVoices=f.ready();
  const manager={list:async()=>[],benchmarks:async()=>({}),installed:()=>false,dirFor:()=>''};
  const {models}=await studioRoster({manager,power:{languageMode:'auto'},ttsVoices,
    asrModels:{list:()=>[],hub:{},env:{}},textModels:{list:()=>[]},embedding:{list:()=>[]}});
  const voice=models.find(m=>m.id===DRAMA3.id);
  assert.equal(voice.path,f.weights);
  assert.equal(voice.deviceLabel,'CUDA');
  assert.equal(voice.installed,true);
  assert.equal(voice.runtimeReady,true);
  assert.equal(voice.vramEstimateMb,9216);
  const catalog=['asr','dialog'].map(role=>({id:role,role,installed:true,pipelines:['cascade'],languages:['en'],vramEstimateMb:0})).concat(voice);
  const params={pipeline:'cascade',language:'en',catalog,gpu:{free:11000,total:12288}};
  assert.deepEqual(recommend(params).models,[]);
  assert.ok(recommend({...params,preferred:voice.id}).models.includes(voice.id));
  assert.equal(f.starts(),0);
});

test('Drama 3 selection survives restart, reuses CUDA and sends plain text only',async t=>{
  const f=setup(t,()=>({pcm:Buffer.alloc(4096,1).toString('base64'),device:'cuda',rate:44100}));
  f.ready().selectTestVoice(DRAMA3.voiceId);
  const v=f.ready();
  assert.equal(v.state.model,'drama-3');
  assert.equal(v.usesApi,false);
  assert.equal(v.isPiper('drama-3'),false);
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
