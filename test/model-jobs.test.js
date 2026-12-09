import { test } from 'node:test';
import assert from 'node:assert/strict';
import { ModelJobs } from '../src/model-jobs.js';

const tick = () => new Promise(resolve => setImmediate(resolve));
test('model downloads run asynchronously, expose progress and reject concurrent actions', async () => {
  let finish;
  const manager = {catalog:[{id:'p',label:'PersonaPlex',support:{status:'supported'}}],switching:false,
    install:async(id,{onProgress})=>{onProgress({phase:'download',percent:0.25});await new Promise(r=>finish=r);return {installed:true};}};
  const jobs=new ModelJobs({manager,benchmark:async()=>({rtf:1})});
  assert.equal(jobs.start('download','p').running,true);
  assert.throws(()=>jobs.start('download','p'),/Another/);
  await tick();
  assert.equal(jobs.status().percent,0.25);
  finish();await tick();
  assert.equal(jobs.status().phase,'done');
});
test('benchmark requires loaded model, respects busy state and reports real failures', async () => {
  const manager={catalog:[{id:'m',label:'Model',support:{status:'experimental'}},{id:'x',label:'blocked',support:{status:'blocked',reason:'No runtime'}}],activeId:'m',client:null,switching:false};
  let busy=false;
  const jobs=new ModelJobs({manager,isBusy:()=>busy,benchmark:async()=>{throw new Error('test failure');}});
  assert.throws(()=>jobs.start('download','x'),/No runtime/);
  assert.throws(()=>jobs.start('benchmark','m'),/Load/);
  manager.client={};busy=true;
  assert.throws(()=>jobs.start('benchmark','m'),/End the call/);
  busy=false;jobs.start('benchmark','m');await tick();
  assert.equal(jobs.status().phase,'error');
  assert.match(jobs.status().error,/test failure/);
});
