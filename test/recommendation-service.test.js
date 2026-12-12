import {test} from 'node:test';
import assert from 'node:assert/strict';
import {join} from 'node:path';
import {createRecommendationHandler,runtimeRows} from '../src/recommendation-service.js';

const cascade='cascade', duplex='semi-full-duplex';
const model=(id,role,vramEstimateMb,props={})=>({
  id,label:id,role,vramEstimateMb,installed:true,runtimeReady:true,
  pipelines:[role==='s2s'?duplex:cascade],languages:['en','de'],
  support:{status:'supported'},...props,
});
const stack=()=>[
  model('asr-nemotron35-stream','asr',1800,{backend:'nemotron-stream',capabilities:{streaming:true},
    benchmark:{rtf:0.22,transcript:'private words'},path:'private file'}),
  model('dialog-qwen3-0.6b-f32','dialog',0,{benchmark:{tokensPerSecond:39.4}}),
  model('tts-voxcpm2','tts',6656,{capabilities:{voiceDesign:true,voiceCloning:true},
    benchmark:{firstAudioMs:350,device:'private device'}}),
];
const piper=()=>model('tts-amy','tts',0,{languages:['en']});
const speech=()=>model('duplex-voice','s2s',5200,{backend:'speechcpp'});
const defaults={speechExe:'speech.exe',moshiDir:'bin',asrDevice:'cpu',nemotronDevice:'auto',
  languageFor:()=> 'auto',dialogBackend:()=> 'cpu',hasFile:()=>true};

// Keep the real device normalization, recommendation engine and bridge handler.
// Only the app's callbacks are replaced. No network, disk or GPU probes.
function fixture(rows=stack(),settings={}) {
  const f={
    rows,settings:{pipeline:cascade,language:'auto',reserveMb:512,voice:'private preset',...settings},
    gpu:{total:12288,free:10600,util:15},calls:[],time:0,busy:false,probes:0,
  };
  const handle=createRecommendationHandler({
    snapshot:()=>structuredClone(f.settings),
    modelRoster:async()=>({models:runtimeRows(f.rows,defaults)}),
    probe:async()=>{f.probes++;await f.onProbe?.();return f.gpu;},
    busy:()=>f.busy, now:()=>f.time,
    apply:(ids,roster)=>{f.calls.push({ids,roster});return {selected:true,models:ids};},
    activate:id=>f.calls.push({id}),
  });
  f.send=(query='',options={})=>handle({url:new URL('/api/models/recommend?'+query,'http://localhost'),
    method:'GET',auth:false,...options});
  f.save=(rec,query='',models=rec.models)=>f.send(query,{method:'POST',auth:true,
    body:{models,revision:rec.revision}});
  return f;
}

test('GET explains the effective device, installed state and local metrics without disclosing raw records or writing',async()=>{
  const f=fixture();
  f.rows[1].loaded=true;
  const original=structuredClone(f.rows);
  const report=await f.send('profile=responsive&language=de');
  assert.equal(report.ok,true);
  assert.equal(report.totalMb,12288);
  assert.equal(report.language,'de');
  assert.equal(report.choices[0].ready,true);
  assert.deepEqual(report.models,f.rows.map(m=>m.id));
  assert.deepEqual(report.choices[0].parts.map(p=>[p.device,p.installed,p.loaded]),[
    ['Auto · CUDA budget',true,false],['CPU',true,true],['CUDA',true,false],
  ]);
  assert.equal(report.choices[0].benchmarkCount,3);
  assert.equal(report.vramEstimateMb,2350+6656);
  assert.match(report.revision,/^[a-f0-9]{64}$/);
  assert.doesNotMatch(JSON.stringify(report),/private/);
  assert.deepEqual(f.rows,original);
  assert.deepEqual(f.calls,[]);
});

test('rejects unauthorized writes, invalid verbs, bad filters and incomplete payloads before probing',async()=>{
  const f=fixture();
  await assert.rejects(f.send('',{method:'DELETE',auth:true}),/GET or POST/);
  await assert.rejects(f.send('',{method:'POST'}),/Unauthorized/);
  for (const q of ['pipeline=x','profile=unknown','speakers=4','voiceMode=clone','language=invalid',
    'preferred=../wrong','installedOnly=true','gpuVoiceOnly=2']) await assert.rejects(f.send(q),/Invalid/);
  for (const body of [null,{}, {models:['x'],revision:'bad'}, {models:['x','y',null],revision:'bad'}]) {
    await assert.rejects(f.send('',{method:'POST',auth:true,body}),/complete recommendation/);
  }
  assert.equal(f.probes,0);
  assert.deepEqual(f.calls,[]);
});

test('POST checks current VRAM and all three IDs before saving the requested alternative, never a fallback',async()=>{
  const f=fixture([...stack(),piper()]);
  const report=await f.send();
  assert.equal(report.choices.length,2);
  const expensive=report.choices.find(c=>c.models.includes('tts-voxcpm2')).models;
  const light=report.choices.find(c=>c.models.includes('tts-amy')).models;
  f.gpu.free=4600;
  await assert.rejects(f.save(report,'',expensive),/Refresh/);
  await assert.rejects(f.save(report,'',light.slice().reverse()),/Refresh/);
  assert.deepEqual(f.calls,[]);
  assert.deepEqual(await f.save(report,'',light),{ok:true,selected:true,models:light});
  assert.equal(f.probes,4);
  assert.equal(f.calls.length,1);
  assert.deepEqual(f.calls[0].ids,light);
  assert.equal(f.calls[0].roster[0].vramEstimateMb,2350);
});

test('a lower-ranked choice can be saved directly with the same filters and adequate free VRAM',async()=>{
  const f=fixture([...stack(),piper()]);
  const query='language=en&installedOnly=1';
  const report=await f.send(query);
  const alternative=report.choices[1];
  assert.equal(alternative.ready,true);
  assert.notDeepEqual(alternative.models,report.models);
  assert.deepEqual((await f.save(report,query,alternative.models)).models,alternative.models);
  assert.deepEqual(f.calls.map(c=>c.ids),[alternative.models]);
});

test('failed runtime, lost installation or incompatible language after GET blocks the original choice',async()=>{
  for(const change of [{runtimeReady:false},{installed:false},{languages:['en']}]){
    const f=fixture([...stack(),model('tts-local','tts',0)]);
    const query='language=de';
    const report=await f.send(query);
    const initial=report.choices.find(c=>c.models.includes('tts-voxcpm2'));
    assert.equal(initial.ready,true);
    f.onProbe=()=>Object.assign(f.rows[2],change);
    await assert.rejects(f.save(report,query,initial.models),/Refresh/);
    assert.deepEqual(f.calls,[]);
  }
});

test('profile, pin, settings, active or loaded model changes invalidate an earlier recommendation',async()=>{
  const f=fixture();
  const report=await f.send();
  for (const q of ['profile=voice','preferred=tts-voxcpm2','speakers=group','language=en',
    'voiceMode=design','installedOnly=1','gpuVoiceOnly=1']) await assert.rejects(f.save(report,q),/Refresh/);
  for (const change of [()=>f.settings.reserveMb++, ()=>{f.settings.voice='another preset';},
    ()=>{f.rows[0].active=true;},()=>{f.rows[1].loaded=true;}]) {
    const before=await f.send();
    change();
    await assert.rejects(f.save(before),/Refresh/);
  }
  assert.deepEqual(f.calls,[]);
});

test('a busy host, changes during the GPU probe and slow snapshots cannot race a commit',async()=>{
  for (const during of [f=>{f.busy=true;},f=>{f.settings.backend='vulkan';},f=>{f.time+=1501;}]) {
    const f=fixture();
    const report=await f.send();
    f.onProbe=async()=>{await Promise.resolve();during(f);};
    await assert.rejects(f.save(report),/Finish|Refresh/);
    assert.deepEqual(f.calls,[]);
  }
  const f=fixture();
  f.busy=true;
  const report=await f.send();
  assert.equal(report.choices[0].ready,false);
  await assert.rejects(f.save(report),/Finish/);
  assert.equal(f.probes,1);
});

test('comparison only for external overrides, mismatched language or another architecture',async()=>{
  for(const [settings,query,why] of [[{external:true},'',/external/i],
    [{language:'de'},'language=en',/language/i],[{pipeline:duplex},'pipeline=cascade',/architecture/i]]) {
    const f=fixture(stack(),settings);
    const report=await f.send(query);
    assert.match(report.restriction,why);
    assert.equal(report.choices[0].ready,false);
    await assert.rejects(f.save(report,query),why);
    assert.deepEqual(f.calls,[]);
  }
});

test('no duplicate apply, switching away from a resident voice requires unloading, resident Brain is independent',async()=>{
  const rows=stack().map(row=>({...row,active:true}));
  const f=fixture([...rows,{...piper(),loaded:true},model('brain-test','brain',0,{loaded:true})]);
  const report=await f.send('preferred=tts-voxcpm2');
  assert.equal(report.choices[0].selected,true);
  assert.match(report.choices[0].unavailable,/Unload/);
  await assert.rejects(f.save(report,'preferred=tts-voxcpm2'),/Unload/);
  f.rows[3].loaded=false;
  const current=await f.send('preferred=tts-voxcpm2');
  assert.equal(current.choices[0].unavailable,'');
  await assert.rejects(f.save(current,'preferred=tts-voxcpm2'),/Refresh/);
  assert.deepEqual(f.calls,[]);
});

test('unavailable telemetry blocks new GPU work but still allows an entirely CPU selection',async()=>{
  const f=fixture([...stack(),piper(),model('asr-local','asr',0,{backend:'speech.cpp'})]);
  f.onProbe=()=>{throw Error('private probe failure');};
  const gpu=await f.send('gpuVoiceOnly=1');
  assert.equal(gpu.totalMb,null);
  assert.equal(gpu.budget.freeMb,null);
  assert.equal(gpu.choices[0].ready,false);
  assert.doesNotMatch(JSON.stringify(gpu),/probe failure/);
  await assert.rejects(f.save(gpu,'gpuVoiceOnly=1'),/Refresh/);
  const cpu=await f.send('profile=gaming&speakers=group');
  assert.deepEqual(cpu.models,['asr-local','dialog-qwen3-0.6b-f32','tts-amy']);
  await f.save(cpu,'profile=gaming&speakers=group');
  assert.equal(f.calls.length,1);
});

test('Duplex requests activate exactly one installed voice and reject stale activation',async()=>{
  const f=fixture([speech()],{pipeline:duplex});
  const report=await f.send();
  assert.deepEqual(await f.save(report),{ok:true,started:'duplex-voice'});
  f.rows[0].installed=false;
  await assert.rejects(f.save(report),/Refresh/);
  assert.deepEqual(f.calls,[{id:'duplex-voice'}]);
});

test('explicit CPU devices and a resident CPU fallback are reflected in suggestions',async()=>{
  const rows=runtimeRows([speech(),model('m','s2s',4700,{backend:'moshi'}),stack()[0],
    model('tts-chatterbox-turbo','tts',4096,{loaded:true})],
    {...defaults,voiceDevice:'cpu',speechDevice:'CPU',moshiDevice:'cpu',nemotronDevice:'CPU'});
  assert.deepEqual(rows.map(m=>m.deviceLabel),['CPU','CPU','CPU','CPU']);
  assert.deepEqual(rows.map(m=>m.vramEstimateMb),[0,0,0,0]);
  const f=fixture([...stack().slice(0,2),rows[3]]);
  assert.deepEqual((await f.send('gpuVoiceOnly=1')).choices,[]);
});

test('an unloaded but selected duplex model can be reloaded',async()=>{
  const f=fixture([{...speech(),active:true,loaded:false}],{pipeline:duplex});
  const result=await f.send();
  assert.equal(result.choices[0].selected,false);
  assert.equal((await f.save(result)).started,'duplex-voice');
});

test('runtime metadata covers speech.cpp, Moshi executables, GPU offload and an explicit CPU recognizer',()=>{
  const rows=[speech(),model('m','s2s',4700,{backend:'moshi',tool:'moshi-sts'}),
    model('personaplex','s2s',5999,{backend:'moshi'}),model('asr-gpu','asr',0,{backend:'speech.cpp'}),
    model('redux','asr',0,{backend:'transcribe.cpp'}),...stack(),piper(),model('tts-qwen-1.7b','tts',5120)];
  const normalized=runtimeRows(rows,{...defaults,nemotronDevice:'cpu',asrDevice:'cuda',dialogBackend:()=> 'vulkan',
    languageFor:id=>id==='m'?'en':'de',hasFile:path=>path===join('bin','moshi-sts.exe')});
  assert.deepEqual(normalized.slice(0,4).map(m=>m.runtimeReady),[false,true,false,false]);
  assert.deepEqual(normalized.slice(0,2).map(m=>m.language),['de','en']);
  assert.equal(normalized[3].vramEstimateMb,null);
  assert.equal(normalized[5].vramEstimateMb,0);
  assert.deepEqual(normalized.slice(3).map(m=>m.deviceLabel),['CUDA','CPU','CPU','VULKAN','CUDA','CPU','GPU preferred']);
  assert.equal(rows[3].vramEstimateMb,0);
  assert.equal(rows[5].vramEstimateMb,1800);
});
