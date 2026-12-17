import test from 'node:test';
import assert from 'node:assert/strict';
import {setTimeout as delay} from 'node:timers/promises';
import {ConversationApi} from '../src/conversation-api.js';
import {ModelLatency} from '../src/model-latency.js';
import {mkdtempSync,rmSync,readdirSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';

const ok=(content='OK',finish_reason='stop')=>Response.json({choices:[{message:{content},finish_reason}]});
const start=(count,more={})=>({action:'latency-start',provider:'9router',query:'',free:false,count,...more});
const poll=(test,id)=>test.handle({action:'latency-poll',id});
async function finish(test,run){
  for(let i=0;i<100 && run.running;i++){
    await delay(4);
    run=poll(test,run.id);
  }
  assert.equal(run.running,false);
  return run;
}
async function fixture(t,ids,reply,options={},key='direct-key'){
  const dataDir=mkdtempSync(join(tmpdir(),'kiku-latency-'));
  t.after(()=>rmSync(dataDir,{recursive:true,force:true}));
  const calls=[];
  const api=new ConversationApi({dataDir,routerKey:'gateway-key',openRouterKey:key,fetchImpl:async(url,params)=>{
    if(url.endsWith('/models'))return Response.json({data:ids.map(id=>typeof id==='string'?{id}:id)});
    calls.push({url,...params});
    return reply(JSON.parse(params.body).model,params.signal);
  }});
  for(const provider of ['9router','openrouter'])assert.ok((await api.catalog(provider)).ok);
  const bench=new ModelLatency(api,options);
  t.after(()=>bench.stop());
  return {api,bench,calls,dataDir};
}

test('probes use only filtered catalog IDs, fixed prompts, correct keys and no saved assignments',async t=>{
  const {bench,api,calls,dataDir}=await fixture(t,[
    {id:'fast/a-free',thinking_levels:['none','low']},'other-free','fast/b','other:free',{id:'picture',type:'image'}
  ],()=>ok());
  assert.equal(bench.handle(start(1,{provider:'http://invalid'})).ok,false);
  assert.equal(bench.handle(start(1,{query:'picture'})).ok,false);
  assert.equal(bench.handle(start(3)).ok,false);
  assert.equal(calls.length,0);
  const active=api.active={provider:'9router',model:'other-free'};
  for(const provider of ['9router','openrouter']){
    const run=await finish(bench,bench.handle(start(1,{provider,query:' FAST/ ',free:true,model:'other-free',messages:['secret']})));
    assert.equal(run.rows.length,1);
    assert.ok(run.rows[0].totalMs>=run.rows[0].firstMs);
    assert.equal(run.rows[0].model,'fast/a-free');
    assert.doesNotMatch(JSON.stringify(run),/key|secret|Bearer/);
    const call=calls.at(-1),local=provider==='9router',body=JSON.parse(call.body);
    assert.equal(call.url,local?'http://127.0.0.1:20128/v1/chat/completions':'https://openrouter.ai/api/v1/chat/completions');
    assert.equal(call.headers.authorization,local?'Bearer gateway-key':'Bearer direct-key');
    assert.equal(call.redirect,'error');
    assert.equal(body.model,local?'fast/a-free(none)':'fast/a-free');
    assert.deepEqual(body.messages,[{role:'user',content:'Reply with exactly the word OK and nothing else.'}]);
    assert.equal(body.stream,true);
    assert.equal(body.max_tokens,32);
    assert.equal(api.active,active);
    assert.deepEqual(readdirSync(dataDir),[]);
  }
});

test('streamed first visible text excludes reasoning and supports chunk boundaries',async t=>{
  const {bench}=await fixture(t,['sample'],()=>new Response(new ReadableStream({
    async start(controller){
      const emit=s=>controller.enqueue(new TextEncoder().encode(s));
      emit(': waiting\r\ndata: {"choices":[{"delta":{"reasoning":"private"}}]}\r\n\r\n');
      await delay(15);
      emit('data: {"choices":[{"delta":{"cont');
      emit('ent":"O"}}]}\n\n');
      await delay(16);
      emit('data: {"choices":[{"delta":{"content":"K"},"finish_reason":"stop"}]}\n\ndata: [DONE]\n\n');
      controller.close();
    }
  }),{headers:{'content-type':'text/event-stream'}}));
  const result=await finish(bench,bench.handle(start(1)));
  const [row]=result.rows;
  assert.ok(row.firstMs>=10 && row.totalMs>=row.firstMs+10);
  assert.doesNotMatch(JSON.stringify(result),/private/);
});

test('HTTP errors, empty, incomplete and incorrect replies and timeouts cannot win',async t=>{
  const {bench}=await fixture(t,['limit','empty','cut','wrong','offline','timeout'],async(model,signal)=>{
    if(model==='limit')return new Response('secret',{status:429});
    if(model==='empty')return ok('');
    if(model==='cut')return ok('OK','length');
    if(model==='wrong')return ok('Cannot answer');
    if(model==='offline')throw Error('secret');
    await delay(1000,null,{signal});
  },{timeout:30});
  const result=await finish(bench,bench.handle(start(6)));
  assert.equal(result.rows.length,6);
  assert.ok(result.rows.every(row=>row.error && !row.totalMs));
  assert.equal(result.rows.find(row=>row.model==='timeout').error,'Timeout');
  assert.match(JSON.stringify(result),/HTTP 429/);
  assert.doesNotMatch(JSON.stringify(result),/secret/);
});

test('three probes maximum, cancellation, stale IDs, lost UI lease and active calls',async t=>{
  let blocked=true;
  const {bench,calls}=await fixture(t,['a','b','c','d'],async(_,signal)=>delay(3000,ok(),{signal}),
      {lease:55,blocked:()=>blocked});
  assert.equal(bench.handle(start(4)).ok,false);
  blocked=false;
  const a=bench.handle(start(4));
  assert.equal(bench.handle(start(4)).ok,false);
  assert.equal(calls.length,3);
  assert.ok(bench.handle({action:'latency-stop',id:a.id}).stopped);
  assert.ok(calls.every(c=>c.signal.aborted));
  const b=bench.handle(start(4));
  assert.equal(bench.handle({action:'latency-stop',id:a.id}).ok,false);
  await delay(85);
  assert.ok(poll(bench,b.id).stopped);
  assert.equal(calls.length,6);
  assert.ok(calls.every(c=>c.signal.aborted));
});

test('missing OpenRouter access never starts a paid request',async t=>{
  const {bench,calls}=await fixture(t,['demo'],()=>ok(),{},'');
  assert.match(bench.handle(start(1,{provider:'openrouter'})).error,/key/);
  assert.equal(calls.length,0);
});
