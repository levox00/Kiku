import {test} from 'node:test';
import assert from 'node:assert/strict';
import {EventEmitter} from 'node:events';
import {Cascade} from '../src/cascade.js';
import {LiveModelChanges} from '../src/live-model-changes.js';
import {ResidentModels} from '../src/model-resident.js';
import {createModelUnloader} from '../src/model-unload.js';
import {ModelJobs} from '../src/model-jobs.js';

function fixture(){
  const events=[];
  const child=Object.assign(new EventEmitter(),{pid:199,exitCode:null,signalCode:null});
  const s={closed:false,pipeline:'cascade',state:'Listening (cascade)',mics:new Map([['owner',{}]]),
    connection:{},output:{clear(){events.push('clear');}}};
  const live={lease:{current:s}};
  const cascade=new Cascade({log:()=>{}});
  cascade.beginSession({sessionId:'same',ownerId:'owner'});
  cascade.history.push({role:'user',content:'Preserve this turn.'});
  const asr={paused:false,async pause(){events.push('pause ASR');this.paused=true;return {stopped:1};},
    resume(){events.push('resume ASR');this.paused=false;return true;}};
  const asrModels={validate(){},async load(id){events.push('select '+id);asr.model=id;}};
  const tts={worker:child,workerModel:'one',configurationIssue:()=>'',stopWorker(){
    events.push('stop voice');child.signalCode='SIGTERM';child.emit('exit');this.worker=null;
  }};
  const textModels={selected:{dialog:'dialog-old'},running:new Map([['dialog',{id:'dialog-old'}]]),
    async load(id){this.running.delete('dialog');events.push('load '+id);
      if(id==='bad')throw new Error('Insufficient memory.');
      this.running.set('dialog',{id});this.selected.dialog=id;},
    async unloadAll(){this.running.clear();return {unloaded:['dialog'],warnings:[]};}};
  const changes=new LiveModelChanges({live,cascade,tts,textModels,asr,asrModels});
  const roster=async()=>({models:['asr','dialog','tts'].map(role=>({id:role+'-one',role,component:true,installed:true,active:true}))});
  let busy=false;
  const resident=new ResidentModels({live,cascade,asr,textModels,tts,changes,roster,gpuProcesses:async()=>new Map(),
    busy:()=>busy,reserve:()=>{busy=true;},release:()=>{busy=false;},pipeline:()=>s.pipeline});
  return {s,live,cascade,changes,resident,events,asr,asrModels,tts,textModels};
}
async function settled(job){
  for(let i=0;i<100 && job.status().running;i++)await new Promise(r=>setTimeout(r,2));
  assert.equal(job.status().running,false);
  return job.status();
}
test('offload and resume a voice in a connected call without losing conversation history',async()=>{
  const f=fixture(),connection=f.s.connection;
  const turn=f.cascade.active={controller:new AbortController()};
  assert.equal((await f.resident.snapshot()).models[0].unloadable,true);
  f.resident.start('tts-one');
  assert.throws(()=>f.resident.start('tts-one'),/current operation/);
  assert.equal((await settled(f.resident)).phase,'done');
  assert.equal(turn.controller.signal.aborted,true);
  assert.equal(f.cascade.enabled,false);
  assert.equal(f.s.connection,connection);
  assert.deepEqual(f.events,['clear','stop voice']);
  const v=await f.resident.snapshot();
  assert.deepEqual(v.pausedRoles,['tts']);
  assert.equal(v.canResume,true);
  assert.equal(v.requirements[2].state,'paused');
  f.resident.resume();
  assert.equal((await settled(f.resident)).phase,'done');
  assert.equal(f.cascade.enabled,true);
  assert.equal(f.cascade.history[0].content,'Preserve this turn.');
  assert.equal(f.live.lease.current,f.s);
  assert.equal(f.s.modelPaused,false);
});
test('unload all supports partial replacement and one-click resume of remaining roles',async()=>{
  const f=fixture();
  const job=createModelUnloader({...f,manager:{client:null},probePort:async()=>false,unloadServers:async()=>({})});
  job.start();assert.deepEqual((await settled(job)).warnings,['Call connected. Resume models in Loaded models.']);
  assert.equal(f.cascade.enabled,false);
  await f.changes.selectVoice(f.s,()=>{f.tts.workerModel='two';});
  assert.deepEqual([...f.s.pausedRoles],['asr','dialog']);
  await f.changes.selectDialog(f.s,'dialog-replacement');
  assert.deepEqual([...f.s.pausedRoles],['asr']);
  assert.equal(f.cascade.enabled,false);
  await f.changes.resume(f.s);
  assert.equal(f.cascade.enabled,true);
  assert.equal(f.asr.paused,false);
  assert.equal(f.textModels.selected.dialog,'dialog-replacement');
});
test('dialog load failure restores the old model or leaves a resumable pause',async()=>{
  const f=fixture();
  await assert.rejects(f.changes.selectDialog(f.s,'bad'),/Insufficient/);
  assert.equal(f.textModels.running.get('dialog').id,'dialog-old');
  assert.equal(f.cascade.enabled,true);
  f.textModels.load=async()=>{f.textModels.running.clear();throw new Error('Failed twice');};
  await assert.rejects(f.changes.selectDialog(f.s,'bad'),/recovery failed/);
  assert.equal(f.cascade.enabled,false);
  assert.equal(f.s.closed,false);
  assert.deepEqual([...f.s.pausedRoles],['dialog']);
});
test('ASR retires all speakers before replacement and preserves the multi-speaker boundary',async()=>{
  const f=fixture();
  f.s.mics.set('guest',{});
  await assert.rejects(f.changes.selectAsr(f.s,{id:'native',backend:'nemotron-stream'}),/one microphone/);
  assert.deepEqual(f.events,[]);
  await f.changes.selectAsr(f.s,{id:'parakeet',backend:'speech.cpp'});
  assert.deepEqual(f.events,['clear','pause ASR','select parakeet','resume ASR']);
  assert.equal(f.s.mics.size,2);
  f.asr.pause=async()=>({unconfirmed:1});
  f.asr.resume=()=>false;
  await assert.rejects(f.changes.selectAsr(f.s,{id:'other'}),/still stopping/);
  assert.equal(f.asr.model,'parakeet');
  assert.equal(f.s.modelPaused,true);
});
test('a late selection cannot mutate a new call or race a second switch',async()=>{
  const f=fixture();
  let release;
  f.cascade.drain=()=>new Promise(r=>{release=r;});
  const update=f.changes.selectDialog(f.s,'new');
  await assert.rejects(f.changes.selectDialog(f.s,'other'),/operation/);
  f.s.closed=true;
  f.live.lease.current={pipeline:'cascade'};
  f.cascade.beginSession({sessionId:'replacement'});
  release();
  await assert.rejects(update,/connected call/);
  assert.equal(f.cascade.enabled,true);
  assert.deepEqual(f.events,['clear']);
  assert.equal(f.cascade.sessionId,'replacement');
});
test('a duplex worker is stopped through its bridge, not through the cascade',async()=>{
  const f=fixture();
  f.s.pipeline='semi-full-duplex';
  f.live.pauseModel=async run=>{f.events.push('bridge');await run();};
  await f.changes.offload(f.s,'speech-to-speech',()=>f.events.push('stop'));
  assert.deepEqual(f.events,['bridge','stop']);
  await assert.rejects(f.changes.selectDialog(f.s,'dialog-next'),/local Cascade/);
});
test('live loading remains separate from benchmarks and guarded tests',async()=>{
  const f=fixture();
  const model={id:'dialog-two',role:'dialog',support:{status:'supported'}};
  const jobs=new ModelJobs({manager:{catalog:[]},extraModels:[model],isBusy:action=>action!=='load',
    loadExtra:m=>f.changes.selectDialog(f.s,m.id)});
  jobs.start('load',model.id);
  assert.equal((await settled(jobs)).phase,'done');
  assert.equal(f.textModels.selected.dialog,model.id);
  assert.throws(()=>jobs.start('benchmark',model.id),/End the call/);
});
