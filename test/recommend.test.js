import {test} from 'node:test';
import assert from 'node:assert/strict';
import {recommend} from '../src/recommend.js';

const s2s=(id,{vram=5000,languages=['en'],german=false,status='supported'}={})=>({id,label:id,vramEstimateMb:vram,languages,capabilities:{fullDuplex:true,german},pipelines:['semi-full-duplex'],support:{status}});
const part=(id,role,vram)=>({id,label:id,role,vramEstimateMb:vram,pipelines:['cascade'],capabilities:{},support:{status:'supported'}});
const gpu12={total:12227,used:1400,free:10827};
const gpuSmall={total:4096,used:600,free:3496};

test('semi-full-duplex picks the best installed model that fits, preferring German for de', () => {
  const catalog=[s2s('haru-q8',{vram:9200,languages:['de','en'],german:true}),s2s('moshika',{vram:5300,languages:['en']})];
  const r=recommend({gpu:gpu12,catalog,installed:['haru-q8','moshika'],pipeline:'semi-full-duplex',language:'de'});
  assert.equal(r.kind,'single');
  assert.deepEqual(r.models,['haru-q8']);
  assert.equal(r.vramEstimateMb,9200);
  assert.match(r.why,/German-capable/);
  const en=recommend({gpu:gpu12,catalog,installed:['haru-q8','moshika'],pipeline:'semi-full-duplex',language:'en'});
  assert.deepEqual(en.models,['haru-q8']);
});

test('never recommends a blocked model or one that exceeds free VRAM', () => {
  const catalog=[s2s('blocked',{vram:1000,status:'blocked'}),s2s('huge',{vram:20000,languages:['de'],german:true})];
  const r=recommend({gpu:gpu12,catalog,installed:['blocked','huge'],pipeline:'semi-full-duplex',language:'de'});
  assert.deepEqual(r.models,[]);
  assert.match(r.why,/does not fit|No usable/);
});

test('a small GPU falls back to the smaller model', () => {
  const catalog=[s2s('big',{vram:9200}),s2s('small',{vram:3000})];
  const r=recommend({gpu:gpuSmall,catalog,installed:['big','small'],pipeline:'semi-full-duplex'});
  assert.deepEqual(r.models,['small']);
});

test('cascade picks ASR + dialog + TTS, not the background brain builder', () => {
  const catalog=[part('asr','asr',800),part('dialog','dialog',6000),part('builder','brain',2400),part('tts','tts',2000),part('tts-big','tts',9000)];
  const r=recommend({gpu:gpu12,catalog,installed:['asr','dialog','tts'],pipeline:'cascade'});
  assert.equal(r.kind,'cascade');
  assert.deepEqual(r.models,['asr','dialog','tts']);
  assert.equal(r.vramEstimateMb,8800);
  assert.ok(!r.models.includes('builder'),'the background brain builder is not a conversational layer');
  assert.match(r.why,/ASR asr \+ dialog dialog \+ TTS tts/);
});

test('already-loaded components are not counted twice against free VRAM', () => {
  const catalog=[
    part('asr','asr',800),
    {...part('dialog','dialog',6000),loaded:true},
    {...part('tts','tts',500),loaded:true},
  ];
  const r=recommend({gpu:{total:12227,used:11427,free:800},catalog,installed:['asr','dialog','tts'],pipeline:'cascade'});
  assert.deepEqual(r.models,['asr','dialog','tts']);
  assert.equal(r.vramEstimateMb,800,'only the unloaded ASR still needs VRAM');
  assert.match(r.why,/2 of 3 components are already loaded/);
  const allLoaded=catalog.map((m)=>({...m,loaded:true}));
  const none=recommend({gpu:{total:12227,free:0},catalog:allLoaded,pipeline:'cascade'});
  assert.equal(none.vramEstimateMb,0);
  assert.match(none.why,/already loaded and need no extra VRAM/);
});

test('a loaded single model fits even when its full size exceeds free VRAM', () => {
  const catalog=[{...s2s('big',{vram:9200}),loaded:true}];
  const r=recommend({gpu:{total:12227,free:500},catalog,pipeline:'semi-full-duplex'});
  assert.deepEqual(r.models,['big']);
  assert.equal(r.vramEstimateMb,0);
  assert.match(r.why,/already loaded/);
});

test('cascade explains a missing component or a GPU that cannot hold all three', () => {
  const complete=[part('asr','asr',800),part('dialog','dialog',6000),part('tts','tts',2000)];
  const small=recommend({gpu:gpuSmall,catalog:complete,installed:[],pipeline:'cascade'});
  assert.deepEqual(small.models,[]);
  assert.match(small.why,/free VRAM|fits/);
  const missing=recommend({gpu:gpu12,catalog:[part('asr','asr',800)],pipeline:'cascade'});
  assert.deepEqual(missing.models,[]);
  assert.match(missing.why,/dialog or TTS/);
});

test('an unknown pipeline is rejected with the valid names', () => {
  const r=recommend({gpu:gpu12,catalog:[],pipeline:'turbo'});
  assert.deepEqual(r.models,[]);
  assert.match(r.why,/semi-full-duplex or cascade/);
});

test('a preferred model anchors the cascade and active choices guide the rest', () => {
  const catalog=[part('asr','asr',0),part('dialog-a','dialog',5000),{...part('dialog-b','dialog',4000),active:true},part('tts-a','tts',2000),{...part('tts-b','tts',1000),active:true}];
  const initial=recommend({gpu:gpu12,catalog,installed:catalog.map(m=>m.id),pipeline:'cascade'});
  assert.deepEqual(initial.models,['asr','dialog-b','tts-b']);
  const changed=recommend({gpu:gpu12,catalog,installed:catalog.map(m=>m.id),pipeline:'cascade',preferred:'dialog-a'});
  assert.deepEqual(changed.models,['asr','dialog-a','tts-b']);
  assert.match(changed.why,/Based on your choice of dialog-a/);
});

test('an unsuitable preferred model never silently changes to a different one', () => {
  const catalog=[part('asr','asr',0),part('dialog-small','dialog',3000),part('dialog-big','dialog',9000),part('tts','tts',2000)];
  const r=recommend({gpu:gpu12,catalog,pipeline:'cascade',preferred:'dialog-big',reserveMb:512});
  assert.deepEqual(r.models,[]);
  assert.match(r.why,/free VRAM|fits/);
  const missing=recommend({gpu:gpu12,catalog,pipeline:'cascade',preferred:'dialog-missing'});
  assert.deepEqual(missing.models,[]);
  assert.match(missing.why,/not currently usable/);
});

test('recommendations exclude models whose runtime is missing and honor the VRAM reserve', () => {
  const catalog=[part('asr','asr',0),{...part('dialog','dialog',7000),runtimeReady:false},part('tts','tts',2000)];
  const absent=recommend({gpu:gpu12,catalog,pipeline:'cascade'});
  assert.deepEqual(absent.models,[]);
  const fixed=catalog.map(m=>m.id==='dialog'?{...m,runtimeReady:true}:m);
  const reserved=recommend({gpu:gpu12,catalog:fixed,pipeline:'cascade',reserveMb:2000});
  assert.deepEqual(reserved.models,[]);
  const fits=recommend({gpu:gpu12,catalog:fixed,pipeline:'cascade',reserveMb:512});
  assert.deepEqual(fits.models,['asr','dialog','tts']);
});

test('unknown GPU memory does not claim that a cascade fits', () => {
  const catalog=[part('asr','asr',0),part('dialog','dialog',5000),part('tts','tts',2000)];
  const r=recommend({gpu:null,catalog,pipeline:'cascade'});
  assert.deepEqual(r.models,['asr','dialog','tts']);
  assert.match(r.why,/unknown, so fit cannot be confirmed/);
});

const installed = (...rows) => rows.map(m => ({...m, installed:true}));
const basic = installed(part('listen','asr',0), part('think','dialog',0), part('speak','tts',0));
const native = {...part('asr-nemotron35-stream','asr',1800), backend:'nemotron-stream', capabilities:{streaming:true}};
const vox = {...part('tts-voxcpm2','tts',6656), capabilities:{voiceDesign:true, voiceCloning:true, streaming:true}};
const cascade = (catalog, options = {}) => recommend({catalog, pipeline:'cascade', gpu:gpu12, ...options});

test('the real catalog does not mistake an ASR sidecar, memory model or download-only endpoint for duplex', async () => {
  const {ASR_MODELS} = await import('../src/models/asr-catalog.js');
  const {CATALOG} = await import('../src/models/catalog.js');
  const r = recommend({gpu:gpu12, language:'de', installedOnly:true,
    catalog:installed(...ASR_MODELS, ...CATALOG, {...s2s('brain'),role:'brain'},
      {...s2s('manual',{languages:['de'],status:'download-only'}),active:true})});
  assert.deepEqual(r.choices.map(c=>c.models), [['haru-q6']]);
  assert.equal(r.choices[0].parts[0].role, 's2s');
  assert.equal(r.choices[0].ready,true);
  assert.deepEqual(recommend({gpu:gpu12,language:'de',catalog:[s2s('only-English')]}).models,[]);
  assert.deepEqual(recommend({gpu:gpuSmall,catalog:[s2s('tooBig'),s2s('other',{vram:2100})],preferred:'tooBig'}).models,[]);
});

test('Auto finds a shared language, honors per-model overrides and values a bilingual stack', () => {
  const both = basic.map(m=>({...m,languages:['en','de']}));
  const en = {...both[2],id:'english',language:'en'};
  const de = {...both[1],id:'german',language:'de'};
  const mismatch = cascade([both[0],de,en],{language:'auto'});
  assert.deepEqual(mismatch.choices,[]);
  assert.match(mismatch.why,/shared language/);
  const bilingual = cascade([en,...both],{language:'auto'});
  assert.deepEqual(bilingual.models,['listen','think','speak']);
  assert.deepEqual(bilingual.choices[0].languages.sort(),['de','en']);
  assert.deepEqual(cascade([both[0],de,en],{language:'de'}).models,[]);
  assert.deepEqual(cascade([both[0],de,both[2]],{language:'auto'}).choices[0].languages,['de']);
});

test('voice and group constraints keep a pin strict and explain an incompatible setup', () => {
  const design = {...part('design','tts',2000),capabilities:{voiceDesign:true}};
  const clone = {...part('clone','tts',2200),capabilities:{voiceCloning:true}};
  const catalog = installed(...basic, native, design, clone, vox);
  const group = cascade(catalog,{speakers:'group',voiceMode:'both'});
  assert.deepEqual(group.models,['listen','think','tts-voxcpm2']);
  assert.equal(group.choices.length,1);
  assert.match(group.choices[0].parts.at(-1).detail,/Voice Design.*Reference/);
  const pinned = cascade(catalog,{preferred:native.id,speakers:'group'});
  assert.deepEqual(pinned.models,[]);
  assert.match(pinned.blockers.join(' '),/Parakeet/);
  assert.ok(cascade(catalog,{voiceMode:'design'}).choices.every(c=>[design.id,vox.id].includes(c.models.at(-1))));
  assert.ok(cascade(catalog,{voiceMode:'reference'}).choices.every(c=>[clone.id,vox.id].includes(c.models.at(-1))));
  assert.deepEqual(cascade(basic,{gpuVoiceOnly:true}).models,[]);
  assert.deepEqual(cascade(catalog,{gpuVoiceOnly:true,preferred:'speak'}).models,[]);
});

test('reserve accounts for native CUDA startup and the active voice, while CPU ASR costs zero', () => {
  const catalog = installed(native,basic[1],vox);
  const limit = 2350 + 6656 + 512;
  const r = cascade(catalog,{gpu:{free:limit},reserveMb:512});
  assert.equal(r.choices[0].remainingMb,0);
  assert.equal(r.vramEstimateMb,9006);
  assert.deepEqual(r.choices[0].parts.map(p=>p.extraMb),[2350,0,6656]);
  const tight = cascade(catalog,{gpu:{free:limit-3},reserveMb:512});
  assert.deepEqual(tight.choices,[]);
  assert.match(tight.why,/3 MiB/);
  assert.equal(tight.stats.considered,1);
  assert.equal(tight.stats.fitting,0);
  const cpu = cascade([{...catalog[0],vramEstimateMb:0},...catalog.slice(1)]);
  assert.equal(cpu.vramEstimateMb,6656);
  const loaded = cascade(catalog.map(m=>({...m,loaded:true,active:true})), {gpu:{free:512},reserveMb:512});
  assert.equal(loaded.choices[0].selected,true);
  assert.equal(loaded.choices[0].remainingMb,0);
  assert.equal(loaded.vramEstimateMb,0);
});

test('Gaming reserves headroom under load without silently reducing a larger configured reserve', () => {
  const catalog = installed(...basic.map(m=>({...m,active:true})),vox,native);
  const busy = cascade(catalog,{profile:'gaming',gpu:{...gpu12,util:95}});
  assert.equal(busy.budget.utilization,95);
  assert.equal(busy.budget.pressure,true);
  assert.equal(busy.budget.reserveMb,3072);
  assert.deepEqual(busy.models,basic.map(m=>m.id));
  assert.equal(cascade(catalog,{profile:'gaming',gpu:{...gpu12,util:22}}).budget.reserveMb,2048);
  assert.equal(cascade(catalog,{profile:'gaming',reserveMb:4096}).budget.reserveMb,4096);
  assert.equal(cascade(catalog,{profile:'voice'}).models.at(-1),vox.id);
  assert.equal(cascade(catalog,{profile:'balanced'}).choices[0].selected,true);
  const newSetup = cascade(installed(...basic,native,vox));
  assert.deepEqual(newSetup.models,[native.id,'think',vox.id]);
});

test('Responsive uses real measurements in the right direction and never returns private benchmark data', () => {
  const slow = basic.map(m=>({...m,active:true,benchmark:{rtf:2,tokensPerSecond:3,firstAudioMs:2100}}));
  const fast = basic.map(m=>({...m,id:m.id+'-fast',benchmark:{rtf:0.14,tokensPerSecond:60,firstAudioMs:200,
    transcript:'DO NOT TRANSMIT',path:'DO NOT TRANSMIT'}}));
  const catalog = [...slow,...fast];
  const r = cascade(catalog,{profile:'responsive'});
  assert.deepEqual(r.models,fast.map(m=>m.id));
  assert.equal(r.choices[0].benchmarkCount,3);
  assert.match(r.choices[0].parts[0].detail,/RTF 0.14/);
  assert.match(r.choices[0].parts[1].detail,/60.0 tok\/s/);
  assert.match(r.choices[0].parts[2].detail,/200 ms first audio/);
  assert.doesNotMatch(JSON.stringify(r),/DO NOT TRANSMIT/);
  assert.deepEqual(cascade(catalog).models,slow.map(m=>m.id));
  assert.equal(r.choices.length,3);
  assert.equal(new Set(r.choices.map(c=>c.models.join(','))).size,3);
  assert.ok(r.choices.every(c=>c.why.length<=165));
  assert.deepEqual(cascade(catalog,{profile:'responsive'}),r);
  const unavailable = cascade(basic.map(m=>({...m,benchmark:{rtf:-1,tokensPerSecond:Infinity,firstAudioMs:0}})),{profile:'responsive'});
  assert.equal(unavailable.choices[0].benchmarkCount,0);
  assert.match(unavailable.choices[0].why,/No speed tests/);
});

test('a fast file transcription alone does not outrank a live streaming recognizer',()=>{
  const batch={...basic[0],benchmark:{rtf:0.01}};
  const r=cascade(installed(batch,native,...basic.slice(1)),{profile:'responsive'});
  assert.equal(r.models[0],native.id);
  assert.equal(r.choices[1].parts[0].id,batch.id);
});

test('absent estimates, invalid telemetry and blocked runtimes cannot authorize a GPU stack', () => {
  for (const free of [undefined, null, NaN, -1, 20000, Infinity]) {
    const r = cascade(installed(...basic.slice(0,2),vox),{gpu:{...gpu12,free}});
    assert.equal(r.budget.freeMb,null);
    assert.equal(r.choices[0].remainingMb,null);
    assert.equal(r.choices[0].ready,false);
    assert.match(r.blockers.join(' '),/unknown/);
  }
  assert.equal(cascade(basic,{gpu:null}).choices[0].ready,true);
  for(const estimate of [undefined,null,NaN,-1]){
    const r = cascade([...basic.slice(0,2),{...basic[2],vramEstimateMb:estimate}]);
    assert.equal(r.choices[0].ready,false);
    assert.equal(r.choices[0].vramEstimateMb,null);
    assert.equal(r.choices[0].parts[2].extraMb,null);
    assert.equal(r.stats.fitting,0);
  }
  const missing = cascade([...basic.slice(0,2),{...basic[2],runtimeReady:false}]);
  assert.deepEqual(missing.choices,[]);
  assert.match(missing.blockers[0],/runtime/);
});

test('ready stacks outrank downloads and incomplete presets, even with Voice priority', () => {
  const catalog = [...basic, {...vox,installed:true,configurationIssue:'Add a reference WAV.'},
    {...part('download','tts',3300),installed:false,capabilities:{voiceCloning:true}}];
  const r = cascade(catalog,{profile:'voice'});
  assert.deepEqual(r.models,basic.map(m=>m.id));
  assert.ok(r.choices[0].ready);
  assert.ok(r.choices.slice(1).every(c=>!c.ready));
  const local = cascade(catalog,{installedOnly:true});
  assert.ok(local.choices.every(c=>!c.models.includes('download')));
  const pin = cascade(catalog,{preferred:vox.id});
  assert.equal(pin.choices[0].ready,false);
  assert.match(pin.blockers[0],/Voices/);
  assert.equal(cascade(catalog,{preferred:'download',installedOnly:true}).choices.length,0);
});

test('a similarly ranked third choice offers a different component, without ignoring a pin',()=>{
  const catalog=installed(...basic.slice(0,2),part('listen2','asr',0),
    part('voice1','tts',0),part('voice2','tts',0),part('voice3','tts',0));
  const result=cascade(catalog);
  assert.equal(result.choices[0].models[0],'listen');
  assert.equal(result.choices[2].models[0],'listen2');
  assert.ok(cascade(catalog,{preferred:'listen'}).choices.every(c=>c.models[0]==='listen'));
});

test('a group request uses Parakeet v3 on a tie, and installed filters remain authoritative',()=>{
  const catalog=installed(part('asr-legacy','asr',0),part('asr-parakeet-v3','asr',0),...basic.slice(1));
  assert.equal(cascade(catalog,{speakers:'group'}).models[0],'asr-parakeet-v3');
  const local=cascade(catalog,{installedOnly:true,installed:new Set(['asr-legacy','think','speak'])});
  assert.deepEqual(local.models,['asr-legacy','think','speak']);
  const none=cascade(catalog,{installedOnly:true,installed:m=>m.role!=='dialog'});
  assert.deepEqual(none.models,[]);
  assert.match(none.why,/Install/);
});
