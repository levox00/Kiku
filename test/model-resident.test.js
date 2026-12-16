import {test} from 'node:test';
import assert from 'node:assert/strict';
import {EventEmitter} from 'node:events';
import {ResidentModels,parseGpuProcesses} from '../src/model-resident.js';

class Worker extends EventEmitter {
  constructor(pid){super();this.pid=pid;this.exitCode=null;this.signalCode=null;this.kills=0;}
  kill(){this.kills++;this.signalCode='SIGTERM';this.emit('exit',null,'SIGTERM');}
}
const row=(id,role,extra={})=>({id,label:id,component:true,role,active:true,installed:true,vramEstimateMb:0,...extra});
function fixture(){
  const models=[row('asr-test','asr'),row('dialog-test','dialog',{vramEstimateMb:4096}),row('tts-test','tts',{vramEstimateMb:2048}),row('brain-test','brain')];
  const dialog=new Worker(100),brain=new Worker(101),ttsWorker=new Worker(102);
  const manager={activeId:'speech',client:null,switching:false,unload:async()=>{manager.client=null;}};
  const textModels={running:new Map([['dialog',{id:'dialog-test',process:dialog}],['brain',{id:'brain-test',process:brain}]]),async unload(role){const r=this.running.get(role);if(r){r.process.kill();this.running.delete(role);}}};
  const tts={worker:ttsWorker,workerModel:'test',workerDevice:'cuda',stopWorker(){const w=this.worker;this.worker=null;w?.kill();}};
  const asr={device:'cpu',speakers:new Map(),retiring:new Set(),paused:false,async pause(){this.paused=true;return {stopped:0,unconfirmed:0};}};
  const embedding={worker:null,stop(){const w=this.worker;this.worker=null;w?.kill();}};
  const live={lease:{current:null}},cascade={dead:false};let reserved=false,otherBusy=false;
  const instance=new ResidentModels({roster:async()=>({models}),manager,textModels,tts,asr,embedding,live,cascade,pipeline:()=> 'cascade',
    busy:()=>reserved||otherBusy||!!live.lease.current,reserve:()=>{reserved=true;},release:()=>{reserved=false;},gpuProcesses:async()=>new Map([[100,3500],[102,800]])});
  return {instance,models,manager,textModels,tts,dialog,brain,asr,embedding,live,cascade,setBusy:v=>{otherBusy=v;},reserved:()=>reserved};
}
const finish=async x=>{for(let n=0;n<100&&x.status().running;n++)await new Promise(r=>setTimeout(r,1));await new Promise(r=>setImmediate(r));return x.status();};

test('a verified Lab dialogue route needs one voice worker and no extra dialogue process',async()=>{
 const {instance,models,textModels,tts}=fixture();
 const voice=models.find(m=>m.role==='tts');
 Object.assign(voice,{id:'tts-kiku-lab',loaded:true,resources:{labRouting:{dialog:'shared'}}});
 tts.workerModel='kiku-lab';
 await textModels.unload('dialog');
 const dialog=models.find(m=>m.role==='dialog');
 Object.assign(dialog,{id:'lab-shared-dialog',loaded:true,vramEstimateMb:0});
 const view=await instance.snapshot();
 assert.deepEqual(view.requirements.map(m=>m.role),['asr','tts']);
 assert.equal(view.models.filter(m=>m.role==='tts').length,1);
 assert.ok(!view.models.some(m=>m.role==='dialog'));
 voice.resources.labRouting.dialog='fallback';
 assert.deepEqual((await instance.snapshot()).requirements.map(m=>m.role),['asr','dialog','tts']);
});

test('GPU process parser preserves unknown values and sums only real per-PID values',()=>{
 const m=parseGpuProcesses('100, 2048\n101, [N/A]\n100, 128\n200, N/A\n200, 300\n');
 assert.equal(m.get(100),2176);assert.equal(m.get(101),null);assert.equal(m.get(200),null);assert.equal(m.has(999),false);
});
test('inventory distinguishes measured GPU memory, known CPU, on-demand and paused state',async()=>{
 const f=fixture(),v=await f.instance.snapshot();
 assert.equal(v.state,'configured');assert.equal(v.callActive,false);
 assert.deepEqual(v.requirements.map(x=>x.state),['on_demand','loaded','loaded']);
 assert.deepEqual(v.models.map(x=>[x.id,x.memoryMb,x.memorySource]),[['dialog-test',3500,'measured'],['brain-test',0,'cpu'],['tts-test',800,'measured']]);
 f.asr.paused=true;f.live.lease.current={pipeline:'cascade',closed:false};
 const paused=await f.instance.snapshot();assert.equal(paused.state,'paused');assert.equal(paused.requirements[0].state,'paused');assert.ok(paused.models.every(x=>!x.unloadable));
});
test('shared PIDs, unknown devices and missing process readings never invent per-model measurements',async()=>{
 const f=fixture();f.tts.worker.pid=100;let v=await f.instance.snapshot();
 assert.equal(v.models.find(x=>x.id==='dialog-test').memorySource,'unknown');assert.equal(v.models.find(x=>x.id==='tts-test').memoryMb,null);
 f.tts.worker.pid=500;v=await f.instance.snapshot();assert.equal(v.models.find(x=>x.id==='tts-test').memoryMb,null);
});
test('selected but not loaded models report standby without claiming on-demand workers are missing',async()=>{
 const f=fixture();f.dialog.kill();f.textModels.running.delete('dialog');f.tts.worker.kill();f.tts.worker=null;
 let v=await f.instance.snapshot();assert.equal(v.state,'standby');assert.deepEqual(v.requirements.map(x=>x.state),['on_demand','not_loaded','on_demand']);
 f.models[2].configurationIssue='Add a reference';v=await f.instance.snapshot();assert.equal(v.state,'blocked');assert.equal(v.requirements[2].state,'needs_voice');
});
test('single unload is exclusive and affects only the selected owned model',async()=>{
 const f=fixture();const job=f.instance.start('dialog-test');assert.equal(job.running,true);assert.equal(f.reserved(),true);
 assert.throws(()=>f.instance.start('tts-test'),/current operation/);
 const done=await finish(f.instance);assert.equal(done.phase,'done');assert.equal(f.reserved(),false);assert.equal(f.dialog.kills,1);assert.equal(f.brain.kills,0);assert.equal(f.tts.worker.kills,0);
 const v=await f.instance.snapshot();assert.equal(v.requirements[1].state,'not_loaded');assert.equal(v.state,'standby');
});
test('a busy host or competing job blocks unload without touching workers',()=>{
 const f=fixture();f.live.lease.current={pipeline:'cascade'};assert.throws(()=>f.instance.start('dialog-test'),/current operation/);assert.equal(f.dialog.kills,0);
 f.live.lease.current=null;f.setBusy(true);assert.throws(()=>f.instance.start('tts-test'),/current operation/);assert.equal(f.tts.worker.kills,0);
});
test('stale identifiers cannot kill a different or external process',async()=>{
 const f=fixture();f.instance.start('dialog-not-owned');const result=await finish(f.instance);
 assert.equal(result.phase,'error');assert.match(result.error,/no longer loaded/);assert.equal(f.dialog.kills,0);assert.equal(f.tts.worker.kills,0);
});
test('speech-to-speech inventory reflects actual process, model pause and unloaded selection',async()=>{
 const f=fixture(),child=new Worker(900);f.models.push({id:'s2s',label:'S2S',component:false,active:true,installed:true,vramEstimateMb:5000});
 f.manager.activeId='s2s';f.manager.client={p:child};f.instance.pipeline=()=> 'semi-full-duplex';
 let v=await f.instance.snapshot();assert.equal(v.state,'configured');assert.equal(v.requirements[0].state,'loaded');assert.equal(v.models.find(x=>x.id==='s2s').memorySource,'unknown');
 f.live.lease.current={pipeline:'semi-full-duplex',modelPaused:true};v=await f.instance.snapshot();assert.equal(v.state,'paused');
 f.live.lease.current=null;f.manager.client=null;v=await f.instance.snapshot();assert.equal(v.state,'standby');assert.equal(v.requirements[0].state,'not_loaded');
});

test('shared worker cannot be individually unloaded even if a stale client asks',async()=>{
 const f=fixture();f.tts.worker.pid=f.dialog.pid;
 const view=await f.instance.snapshot();assert.equal(view.models.find(x=>x.id==='dialog-test').unloadable,false);
 f.instance.start('dialog-test');const job=await finish(f.instance);assert.equal(job.phase,'error');assert.match(job.error,/shared/);
 assert.equal(f.dialog.kills,0);assert.equal(f.tts.worker.kills,0);
});
test('unidentified ASR workers remain visible instead of disappearing',async()=>{
 const f=fixture(),child=new Worker(123);f.models[0].active=false;f.asr.speakers.set('a',{child});
 const view=await f.instance.snapshot(),entry=view.models.find(x=>x.id==='asr-worker');assert.ok(entry);assert.equal(entry.role,'asr');assert.equal(entry.memorySource,'cpu');
});

test('dialog workers report the launch device, including CPU and unknown backends',async()=>{
  const f=fixture(), rec=f.textModels.running.get('dialog');
  for(const device of [undefined,'cpu','cuda','vulkan','auto']){
    rec.device=device;
    const row=(await f.instance.snapshot()).models.find(x=>x.id===rec.id);
    assert.equal(row.device,device??'unknown');
    if(device==='cpu'){assert.equal(row.memorySource,'cpu');assert.equal(row.memoryMb,0);}
  }
});
test('Redux ASR is CPU even when the ordinary ASR device is GPU',async()=>{
 const f=fixture(),child=new Worker(220);f.asr.backend='transcribe.cpp';f.asr.device='vulkan';f.asr.speakers.set('a',{child});
 const entry=(await f.instance.snapshot()).models.find(x=>x.id==='asr-test');assert.equal(entry.device,'cpu');assert.equal(entry.memorySource,'cpu');assert.equal(entry.memoryMb,0);
});
test('explicit Redux runtime readiness does not depend on the separate speech.cpp executable',async()=>{
 const f=fixture();f.asr.exe='';f.models[0].runtimeReady=true;
 let v=await f.instance.snapshot();assert.equal(v.requirements[0].state,'on_demand');
 f.models[0].runtimeReady=false;v=await f.instance.snapshot();assert.equal(v.requirements[0].state,'missing_runtime');assert.equal(v.state,'blocked');
});

test('separate task processes for the same file have independent unload controls',async()=>{
 const {instance,textModels,dialog}=fixture();
 const worker=new Worker(105);
 textModels.running.set('task-tools',{id:'dialog-test',device:'cpu',process:worker});
 const view=await instance.snapshot();
 const task=view.models.find(m=>m.role==='task-tools');
 assert.match(task.label,/Discord tools/);
 assert.notEqual(task.id,'dialog-test');
 await instance.unload(task.id);
 assert.equal(worker.kills,1);
 assert.equal(dialog.kills,0);
});
