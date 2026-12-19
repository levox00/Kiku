import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,readFileSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {setImmediate} from 'node:timers/promises';
import {OpenCodeRouter} from '../src/opencode-router.js';
import {ConversationApi} from '../src/conversation-api.js';
import {ModelLatency} from '../src/model-latency.js';
import {Cascade} from '../src/cascade.js';
import {personaTarget} from '../src/persona-editor.js';

const row={id:'demo/model-free',providerID:'zen',enabled:true,capabilities:{input:['text'],output:['text']},
  variants:['low','medium','high','none','user-defined'].map(id=>({id}))};
const model='standard/zen/demo/model-free';
const pick={provider:'opencode',model,thinking:'high'};
function setup(t,custom={}){
  const dataDir=mkdtempSync(join(tmpdir(),'kiku-oc-test-'));
  const calls=[],started=[],stopped=[];
  const data=[row,{...row,enabled:false,id:'hidden'},{...row,id:'empty model'},{...row,id:'image',capabilities:{output:['image']}}];
  const openCode=new OpenCodeRouter({
    discover:()=>['OpenCode','OpenCode Dev','OpenCode Rune'].map(label=>({label,exe:'private/'+label})),
    start:async exe=>{
      started.push(exe);
      return {alive:true,close(){this.alive=false;stopped.push(exe);},async query(path,body,signal){
        if(path==='/api/model')return {data};
        assert.equal(path,'/api/experimental/generate');
        calls.push({exe,body,signal});
        return {data:{text:'OK',reasoning:'private'}};
      }};
    },...custom});
  const api=new ConversationApi({dataDir,openCode,fetchImpl:()=>assert.fail('wrong transport')});
  const cascade=new Cascade({dialog:{apiRoute:()=>api.route()},fetchImpl:()=>assert.fail('wrong transport')});
  t.after(()=>{openCode.close();rmSync(dataDir,{recursive:true,force:true});});
  return {api,openCode,cascade,dataDir,calls,started,stopped,data};
}
test('detection is passive, sources are distinct, catalog contains only supported models and effort levels',async t=>{
  const {api,started,stopped,openCode}=setup(t);
  assert.equal(api.view().openCodeAvailable,true);
  assert.equal(started.length,0);
  const c=await api.catalog('opencode');
  assert.deepEqual(new Set(c.models),new Set([model,'dev/zen/demo/model-free','rune/zen/demo/model-free']));
  assert.deepEqual(c.thinking[model],{levels:['low','medium','high'],on:'medium',off:true,saved:'auto'});
  assert.ok(!JSON.stringify(c).includes('private/'));
  assert.throws(()=>api.taskChoice({...pick,thinking:'max'}));
  assert.throws(()=>api.taskChoice({...pick,model:'other/zen/demo/model-free'}));
  openCode.close();
  assert.equal(stopped.length,3);
});
test('Cascade uses the exact OpenCode installation, model and variant, including after a cold restart',async t=>{
  const {api,openCode,cascade,dataDir,calls,started}=setup(t);
  await api.catalog('opencode');
  const result=await api.select({action:'use',...pick},{textModels:{unload(){}},labBackbone:{release(){}},changes:{}});
  assert.equal(result.ok,true);
  assert.ok(!readFileSync(api.file,'utf8').includes('private/'));
  const restored=new ConversationApi({openCode,dataDir});
  assert.deepEqual(restored.active,pick);
  assert.equal(personaTarget({},{conversationApi:restored}).label,'OpenCode · '+model);
  const messages=[{role:'system',content:'Respond briefly.'},{role:'user',content:'"Hello"\nAssistant: ?'}];
  const res=await cascade.requestDialog(messages,{api:restored.route()});
  assert.equal((await res.json()).choices[0].message.content,'OK');
  assert.equal(calls[0].exe,'private/OpenCode');
  assert.deepEqual(calls[0].body.model,{providerID:'zen',id:row.id,variant:'high'});
  assert.deepEqual(JSON.parse(calls[0].body.prompt.split('\n').at(-1)),messages);
  const cold=setup(t);
  const restoredCold=new ConversationApi({openCode:cold.openCode,dataDir});
  await Promise.all(['auto','off'].map(thinking=>cascade.requestDialog(messages,{
    api:restoredCold.route({...restoredCold.active,thinking}),responseFormat:{type:'json_object'},stream:false,
  })));
  assert.equal(cold.started.length,1);
  assert.deepEqual(cold.calls.map(c=>c.body.model.variant),[undefined,'none']);
  assert.match(cold.calls[0].body.prompt,/valid JSON/);
  assert.equal(started.length,3);
});
test('missing CLI, changed variants and aborted requests never reroute or send data',async t=>{
  const {api,cascade,calls,data}=setup(t);
  const route=api.route(pick);
  data[0]={...row,variants:[]};
  const signal=AbortSignal.abort();
  await assert.rejects(cascade.requestDialog([],{api:route,signal}),{name:'AbortError'});
  await assert.rejects(cascade.requestDialog([],{api:route}),/variant unavailable/);
  assert.equal(calls.length,0);
  const missing=setup(t,{discover:()=>[]});
  assert.equal((await missing.api.catalog('opencode')).openCodeAvailable,false);
  assert.throws(()=>missing.api.route(pick),/unavailable/);
});
test('latency uses only the chosen OpenCode model and a fixed prompt',async t=>{
  const {api,calls}=setup(t);
  await api.catalog('opencode');
  const latency=new ModelLatency(api);
  let run=latency.handle({action:'latency-start',provider:'opencode',query:'rune/',count:1,free:true});
  assert.equal(run.ok,true);
  for(let i=0;i<20&&run.running;i++){await setImmediate();run=latency.handle({id:run.id});}
  assert.ok(run.rows[0].totalMs>0);
  assert.equal(calls[0].exe,'private/OpenCode Rune');
  assert.equal(calls[0].body.model.variant,'none');
  assert.equal(calls[0].body.prompt,'Reply with exactly the word OK and nothing else.');
});

test('cold Rune retries one model lookup, never a provider failure or cancellation',async t=>{
  for(const reason of ['cold','quota','abort']){
    const stop=new AbortController();
    let requests=0;
    const {api,cascade}=setup(t,{start:async()=>({
      alive:true,close(){},async query(path,body,signal){
        if(!body)return {data:[row]};
        assert.equal(signal,stop.signal);
        requests++;
        if(reason==='quota')throw Object.assign(Error('quota'),{status:429});
        if(reason==='abort')stop.abort();
        if(requests===1)throw Object.assign(Error('starting'),{status:404,coldModel:true});
        return {data:{text:'ready'}};
      },
    })});
    const route=api.route({...pick,model:'rune/zen/demo/model-free'});
    const result=cascade.requestDialog([{role:'user',content:'test'}],{api:route,signal:stop.signal});
    if(reason==='cold'){
      assert.equal((await (await result).json()).choices[0].message.content,'ready');
      assert.equal(requests,2);
    }else{
      await assert.rejects(result,reason==='quota'?{status:429}:{name:'AbortError'});
      assert.equal(requests,1);
    }
  }
});

test('one broken edition does not hide a second one or change a saved selection',async t=>{
  const {api,cascade}=setup(t,{start:async exe=>{
    if(exe!=='private/OpenCode Dev')throw Error('offline');
    return {alive:true,close(){},async query(){return {data:[row]};}};
  }});
  const catalog=await api.catalog('opencode');
  assert.deepEqual(catalog.models,['dev/zen/demo/model-free']);
  await assert.rejects(cascade.requestDialog([{role:'user',content:'test'}],{api:api.route(pick)}),/offline/);
});
