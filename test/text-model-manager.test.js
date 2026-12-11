import {test} from 'node:test';
import assert from 'node:assert/strict';
import {EventEmitter} from 'node:events';
import {mkdtempSync,mkdirSync,writeFileSync,rmSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {TextModels} from '../src/models/text-manager.js';

function fixture(t, { occupied=false, free=12000 }={}) {
  const root=mkdtempSync(join(tmpdir(),'haru-text-'));t.after(()=>rmSync(root,{recursive:true,force:true}));
  mkdirSync(join(root,'vendor','llama.cpp'),{recursive:true});writeFileSync(join(root,'vendor','llama.cpp','llama-server.exe'),'stub');
  const manager={dataDir:join(root,'data'),benchFile:join(root,'data','bench.json'),client:null,vramReserveMb:512,dirFor:m=>join(root,m.dir),gpuProbe:async()=>({free}),benchmarks:async()=>({})};
  let alive=false;const calls=[];
  const spawnImpl=(exe,args)=>{calls.push(args);const p=new EventEmitter();p.exitCode=null;p.signalCode=null;p.stderr=new EventEmitter();p.kill=()=>{alive=false;p.signalCode='SIGTERM';p.emit('exit',null,'SIGTERM');};alive=true;return p;};
  const fetchImpl=async(url)=>url.endsWith('/health')?{ok:occupied||alive}:{ok:true,json:async()=>({choices:[{message:{content:'Cloudy.'}}],usage:{completion_tokens:3}})};
  const service=new TextModels({root,manager,spawnImpl,fetchImpl});service.installed=()=>true;
  return {service,calls};
}

test('brain server uses CPU and unloads only its own child',async t=>{
  const {service,calls}=fixture(t);const id='brain-qwen35-2b-q6';
  const r=await service.load(id);assert.equal(r.loaded,true);
  assert.equal(calls[0][calls[0].indexOf('-ngl')+1],'0');
  assert.equal(calls[0][calls[0].indexOf('--port')+1],'8082');
  assert.equal(service.list().find(m=>m.id===id).loaded,true);
  assert.ok((await service.benchmark(id)).completionTokens>0);
  assert.deepEqual((await service.unloadAll()).unloaded,['brain']);
});
test('the chosen GPU limit applies on the next dialog process, while Brain stays on CPU', async t=>{
  const {service,calls}=fixture(t);
  const layers=args=>args[args.indexOf('-ngl')+1];
  await service.load('dialog-qwen35-4b-q6');
  assert.equal(layers(calls[0]),'99');
  await service.unload('dialog');
  service.dialogOptions.gpuLayers=26;
  await service.load('dialog-qwen35-4b-q6');
  assert.equal(layers(calls[1]),'26');
  assert.equal(calls[1][calls[1].indexOf('-c')+1],'8192');
  await service.unload('dialog');
  await service.load('brain-qwen35-2b-q6');
  assert.equal(layers(calls[2]),'0');
  await service.unloadAll();
});

test('CPU dialog uses its prompt thread preset without GPU memory checks', async t=>{
  const {service,calls}=fixture(t,{free:0});
  service.backend='cpu';
  service.dialogOptions.multiTokenPrediction=true;
  service.probeImpl=async(_exe,args)=>{
    assert.deepEqual(args,['--help']);
    return {stdout:'Standard decoding only'};
  };
  service.manager.gpuProbe=async()=>assert.fail('CPU dialog must not require a GPU probe.');
  await service.load('dialog-qwen35-4b-q6');
  const args=calls[0],value=flag=>args[args.indexOf(flag)+1];
  assert.equal(value('-ngl'),'0');
  assert.equal(value('--device'),'none');
  assert.equal(value('-t'),'2');
  assert.equal(value('-tb'),'4');
  assert.equal(value('--poll'),'0');
  assert.equal(args.includes('--spec-type'),false);
  await service.unload('dialog');
});

test('CPU multi-token prediction keeps both contexts on CPU for the supported Qwen file', async t=>{
  const {service,calls}=fixture(t,{free:0});
  service.backend='cpu';
  service.dialogOptions.multiTokenPrediction=true;
  service.manager.gpuProbe=async()=>assert.fail('CPU dialog must not require a GPU probe.');
  let probes=0;
  service.probeImpl=async(_exe,args)=>{
    probes++;
    assert.deepEqual(args,['--help']);
    return {stdout:'--spec-type draft-mtp --spec-draft-n-max --spec-draft-ngl --poll-draft'};
  };
  await service.load('dialog-qwen35-4b-q6');
  const args=calls[0],value=flag=>args[args.indexOf(flag)+1];
  assert.equal(value('--device'),'none');
  assert.equal(value('-ngl'),'0');
  assert.equal(value('--spec-type'),'draft-mtp');
  assert.equal(value('--spec-draft-n-max'),'2');
  assert.equal(value('--spec-draft-ngl'),'0');
  assert.equal(value('--poll-draft'),'0');

  await service.load('dialog-qwen35-4b-q8');
  assert.equal(calls[1].includes('--spec-type'),false);
  assert.equal(probes,1);
  await service.unload('dialog');
});

test('unmanaged port and insufficient GPU are rejected before spawn',async t=>{
  const a=fixture(t,{occupied:true});await assert.rejects(a.service.load('brain-qwen35-2b-q6'),/external server/);assert.equal(a.calls.length,0);
  const b=fixture(t,{free:1000});await assert.rejects(b.service.load('dialog-qwen35-4b-q6'),/VRAM/);assert.equal(b.calls.length,0);
});

test('explicit partial offload can fit under the catalog estimate while preserving the reserve',async t=>{
  const {service,calls}=fixture(t,{free:6000});
  service.backend='cuda';
  service.dialogOptions.gpuLayers=12;
  const planner=join(service.root,'vendor','llama.cpp','llama-fit-params.exe');
  writeFileSync(planner,'stub');
  let free=2600;
  let plan='CUDA0 1368 110 505\nHost 2421 195 34\n';
  const probes=[];
  service.probeImpl=async(exe,args)=>{
    probes.push({exe,args});
    if(args[0]==='--list-devices')return {stdout:'Available devices:\n  CUDA0: Test GPU (4096 MiB, '+free+' MiB free)\n'};
    return {stdout:plan};
  };
  await service.load('dialog-qwen35-4b-q6');
  assert.equal(probes[1].exe,planner);
  const check=probes[1].args;
  assert.deepEqual(check.slice(-2),['--fit-print','on']);
  assert.deepEqual(check.slice(0,-2),calls[0].slice(0,calls[0].indexOf('--host')));
  await service.unload('dialog');

  free=2497;
  await assert.rejects(service.load('dialog-qwen35-4b-q6'),/VRAM/);
  assert.equal(calls.length,1);
  free=2600;
  plan='Host 1368 110 505\n';
  await assert.rejects(service.load('dialog-qwen35-4b-q6'),/VRAM/);
  assert.equal(calls.length,1);
});

test('multi-token prediction uses the verified CUDA profile and reserves space for the draft context',async t=>{
  const {service,calls}=fixture(t);
  service.backend='cuda';
  Object.assign(service.dialogOptions,{gpuLayers:26,multiTokenPrediction:true});
  writeFileSync(join(service.root,'vendor','llama.cpp','llama-fit-params.exe'),'stub');
  let free=3900;
  service.probeImpl=async(_exe,args)=>{
    assert.equal(args.includes('--spec-type'),false);
    return args[0]==='--list-devices' ? {stdout:`CUDA0: Test GPU (8192 MiB, ${free} MiB free)`} : {stdout:'CUDA0 2880 110 110\n'};
  };
  await service.load('dialog-qwen35-4b-q6');
  const spec=args=>args.includes('--spec-type');
  assert.deepEqual(calls[0].slice(calls[0].indexOf('--spec-type'),calls[0].indexOf('--host')),
    ['--spec-type','draft-mtp','--spec-draft-n-max','2']);
  await service.unload('dialog');

  free=3840;
  await service.load('dialog-qwen35-4b-q6');
  assert.equal(spec(calls[1]),false);
  await service.unload('dialog');

  free=6500;
  service.dialogOptions.gpuLayers=22;
  await service.load('dialog-qwen35-4b-q6');
  assert.equal(spec(calls[2]),false);
  await service.unloadAll();
});

test('replacing a dialog model checks free memory after the old model unloads',async t=>{
  const {service,calls}=fixture(t);
  service.backend='cuda';
  service.probeImpl=async()=>({stdout:'CUDA0: Test GPU (8192 MiB, '+
    (service.running.has('dialog')?500:7000)+' MiB free)\n'});
  await service.load('dialog-qwen35-4b-q6');
  await service.load('dialog-qwen35-4b-q8');
  assert.equal(calls.length,2);
  await service.unload('dialog');
});

test('community variants have pinned and independently verifiable downloads',async()=>{
 const {TEXT_MODELS}=await import('../src/models/text-catalog.js');
 const ids=['dialog-gemma3-4b-heretic-q8','dialog-gemma3-4b-heretic-q4','dialog-qwen3-4b-heretic-q6','dialog-qwen3-4b-heretic-q4','dialog-qwen35-9b-heretic-q4'];
 for(const id of ids){const m=TEXT_MODELS.find(x=>x.id===id);assert.ok(m,id);assert.match(m.revision,/^[0-9a-f]{40}$/);assert.match(m.files[0].sha256,/^[0-9a-f]{64}$/);assert.ok(m.files[0].size>0);assert.equal(m.support.status,'experimental');}
 assert.notEqual(TEXT_MODELS.find(x=>x.id===ids[0]).files[0].name,TEXT_MODELS.find(x=>x.id===ids[1]).files[0].name);
});

test('explicit Vulkan backend requires its device and passes it only to dialog', async t=>{
  const {service,calls}=fixture(t);
  const vendor=join(service.root,'vendor','llama.cpp-vulkan-b13075');
  mkdirSync(vendor,{recursive:true});
  writeFileSync(join(vendor,'llama-server.exe'),'stub');
  service.backend='vulkan';
  service.probeImpl=async()=>({stdout:'Available devices:\n  Vulkan0: test GPU'});
  await service.load('dialog-qwen35-4b-q6');
  assert.equal(calls[0][calls[0].indexOf('--device')+1],'Vulkan0');
  await service.unload('dialog');
  await service.load('brain-qwen35-2b-q6');
  assert.equal(calls[1].includes('--device'),false);
  assert.equal(calls[1][calls[1].indexOf('-ngl')+1],'0');
  await service.unload('brain');
  service.probeImpl=async()=>({stdout:'Available devices:\n  CPU'});
  await assert.rejects(service.load('dialog-qwen35-4b-q6'),/No vulkan device/);
  assert.equal(calls.length,2);
});
