import {test} from 'node:test';
import assert from 'node:assert/strict';
import {createModelUnloader} from '../src/model-unload.js';
import {controlCallStatus} from '../src/control-api.js';
import {mkdtempSync,mkdirSync,writeFileSync,rmSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';

const settle = async job => { for(let i=0;i<100 && job.status().running;i++) await new Promise(resolve=>setImmediate(resolve)); assert.equal(job.status().running,false); return job.status(); };

test('model unload cannot stop the models during a voice test',()=>{
  let stopped=0;
  const job=createModelUnloader({root:'unused',manager:{client:null},blocked:()=>true,tts:{worker:{},stopWorker(){stopped++;}}});
  assert.throws(()=>job.start(),/voice test finishes/);
  assert.equal(stopped,0);assert.equal(job.status().running,false);
});

test('unload pauses a live speech model without ending the Discord call',async()=>{
  const session={pipeline:'semi-full-duplex',closed:false};
  const manager={client:{},switching:false,async unload(){this.client=null;this.lastUnload={released:true};}};
  let paused=0,stopped=0;
  const live={lease:{current:session},async pauseModel(unload){paused++;await unload();}};
  const tts={worker:{},stopWorker(){stopped++;}};
  const job=createModelUnloader({root:'unused',manager,live,tts,unloadServers:async()=>({unloaded:['dialog'],warnings:[]}),probePort:async()=>false});
  assert.deepEqual(job.start(),{ok:true,started:true});
  assert.throws(()=>job.start(),/already/);
  const result=await settle(job);
  assert.equal(paused,1);assert.equal(stopped,1);assert.equal(session.closed,false);
  assert.deepEqual(result.unloaded,['speech model','TTS worker','dialog']);
  assert.match(result.warnings.join(' '),/call stays connected/);
});

test('connecting call or model switch is never interrupted by unload',async()=>{
  let calls=0;
  const manager={client:{},switching:false,async unload(){calls++;}};
  const live={lease:{current:{setupPending:true}}};
  const job=createModelUnloader({root:'unused',manager,live,unloadServers:async()=>{calls++;return {}},probePort:async()=>false});
  job.start();const result=await settle(job);
  assert.equal(calls,0);assert.match(result.warnings.join(' '),/connecting/);
});

test('unregistered listening servers remain untouched and are reported',async()=>{
  const job=createModelUnloader({root:'unused',manager:{client:null,switching:false},live:{lease:{current:null}},unloadServers:async()=>({unloaded:[],warnings:[]}),probePort:async p=>p===8081});
  job.start();const result=await settle(job);
  assert.deepEqual(result.unloaded,[]);assert.match(result.warnings.join(' '),/Dialog server.*not stopped/);
});

test('unload checks configured cascade ports for unregistered servers',async()=>{
  const root=mkdtempSync(join(tmpdir(),'haru-port-test-'));
  try {
    mkdirSync(join(root,'Brain_Cascade_Starter','config'),{recursive:true});
    writeFileSync(join(root,'Brain_Cascade_Starter','config','default.json'),JSON.stringify({dialog:{port:18081},brain:{port:18082}}));
    const seen=[];
    const job=createModelUnloader({root,manager:{client:null,switching:false},live:{lease:{current:null}},unloadServers:async()=>({unloaded:[],warnings:[]}),probePort:async p=>{seen.push(p);return p===18081;}});
    job.start();const result=await settle(job);
    assert.deepEqual(seen,[18081,18082]);assert.match(result.warnings.join(' '),/Dialog server.*not stopped/);
  } finally {rmSync(root,{recursive:true,force:true});}
});

test('global control call status includes another guild and actual preview connection',()=>{
  let requested;
  const live={status:(guild,user)=>{requested=[guild,user];return {inCall:false,state:'idle',conversation:'idle'};}};
  const preview={guildId:'other',channelId:'room',aborted:false};
  assert.equal(controlCallStatus(live,preview).inCall,true);
  assert.equal(controlCallStatus(live,preview).ready,false,'a voice sample must not launch the avatar call view');
  assert.deepEqual(requested,['','']);
  assert.equal(controlCallStatus(live,{...preview,aborted:true}).inCall,false);
  live.status=()=>({inCall:true,guildId:'different'});
  assert.equal(controlCallStatus(live,preview).guildId,'different');
});
