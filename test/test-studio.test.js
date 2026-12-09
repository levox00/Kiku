import {test} from 'node:test';
import assert from 'node:assert/strict';
import {TestStudio} from '../src/test-studio.js';
import {ModelJobs} from '../src/model-jobs.js';

const wait=async studio=>{for(let i=0;i<100&&studio.status().running;i++)await new Promise(r=>setTimeout(r,1));return studio.status();};
test('test studio connects actual transcript to dialog and reply to voice, measuring each stage',async()=>{
  let time=0,reserved=false,received='';const calls=[];
  const studio=new TestStudio({isBusy:()=>false,now:()=>time,reserve:()=>{reserved=true;},release:()=>{reserved=false;},
    prepare:async ids=>{assert.equal(ids.asrId,'asr-a');time=10000;},
    transcribe:async()=>{calls.push('asr');time+=500;return {audioSec:3,transcript:'How are you?'};},
    reply:async text=>{calls.push('dialog');assert.equal(text,'How are you?');time+=1000;return 'Fine, thanks.';},
    synthesize:async function*(text){received=text;calls.push('tts');time+=200;yield Buffer.alloc(24000);time+=300;yield Buffer.alloc(24000);}
  });
  const started=studio.start({asrId:'asr-a',dialogId:'dialog-b',ttsId:'tts-c'});
  assert.equal(started.phase,'preparing');assert.equal(reserved,true);assert.throws(()=>studio.start({}),/before the test/);
  const s=await wait(studio);await new Promise(r=>setImmediate(r));
  assert.deepEqual(calls,['asr','dialog','tts']);assert.equal(received,'Fine, thanks.');assert.equal(reserved,false);assert.equal(s.phase,'done');
  assert.deepEqual(s.result,{inputAudioSec:3,asrSec:.5,dialogSec:1,ttsFirstSec:.2,ttsCompleteSec:.5,firstAudioSec:1.7,totalSec:2,outputAudioSec:1,mode:'offline-sequential'});
});
test('failure is reported and reservation released; a later run can be started',async()=>{
  let reserved=0,fail=true;
  const studio=new TestStudio({isBusy:()=>false,reserve:()=>reserved++,release:()=>reserved--,
    prepare:async()=>{if(fail)throw new Error('Missing reference');},transcribe:async()=>({transcript:'hello',audioSec:1}),reply:async()=>'hi',synthesize:async function*(){yield Buffer.alloc(4);}});
  studio.start({asrId:'a',dialogId:'b',ttsId:'c'});const failed=await wait(studio);await new Promise(r=>setImmediate(r));
  assert.equal(failed.phase,'error');assert.match(failed.error,/Missing reference/);assert.equal(reserved,0);
  fail=false;studio.start({asrId:'a',dialogId:'b',ttsId:'c'});assert.equal((await wait(studio)).phase,'done');
});
test('rejects incomplete combinations and active calls',()=>{
  const studio=new TestStudio({isBusy:()=>false});assert.throws(()=>studio.start({asrId:'x'}),/Choose an ASR/);
  const busy=new TestStudio({isBusy:()=>true});assert.throws(()=>busy.start({asrId:'a',dialogId:'b',ttsId:'c'}),/End the call/);
});
test('voice synthesis timeout signals cancellation and releases the reservation',async()=>{
  let reserved=0,aborted=false;
  const studio=new TestStudio({isBusy:()=>false,ttsTimeoutMs:5,reserve:()=>reserved++,release:()=>reserved--,
    prepare:async()=>{},transcribe:async()=>({transcript:'hello',audioSec:1}),reply:async()=>'hi',
    synthesize:async function*(text,{signal}){await new Promise(resolve=>signal.addEventListener('abort',()=>{aborted=true;resolve();},{once:true}));throw new Error('aborted');}});
  studio.start({asrId:'a',dialogId:'b',ttsId:'c'});const failed=await wait(studio);await new Promise(r=>setImmediate(r));
  assert.equal(aborted,true);assert.match(failed.error,/timed out/);assert.equal(reserved,0);
});
test('a stalled voice iterator cannot keep the test or reservation running forever',async()=>{
  let reserved=0;
  const studio=new TestStudio({isBusy:()=>false,ttsTimeoutMs:5,reserve:()=>reserved++,release:()=>reserved--,
    prepare:async()=>{},transcribe:async()=>({transcript:'hello',audioSec:1}),reply:async()=>'hi',
    synthesize:async function*(){await new Promise(()=>{});yield Buffer.alloc(2);}});
  studio.start({asrId:'a',dialogId:'b',ttsId:'c'});const failed=await wait(studio);await new Promise(r=>setImmediate(r));
  assert.match(failed.error,/timed out/);assert.equal(reserved,0);
});
test('model downloads are rejected throughout a running voice test',async()=>{
 let finish;const studio=new TestStudio({isBusy:()=>false,prepare:()=>new Promise(r=>{finish=r;}),transcribe:async()=>({transcript:'hello',audioSec:1}),reply:async()=>'hi',synthesize:async function*(){yield Buffer.alloc(2);}});
 const manager={switching:false,catalog:[{id:'one',label:'One',support:{status:'supported'}}],install:async()=>({})};
 const jobs=new ModelJobs({manager,blockAll:()=>studio.status().running});
 studio.start({asrId:'a',dialogId:'b',ttsId:'c'});await new Promise(r=>setImmediate(r));
 assert.throws(()=>jobs.start('download','one'),/voice test finishes/);finish();await wait(studio);
 assert.equal(jobs.start('download','one').running,true);
});
