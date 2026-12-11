import assert from 'node:assert/strict';
import {EventEmitter} from 'node:events';
import {PassThrough, Writable} from 'node:stream';
import {test} from 'node:test';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {randomUUID} from 'node:crypto';
import {EmbeddingSearch} from '../src/models/embedding.js';

test('the E5 worker drains one active inference and skips a cancelled queued draft', async () => {
  const child = new EventEmitter();
  const first = Promise.withResolvers();
  const next = Promise.withResolvers();
  const seen = [];
  child.stdout=new PassThrough();
  child.stderr=new PassThrough();
  child.stdin=new Writable({write(line,_encoding,done){
    const request=JSON.parse(line.toString());
    seen.push(request.query);
    (seen.length===1?first:next).resolve(request);
    done();
  }});
  child.kill=()=>child.emit('exit',0);
  const dir=join(tmpdir(),randomUUID());
  const search=new EmbeddingSearch({root:dir,dataDir:dir,spawnImpl:()=>{
    queueMicrotask(()=>child.stdout.write('{"ready":true,"backend":"onnx"}\n'));
    return child;
  }});
  search.available=()=>true;
  search.enabled=true;
  try{
    const speaking=new AbortController();
    const outdated=new AbortController();
    const active=assert.rejects(search.select('first draft',['A note'],1,speaking.signal),{name:'AbortError'});
    const firstRequest=await first.promise;
    const pending=assert.rejects(search.select('second draft',['A note'],1,outdated.signal),{name:'AbortError'});
    const final=search.select('confirmed',['A note'],1);
    await Promise.resolve();
    assert.equal(search.queued.length,2);
    speaking.abort();
    outdated.abort();
    await Promise.all([active,pending]);
    assert.deepEqual(seen,['first draft']);
    child.stdout.write(JSON.stringify({id:firstRequest.id,selection:[]})+'\n');
    const finalRequest=await next.promise;
    assert.equal(finalRequest.query,'confirmed');
    child.stdout.write(JSON.stringify({id:finalRequest.id,selection:[{index:0,score:0.9}]})+'\n');
    assert.deepEqual(await final,[{index:0,score:0.9}]);
    assert.deepEqual(seen,['first draft','confirmed']);
  }finally{search.stop();}
});
