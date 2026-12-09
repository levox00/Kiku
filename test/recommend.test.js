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
