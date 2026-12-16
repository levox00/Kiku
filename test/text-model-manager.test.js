import {test} from 'node:test';
import assert from 'node:assert/strict';
import {EventEmitter} from 'node:events';
import {copyFileSync,mkdtempSync,mkdirSync,readFileSync,writeFileSync,rmSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {TextModels} from '../src/models/text-manager.js';
import {DEFAULT_DIALOG_ID,TEXT_MODELS} from '../src/models/text-catalog.js';
import {safeEnv} from '../setup/config.mjs';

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

test('every dialog and brain bundle starts its selected file and reports the launched CPU worker',async t=>{
  for(const model of TEXT_MODELS){
    const {service,calls}=fixture(t);
    service.backend='cpu';
    await service.load(model.id);
    const args=calls[0];
    assert.equal(args[args.indexOf('-m')+1],service.path(model));
    assert.equal(args[args.indexOf('--port')+1],model.role==='dialog'?'8081':'8082');
    assert.equal(args[args.indexOf('-ngl')+1],'0');
    assert.equal(service.running.get(model.role).device,'cpu');
    assert.deepEqual(service.list().filter(m=>m.loaded).map(m=>m.id),[model.id]);
    await service.unload(model.role);
    assert.equal(service.running.size,0);
  }
});

test('Qwen3.5 Abliterated Q6_K is a separate opt-in chat file without standard Q6 MTP flags', async t=>{
  const {service,calls}=fixture(t);
  const model=service.spec('dialog-qwen35-4b-abliterated-q6');
  assert.equal(model.repo,'mradermacher/Huihui-Qwen3.5-4B-abliterated-GGUF');
  assert.equal(model.revision,'9d3aebb998fcf084086a3d1c60c31035fcfbf8e1');
  assert.deepEqual(model.files,[{name:'Huihui-Qwen3.5-4B-abliterated.Q6_K.gguf',size:3464056128,
    sha256:'8deb9dcea61455b5c2ca5523e08c41c5c5d884c6180e4536dd85f6b51c37c7c6'}]);
  assert.equal(model.quantization,'Q6_K');
  assert.equal(model.role,'dialog');
  assert.equal(model.manualSelection,true);
  for (const id of ['dialog-qwen35-4b-q6','dialog-qwen35-heretic']) {
    assert.notEqual(service.path(model),service.path(service.spec(id)));
    assert.notEqual(model.files[0].sha256,service.spec(id).files[0].sha256);
  }
  service.dialogOptions={multiTokenPrediction:true,gpuLayers:26};
  await service.load(model.id);
  assert.equal(calls[0][calls[0].indexOf('-m')+1],service.path(model));
  assert.ok(!calls[0].includes('--spec-type'));
  await service.unload('dialog');
});

test('brain server uses CPU and unloads only its own child',async t=>{
  const {service,calls}=fixture(t);const id='brain-qwen35-2b-q6';
  const r=await service.load(id);assert.equal(r.loaded,true);
  assert.equal(calls[0][calls[0].indexOf('-ngl')+1],'0');
  assert.equal(calls[0][calls[0].indexOf('--port')+1],'8082');
  assert.equal(service.list().find(m=>m.id===id).loaded,true);
  assert.ok((await service.benchmark(id)).completionTokens>0);
  assert.deepEqual((await service.unloadAll()).unloaded,['brain']);
});

test('the first installed dialogue default is the pinned full precision Qwen, separate from Brain',t=>{
  const {service}=fixture(t);
  const available=new Set();
  service.installed=m=>available.has(m.id);
  assert.equal(service.selected.dialog,undefined,'an absent default does not block external servers');
  const model=service.spec(DEFAULT_DIALOG_ID);
  assert.equal(model.role,'dialog');
  assert.equal(model.backend,'llama.cpp');
  assert.equal(model.quantization,'FP32');
  assert.equal(model.repo,'prithivMLmods/Qwen3-0.6B-GGUF');
  assert.match(model.revision,/^[0-9a-f]{40}$/);
  assert.deepEqual(model.files,[{
    name:'Qwen3_0.6B.F32.gguf',size:2390151328,
    sha256:'dbb142fd95e6201c7d859bf7b17b78220ffeb5315552e0cb907523d64c11ce7e',
  }]);
  assert.equal(service.spec('brain-qwen3-0.6b').role,'brain');
  available.add(model.id);
  assert.deepEqual(service.list().filter(m=>m.active).map(m=>m.id),[DEFAULT_DIALOG_ID]);
});

test('prior dialogue installs and explicitly saved choices retain their selection',t=>{
  const {service}=fixture(t);
  const legacy='dialog-qwen35-4b-q6';
  service.installed=m=>m.id===legacy;
  assert.equal(service.selected.dialog,legacy);
  service.installed=()=>true;
  assert.equal(service.selected.dialog,legacy);
  mkdirSync(service.manager.dataDir,{recursive:true});
  const saved={dialog:'dialog-gemma3-4b',brain:'brain-qwen3-0.6b'};
  writeFileSync(service.statePath,JSON.stringify(saved));
  const reopened=new TextModels({root:service.root,manager:service.manager});
  reopened.installed=()=>true;
  assert.deepEqual(reopened.selected,saved);
});

test('the model roster distinguishes downloaded GGUFs from available runtimes without spawning a server',async t=>{
  const {service,calls}=fixture(t);
  const exe=service.runtimePath('cpu');
  rmSync(exe);
  service.probeImpl=async()=>assert.fail('roster refresh must not launch a device probe');
  const row=()=>service.list().find(m=>m.id===DEFAULT_DIALOG_ID);
  assert.equal(row().installed,true);
  assert.equal(row().runtimeReady,false);
  assert.equal(service.list().find(m=>m.id==='dialog-gemma3-4b').runtimeReady,false);
  await assert.rejects(service.load(DEFAULT_DIALOG_ID),/setup\/install-nerve-dialog\.ps1/);
  writeFileSync(exe,'stub');
  assert.equal(row().runtimeReady,true);
  service.backend='vulkan';
  assert.equal(row().runtimeReady,false);
  await assert.rejects(service.load(DEFAULT_DIALOG_ID),/setup\/install-llama-vulkan\.ps1/);
  mkdirSync(join(service.root,'vendor','llama.cpp-vulkan-b13075'),{recursive:true});
  writeFileSync(service.runtimePath('vulkan'),'stub');
  assert.equal(row().runtimeReady,true);
  assert.deepEqual(calls,[]);
});

test('Qwen3 FP32 uses CPU under Auto and honors explicit CUDA or Vulkan offload',async t=>{
  const {service,calls}=fixture(t,{free:0});
  service.manager.gpuProbe=async()=>assert.fail('automatic Qwen3 CPU mode cannot require a GPU');
  const model=()=>service.list().find(m=>m.id===DEFAULT_DIALOG_ID);
  const value=(args,flag)=>args[args.indexOf(flag)+1];
  await service.load(DEFAULT_DIALOG_ID);
  assert.equal(value(calls[0],'-ngl'),'0');
  assert.equal(value(calls[0],'--device'),'none');
  assert.equal(value(calls[0],'--port'),'8081');
  assert.equal(model().vramEstimateMb,0);
  assert.equal(model().loaded,true);
  await service.unload('dialog');
  const vendor=join(service.root,'vendor','llama.cpp-vulkan-b13075');
  mkdirSync(vendor,{recursive:true});
  writeFileSync(join(vendor,'llama-server.exe'),'stub');
  for(const [backend,device] of [['cuda','CUDA0'],['vulkan','Vulkan0']]){
    service.backend=backend;
    service.probeImpl=async()=>({stdout:device+': Test GPU (8192 MiB, 6200 MiB free)'});
    service.dialogOptions.gpuLayers=12;
    await service.load(DEFAULT_DIALOG_ID);
    assert.ok(model().vramEstimateMb>0);
    assert.equal(value(calls.at(-1),'-ngl'),'12');
    assert.equal(value(calls.at(-1),'--device'),device);
    await service.unload('dialog');
  }
});

test('the bundled CPU-only runtime also supports alternative conversations under Auto',async t=>{
  const {service,calls}=fixture(t,{free:0});
  const dir=join(service.root,'vendor','llama.cpp');
  const alternative='dialog-gemma3-4b';
  writeFileSync(join(dir,'kiku-cpu-runtime'),'b13075');
  assert.equal(service.list().find(m=>m.id===alternative).vramEstimateMb,0);
  await service.load(alternative);
  assert.equal(calls[0][calls[0].indexOf('--device')+1],'none');
  await service.unload('dialog');
  service.backend='cuda';
  assert.equal(service.list().find(m=>m.id===alternative).runtimeReady,false);
  service.probeImpl=async()=>({stdout:'Available devices: CPU'});
  await assert.rejects(service.load(alternative),/No cuda device/);
  writeFileSync(join(dir,'ggml-cuda.dll'),'stub');
  assert.equal(service.list().find(m=>m.id===alternative).runtimeReady,true);
  service.backend='auto';
  await assert.rejects(service.load(alternative),/VRAM/);
  assert.equal(calls.length,1);
});

test('Windows setup refuses a partial llama.cpp folder without replacing user files',{
  skip:process.platform!=='win32'||process.arch!=='x64',
},t=>{
  const {service}=fixture(t);
  const folder=join(service.root,'setup');
  mkdirSync(folder);
  const script=join(folder,'install-nerve-dialog.ps1');
  copyFileSync(new URL('../setup/install-nerve-dialog.ps1',import.meta.url),script);
  const result=spawnSync('powershell.exe',['-NoProfile','-NonInteractive','-ExecutionPolicy','Bypass','-File',script],{
    cwd:service.root,encoding:'utf8',timeout:15000,windowsHide:true,env:safeEnv(),
  });
  assert.equal(result.status,1,result.stdout+result.stderr);
  assert.match(result.stderr,/Incomplete llama\.cpp runtime/);
  assert.equal(readFileSync(service.runtimePath(),'utf8'),'stub');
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

test('independent task slots use CPU and unload without overwriting either local choice',async t=>{
  for(const [role,port] of [['task-tools','8096'],['task-brain','8095']]){
    const {service,calls}=fixture(t);
    const saved={...service.selected};
    await service.load('dialog-qwen35-4b-q6',role);
    const args=calls[0];
    assert.equal(args[args.indexOf('--port')+1],port);
    assert.equal(args[args.indexOf('--device')+1],'none');
    assert.deepEqual(service.selected,saved);
    assert.deepEqual((await service.unloadAll()).unloaded,[role]);
  }
});
