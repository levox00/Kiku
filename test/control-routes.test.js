import {test} from 'node:test';
import assert from 'node:assert/strict';
import {once} from 'node:events';
import {mkdtemp, rm} from 'node:fs/promises';
import {readFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {Store} from '../src/store.js';
import {startControlBridge} from '../setup/control-bridge.mjs';
import {modelState, personalityView, applyPersonality} from '../src/control-api.js';
import {createModelUnloader} from '../src/model-unload.js';
import {mergePowerSettings} from '../src/power-settings.js';

async function bridge(t,handlers,dataDir){
  const dir=dataDir??await mkdtemp(join(tmpdir(),'haru-routes-'));
  const b=startControlBridge({dataDir:dir,port:0,log:()=>{},handlers});
  if(!b.server.listening)await once(b.server,'listening');
  t.after(async()=>{await b.close();if(!dataDir)await rm(dir,{recursive:true,force:true,maxRetries:5,retryDelay:100});});
  return {b,dir,token:readFileSync(join(dir,'control-token'),'utf8').trim(),base:`http://127.0.0.1:${b.port}`};
}

test('private control reads require a token, while public status remains available', async t => {
  const paths=['/api/brain/snapshot','/api/brain/events','/api/brain/events/stream','/api/brain/node/one','/api/personality','/api/log','/api/members','/api/servers','/api/live-timing'];
  const handlers=Object.fromEntries([...paths,'/api/status'].map(path=>[path,async()=>({ok:true})]));
  const {base,token}=await bridge(t,handlers);
  for (const path of paths) {
    assert.equal((await fetch(base+path)).status,401,path);
    assert.equal((await fetch(base+path,{headers:{Authorization:`Bearer ${token}`}})).status,200,path);
  }
  assert.equal((await fetch(base+'/api/status')).status,200);
});

test('model unload starts only with a bearer token and reports its asynchronous result', async t => {
  const manager={client:{id:'m'},activeId:'haru-q4',switching:false,unloaded:0,async unload(){this.unloaded++;this.client=null;},async gpuProbe(){return {total:12227,used:1400,free:10827,util:5,temp:60};}};
  const controller=createModelUnloader({root:'unused',manager,live:{lease:{current:null}},unloadServers:async()=>({unloaded:[],warnings:[]}),probePort:async()=>false});
  const {base,token}=await bridge(t,{'/api/models/unload':async({method})=>{if(method!=='POST')throw new Error('Use POST.');return controller.start();},'/api/models/unload/status':async()=>({ok:true,...controller.status()})});
  const url=`${base}/api/models/unload`;
  const noAuth=await fetch(url,{method:'POST'});
  assert.equal(noAuth.status,401);
  assert.equal(manager.unloaded,0);
  const ok=await fetch(url,{method:'POST',headers:{Authorization:`Bearer ${token}`}});
  assert.equal(ok.status,200);
  assert.equal((await ok.json()).started,true);
  let state;
  for(let i=0;i<20;i++){state=await (await fetch(url+'/status')).json();if(state.done)break;}
  assert.equal(state.done,true);
  assert.deepEqual(state.unloaded,['speech model']);
  assert.equal(manager.unloaded,1);
});

test('personality reads and writes require the token and return the updated view', async t => {
  const dir=await mkdtemp(join(tmpdir(),'haru-routes-store-'));
  const store=new Store(dir);
  t.after(async()=>{try{store.close();}catch{}await rm(dir,{recursive:true,force:true,maxRetries:5,retryDelay:100});});
  const {base,token}=await bridge(t,{
    '/api/personality':async({method,url,body})=>method==='POST'
      ? {ok:true,...applyPersonality(store,body??{},body?.scope??url.searchParams.get('scope')??undefined)}
      : {ok:true,...personalityView(store,url.searchParams.get('scope')??undefined)},
  });
  assert.equal((await fetch(`${base}/api/personality`)).status,401);
  const get=await fetch(`${base}/api/personality`,{headers:{Authorization:`Bearer ${token}`}});
  assert.equal(get.status,200);
  const view=await get.json();
  assert.equal(view.mode,'manual');
  assert.ok(view.presets.includes('warm'));
  const denied=await fetch(`${base}/api/personality`,{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({stable:{humor:'dry'}})});
  assert.equal(denied.status,401);
  const saved=await fetch(`${base}/api/personality`,{method:'POST',headers:{'Content-Type':'application/json',Authorization:`Bearer ${token}`},body:JSON.stringify({mode:'adaptive',stable:{humor:'dry'}})});
  assert.equal(saved.status,200);
  const updated=await saved.json();
  assert.equal(updated.mode,'adaptive');
  assert.equal(updated.stable.humor,'dry');
  assert.equal(updated.history.length,1);
});

test('GET/POST /api/target-user persists the snowflake and gates the write', async t => {
  let power={targetUserId:''};
  const {base,token}=await bridge(t,{
    '/api/target-user':async({method,body})=>{
      if(method==='POST')power=mergePowerSettings(power,{targetUserId:body?.userId});
      return {ok:true,userId:power.targetUserId??''};
    },
  });
  const get=await (await fetch(`${base}/api/target-user`)).json();
  assert.equal(get.userId,'');
  const denied=await fetch(`${base}/api/target-user`,{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({userId:'123456789012345678'})});
  assert.equal(denied.status,401);
  const saved=await fetch(`${base}/api/target-user`,{method:'POST',headers:{'Content-Type':'application/json',Authorization:`Bearer ${token}`},body:JSON.stringify({userId:'123456789012345678'})});
  assert.equal((await saved.json()).userId,'123456789012345678');
  const invalid=await fetch(`${base}/api/target-user`,{method:'POST',headers:{'Content-Type':'application/json',Authorization:`Bearer ${token}`},body:JSON.stringify({userId:'123'})});
  assert.equal(invalid.status,500);
  assert.match((await invalid.json()).error,/17-20/);
});

test('modelState maps loaded, switching, loading and error state', () => {
  const manager={client:{},switching:true,lastError:'boom',current:()=>({id:'haru-q4',label:'Haru Q4'})};
  const health={active:{id:'haru-q4',label:'Haru Q4'},gpu:{total:1,used:1,free:0,util:5,temp:60}};
  assert.deepEqual(modelState({health,manager}),{id:'haru-q4',label:'Haru Q4',loaded:true,switching:true,loading:false,lastError:'boom',gpu:{total:1,used:1,free:0,util:5,temp:60}});
  const idle=modelState({manager:{client:null,switching:false,lastError:null,current:()=>({id:null,label:'None'})}});
  assert.equal(idle.loaded,false);
  assert.equal(idle.loading,false);
  const loading=modelState({manager:{client:null,switching:true,lastError:null,current:()=>({id:'x',label:'X'})}});
  assert.equal(loading.loading,true);
});
