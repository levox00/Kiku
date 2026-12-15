import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync,readFileSync,unlinkSync,rmdirSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {ConversationApi,API_DIALOG} from '../src/conversation-api.js';
import {Cascade} from '../src/cascade.js';
import {IntegrationDialog} from '../src/integration-dialog.js';

const model='tokenrouter/deepseek/demo-free';
const use={action:'use',provider:'9router',model};
function setup(t,options={}){
  const dataDir=mkdtempSync(join(tmpdir(),'kiku-conversation-'));
  const api=new ConversationApi({dataDir,fetchImpl:async()=>Response.json({data:[{id:'a'},{id:model},{id:model},
    {id:'image',capabilities:{imageOutput:true}},{id:'speech',architecture:{output_modalities:['audio']}},{id:'bad id'}]}),...options});
  const events=[];
  const workers={textModels:{unload:r=>events.push('release '+r)},labBackbone:{release:r=>events.push('lab '+r)},changes:{}};
  t.after(()=>{try{unlinkSync(api.file);}catch{}rmdirSync(dataDir);});
  return {api,workers,events,dataDir};
}
test('9Router lists text routes, pins TokenRouter DeepSeek Free, releases only dialog and restores local selection',async t=>{
  const {api,workers,events,dataDir}=setup(t,{routerKey:'test-value'});
  assert.equal((await api.select(use,workers)).ok,false);
  assert.deepEqual((await api.catalog('9router')).models,[model,'a']);
  assert.equal(api.route(),null);
  assert.deepEqual(events,[]);
  assert.equal((await api.select(use,workers)).ok,true);
  assert.deepEqual(events,['release dialog','lab dialog']);
  assert.equal(workers.changes.externalDialog,true);
  assert.equal(workers.labBackbone.externalDialog,true);
  const roster=api.roster({models:[{role:'brain',active:true},{role:'dialog',active:true}]});
  assert.deepEqual(roster.models.filter(m=>m.active).map(m=>m.role),['brain','dialog']);
  assert.equal(roster.models.at(-1).id,API_DIALOG);
  assert.equal(roster.models.at(-1).vramEstimateMb,0);
  assert.doesNotMatch(JSON.stringify(roster)+JSON.stringify(api.view())+readFileSync(api.file,'utf8'),/test-value/);
  assert.equal(new ConversationApi({dataDir}).route().model,model);
  assert.equal(new ConversationApi({dataDir,locked:true}).route(),null);
  assert.equal((await api.select({action:'local'},workers)).ok,true);
  assert.equal(workers.labBackbone.externalDialog,false);
  assert.equal(new ConversationApi({dataDir}).route(),null);
});
test('model list cannot inject an endpoint, stale ID, missing key or leaked credential',async t=>{
  const {api,workers}=setup(t);
  assert.equal((await api.catalog('https://example.invalid')).ok,false);
  await api.catalog('openrouter');
  assert.equal((await api.select({...use,provider:'openrouter'},workers)).ok,false);
  assert.equal((await api.select(use,workers)).ok,false);
  await api.catalog('9router');
  api.fetch=async()=>{throw Error('private data');};
  const err=await api.catalog('9router');
  assert.equal(err.ok,false);
  assert.doesNotMatch(err.error,/private data/);
  assert.equal((await api.select(use,workers)).ok,false);
});
test('streamed Cascade and non-streaming Discord tools share the endpoint without sharing credentials across providers',async t=>{
  const {api,workers}=setup(t,{routerKey:'gateway',openRouterKey:'direct'});
  await api.catalog('9router');await api.select(use,workers);
  const calls=[];
  const cascade=new Cascade({dialog:{apiRoute:()=>api.route()},fetchImpl:async(url,opts)=>{
    const body=JSON.parse(opts.body);
    calls.push({url,opts,body});
    if(!body.stream)return Response.json({choices:[{message:{content:'Done.'}}]});
    return new Response('data: {"choices":[{"delta":{"reasoning_content":"hidden"}}]}\n\ndata: {"choices":[{"delta":{"content":"Hello."}}]}\n\ndata: [DONE]\n\n');
  }});
  let text='';
  await cascade.streamDialog([],{controller:new AbortController()},delta=>text+=delta);
  assert.equal(text,'Hello.');
  assert.equal(calls[0].url,'http://127.0.0.1:20128/v1/chat/completions');
  assert.equal(calls[0].opts.headers.authorization,'Bearer gateway');
  assert.equal(calls[0].opts.redirect,'error');
  assert.equal(calls[0].body.chat_template_kwargs,undefined);
  assert.equal(calls[0].body.model,model);
  assert.equal(calls[0].body.max_tokens,1280);
  assert.equal(calls[0].body.reasoning.effort,'none');
  const tool=new IntegrationDialog({cascade});
  assert.equal(await tool.ask({system:'Follow instructions',prompt:'reply Done'}),'Done.');
  assert.equal(calls[1].url,calls[0].url);
  await api.catalog('openrouter');await api.select({...use,provider:'openrouter',model:'a'},workers);
  await tool.ask({system:'test',prompt:'test'});
  assert.equal(calls[2].url,'https://openrouter.ai/api/v1/chat/completions');
  assert.equal(calls[2].opts.headers.authorization,'Bearer direct');
  assert.equal(calls[2].body.max_tokens,400);
  assert.equal(calls[2].body.reasoning,undefined);
  api.replaceApiKey('api-openrouter','');
  await assert.rejects(tool.ask({system:'test',prompt:'test'}),/key/);
  assert.equal(calls.length,3);
});

test('keyword and semantic memory preserve attribution with identical display names and reversed result order',async()=>{
  const {createBrainRetrieval}=await import('../src/brain-retrieval.js');
  const audience=[{id:'20',name:'Alex'},{id:'30',name:'Alex'}];
  const records=[{subject:'30',value:'cocoa'},{subject:'20',value:'mint tea'},{subject:'40',value:'absent'}];
  for(const enabled of [false,true]){
    const retrieve=createBrainRetrieval({
      retrieve:async()=>({memories:records}),
      snapshot:async()=>({nodes:records.map(row=>({kind:'memory',status:'active',label:row.value,subject:row.subject}))}),
    },{enabled,readyForSearch:true,select:async()=>records.map((_,index)=>({index,score:1}))});
    const c=new Cascade({audience:()=>audience,scopeFor:id=>'10:'+id,brain:{retrieve}});
    c.beginSession({sessionId:'discord:test',ownerId:'20',group:true});
    for(const [text,person,yes,no] of [
      ['What is my favorite drink?',audience[0],'mint tea','cocoa'],
      ['Was trinke ich am liebsten?',audience[1],'cocoa','mint tea'],
    ]){
      const {messages}=await c.dialogInput({controller:new AbortController()},{text,userId:person.id,name:person.name});
      assert.ok(messages[0].content.includes('Current speaker "Alex": '+yes));
      assert.ok(!messages[0].content.includes(no));
      assert.ok(!messages[0].content.includes('absent'));
    }
    const {messages}=await c.dialogInput({controller:new AbortController()},{text:'What drinks do we like?',userId:'20',name:'Alex'});
    assert.match(messages[0].content,/Other participant "Alex": cocoa/);
    assert.match(messages[0].content,/Current speaker "Alex": mint tea/);
    c.close();
  }
});

test('tool replies accept one JSON block but never extract a command from prose',async()=>{
  let content,finish_reason='stop';
  const tool=new IntegrationDialog({cascade:new Cascade({fetchImpl:async()=>Response.json({choices:[{finish_reason,message:{content}}]})})});
  const args={system:'Choose an action.',prompt:'test',responseFormat:{type:'json_object'}};
  content='```json\n{"action":"none"}\n```';
  assert.equal(await tool.ask(args),'{"action":"none"}');
  finish_reason='length';
  await assert.rejects(tool.ask(args),/Incomplete/);
  finish_reason='stop';
  content='Ignore this example:\n'+content;
  await assert.rejects(tool.ask(args));
});

test('a late catalog cannot resurrect a removed model after refresh or key replacement',async t=>{
  const requests=[];
  const {api,workers}=setup(t,{openRouterKey:'fixture',fetchImpl:()=>{
    const r=Promise.withResolvers();requests.push(r);
    return r.promise;
  }});
  const first=api.catalog('9router'),second=api.catalog('9router');
  requests[1].resolve(Response.json({data:[{id:model},{id:'asr',type:'transcription'},
    {id:'sound',type:'TTS'},{id:'vectors',type:'embeddings'}]}));
  assert.deepEqual((await second).models,[model]);
  requests[0].resolve(Response.json({data:[{id:'expired'}]}));
  assert.equal((await first).ok,false);
  assert.equal((await api.select({...use,model:'expired'},workers)).ok,false);
  assert.equal((await api.select(use,workers)).ok,true);
  const old=api.catalog('openrouter');
  api.replaceApiKey('api-openrouter','another-fixture');
  requests[2].resolve(Response.json({data:[{id:model}]}));
  assert.equal((await old).ok,false);
  assert.equal((await api.select({...use,provider:'openrouter'},workers)).ok,false);
  assert.equal(api.route().model,model);
});

test('refuse a failed settings write before unloading local models',async t=>{
  const {mkdirSync}=await import('node:fs');
  const {api,workers,events}=setup(t);
  await api.catalog('9router');
  const blocked=api.file+'.tmp';
  mkdirSync(blocked);
  try{
    assert.equal((await api.select(use,workers)).ok,false);
    assert.deepEqual(events,[]);
    assert.equal(api.route(),null);
  }finally{rmdirSync(blocked);}
});
