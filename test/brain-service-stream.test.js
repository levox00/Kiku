import {test} from 'node:test';
import assert from 'node:assert/strict';
import {once} from 'node:events';
import {mkdtemp,readFile,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {startControlBridge} from '../setup/control-bridge.mjs';
import {createServiceBrainEventStream} from '../setup/brain-service-stream.mjs';

test('service SSE uses the scoped service cursor and requires bridge authentication',async t=>{
  const dir=await mkdtemp(join(tmpdir(),'kiku-brain-sse-'));
  const scope='100000000000000001:100000000000000002',user='100000000000000002';
  const calls=[],rows=[{seq:5,kind:'person_changed',entity_id:null,at_ms:1234}];
  const client={events:async args=>{calls.push(args);return {events:rows.filter(row=>row.seq>args.after)};}};
  let current=scope;
  const stream=createServiceBrainEventStream({client,defaultScope:()=>current,pollMs:20});
  const bridge=startControlBridge({dataDir:dir,port:0,log:()=>{},handlers:{'/api/brain/events/stream':ctx=>stream.handle(ctx)}});
  if(!bridge.server.listening)await once(bridge.server,'listening');
  t.after(async()=>{stream.close();await bridge.close();await rm(dir,{recursive:true,force:true,maxRetries:5,retryDelay:100});});
  const base=`http://127.0.0.1:${bridge.port}`,token=(await readFile(bridge.tokenFile,'utf8')).trim();
  assert.equal((await fetch(base+'/api/brain/events/stream?since=4')).status,401);
  const response=await fetch(base+'/api/brain/events/stream?since=4',{headers:{authorization:`Bearer ${token}`},signal:AbortSignal.timeout(5000)});
  assert.equal(response.status,200);const reader=response.body.getReader(),decoder=new TextDecoder();let data='';
  while(!data.includes('data: ')){const chunk=await reader.read();assert.equal(chunk.done,false);data+=decoder.decode(chunk.value);}
  assert.match(data,/id: 5/);assert.match(data,/"source":"brain-service"/);
  assert.deepEqual(calls[0],{scope,users:[user],after:4,limit:200});
  // A new microphone owner must reconnect with a fresh graph and cursor.
  current='100000000000000001:100000000000000003';
  assert.equal((await reader.read()).done,true);
  assert.equal(stream.subscribers,0);
});
