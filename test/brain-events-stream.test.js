import {test} from 'node:test';
import assert from 'node:assert/strict';
import {once} from 'node:events';
import {mkdtemp, rm} from 'node:fs/promises';
import {readFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {Store, scope} from '../src/store.js';
import {startControlBridge, createBrainEventStream} from '../setup/control-bridge.mjs';
const A=scope('10','20');

// Ephemeral port + temp store: the live bot owns 127.0.0.1:8765, tests never bind it.
async function fixture(t){
  const dir=await mkdtemp(join(tmpdir(),'haru-brain-stream-'));
  const store=new Store(dir);
  const hub=createBrainEventStream({store,heartbeatMs:50,log:()=>{}});
  hub.attach(store);
  const bridge=startControlBridge({dataDir:dir,port:0,log:()=>{},handlers:{'/api/brain/events/stream':(ctx)=>hub.handle(ctx)}});
  if(!bridge.server.listening)await once(bridge.server,'listening');
  t.after(async()=>{
    hub.close();
    await bridge.close();
    try{store.close();}catch{}
    await rm(dir,{recursive:true,force:true,maxRetries:5,retryDelay:100});
  });
  const token=readFileSync(bridge.tokenFile,'utf8').trim();
  return {dir,store,hub,bridge,base:`http://127.0.0.1:${bridge.port}`,headers:{Authorization:`Bearer ${token}`}};
}

function parseFrame(raw){
  let id=null,event=null;const data=[];
  for(const line of raw.split('\n')){
    if(!line||line.startsWith(':'))continue;
    const idx=line.indexOf(':');
    const field=idx<0?line:line.slice(0,idx);
    const value=(idx<0?'':line.slice(idx+1)).replace(/^ /,'');
    if(field==='id')id=value;
    else if(field==='event')event=value;
    else if(field==='data')data.push(value);
  }
  if(!data.length)return null;
  return {id,event,data:JSON.parse(data.join('\n'))};
}

function frames(response){
  const reader=response.body.getReader();
  const decoder=new TextDecoder();
  let buffer='';
  return {
    async next({timeout=3000}={}){
      const deadline=Date.now()+timeout;
      for(;;){
        const idx=buffer.indexOf('\n\n');
        if(idx>=0){
          const frame=parseFrame(buffer.slice(0,idx));
          buffer=buffer.slice(idx+2);
          if(frame)return frame;
          continue;
        }
        const remaining=deadline-Date.now();
        if(remaining<=0)throw new Error('timed out waiting for an SSE event');
        let timer;
        const result=await Promise.race([
          reader.read(),
          new Promise((_,reject)=>{timer=setTimeout(()=>reject(new Error('timed out waiting for an SSE event')),remaining);}),
        ]).finally(()=>clearTimeout(timer));
        if(result.done)return null;
        buffer+=decoder.decode(result.value,{stream:true});
      }
    },
    async close(){try{await reader.cancel();}catch{}},
  };
}

async function waitFor(check,{timeout=3000,interval=20}={}){
  const deadline=Date.now()+timeout;
  while(Date.now()<deadline){
    if(await check())return;
    await new Promise((r)=>setTimeout(r,interval));
  }
  assert.fail('condition was not met in time');
}

test('the SSE endpoint replays outbox events after the since cursor',async t=>{
  const {store,base,headers}=await fixture(t);
  store.remember(A,{category:'food',content:'tea'});
  const second=store.remember(A,{category:'food',content:'coffee'}).memory;
  const response=await fetch(`${base}/api/brain/events/stream?since=1`,{headers});
  assert.equal(response.status,200);
  assert.match(response.headers.get('content-type'),/^text\/event-stream/);
  assert.match(response.headers.get('cache-control'),/no-store/);
  const stream=frames(response);
  const first=await stream.next();
  assert.equal(first.event,'brain');
  assert.equal(first.id,'2','the since=1 cursor must not replay event 1 again');
  assert.equal(first.data.seq,2);
  assert.equal(first.data.id,second.id);
  assert.equal(first.data.type,'MemoryCreated');
  assert.equal(first.data.scope,A);
  await stream.close();
});

test('live events are pushed to an already subscribed client',async t=>{
  const {store,base,headers}=await fixture(t);
  const response=await fetch(`${base}/api/brain/events/stream?since=0`,{headers});
  const stream=frames(response);
  const memory=store.remember(A,{category:'music',content:'Alex plays bass'}).memory;
  const event=await stream.next();
  assert.equal(event.data.seq,1);
  assert.equal(event.data.id,memory.id);
  assert.equal(event.data.type,'MemoryCreated');
  // A second mutation on the same connection keeps the cursor moving.
  store.pinMemory(A,memory.id,true);
  const update=await stream.next();
  assert.equal(update.data.seq,2);
  assert.equal(update.data.type,'MemoryUpdated');
  await stream.close();
});

test('multiple subscribers each get every event exactly once',async t=>{
  const {store,base,headers}=await fixture(t);
  const older=store.remember(A,{category:'food',content:'tea'});
  const [a,b]=await Promise.all([
    fetch(`${base}/api/brain/events/stream?since=0`,{headers}),
    fetch(`${base}/api/brain/events/stream?since=1`,{headers}),
  ]);
  const sa=frames(a),sb=frames(b);
  // Subscriber A replays the existing event, B starts after it.
  assert.equal((await sa.next()).data.seq,1);
  store.remember(A,{category:'food',content:'coffee'});
  const [ea,eb]=await Promise.all([sa.next(),sb.next()]);
  assert.equal(ea.data.seq,2);
  assert.equal(eb.data.seq,2);
  assert.equal(ea.data.id,eb.data.id);
  assert.notEqual(ea.data.id,older.memory.id);
  await Promise.all([sa.close(),sb.close()]);
});

test('a disconnected subscriber is removed from the hub',async t=>{
  const {hub,base,headers}=await fixture(t);
  const controller=new AbortController();
  const response=await fetch(`${base}/api/brain/events/stream?since=0`,{headers,signal:controller.signal});
  assert.equal(response.status,200);
  assert.equal(hub.subscribers,1);
  controller.abort();
  await waitFor(()=>hub.subscribers===0);
});

test('closing the server ends open streams and the hub',async t=>{
  const {hub,bridge,base,headers}=await fixture(t);
  const response=await fetch(`${base}/api/brain/events/stream?since=0`,{headers});
  const stream=frames(response);
  assert.equal(hub.subscribers,1);
  await bridge.close();
  assert.equal(await stream.next(),null,'the stream must end when the server closes');
  hub.close();
  assert.equal(hub.subscribers,0);
});
