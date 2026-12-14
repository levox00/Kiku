import test from 'node:test';
import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { PassThrough } from 'node:stream';
import { mkdtempSync, mkdirSync, rmSync, writeFileSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { TtsVoices } from '../src/tts-voices.js';
import { LiveModelChanges } from '../src/live-model-changes.js';
import { localVoiceModels } from '../src/models/studio-roster.js';

const selection = {model:'echo',voice:'1',budget:'4',acknowledged:true};
const ref = 'ref-'+'a'.repeat(32);
function lab(t) {
  const root = mkdtempSync(join(tmpdir(),'kiku-lab-call-'));
  const prev = process.env.LOCALAPPDATA;
  process.env.LOCALAPPDATA=root;
  t.after(()=>{
    if (prev === undefined) delete process.env.LOCALAPPDATA;
    else process.env.LOCALAPPDATA=prev;
    rmSync(root,{recursive:true,force:true});
  });
  const dir=join(root,'Kiku','Lab');
  const bank=join(dir,'references',ref);
  mkdirSync(bank,{recursive:true});
  const echo={id:'echo',name:'Kiku Echo',ready:true,calls:true,kind:'voice',customReference:true,
    presets:[{id:'1',name:'Warm'}]};
  writeFileSync(join(dir,'catalog.json'),JSON.stringify({models:[echo,
    {...echo,id:'archive',ready:false},{...echo,id:'preview',calls:false},{...echo,id:'text',kind:'conversation'}]}));
  writeFileSync(join(dir,'call.py'),'');
  writeFileSync(join(bank,'metadata.json'),JSON.stringify({id:ref,name:'Sample',transcript:'private words'}));
  writeFileSync(join(bank,'codes.npy'),'');
  const requests=[], children=[];
  function spawnImpl(exe,args,opts) {
    assert.equal(exe,process.execPath);
    assert.deepEqual(args.slice(0,4),['-u','-I','-B',join(dir,'call.py')]);
    assert.ok(!opts.env.PYTHONPATH && !opts.env.DISCORD_TOKEN);
    const child=Object.assign(new EventEmitter(),{stdin:new PassThrough(),stdout:new PassThrough(),stderr:new PassThrough(),
      kill(){this.killed=true;this.emit('exit');},args});
    children.push(child);
    child.stdin.on('data',data=>{
      const req=JSON.parse(data);
      requests.push(req);
      const result=req.text.split(' ').length>2 ? {split:true} :
        {rate:44100,device:'cuda',pcm:Buffer.alloc(4096,4).toString('base64')};
      setImmediate(()=>child.stdout.write(JSON.stringify({...result,id:req.id})+'\n'));
    });
    return child;
  }
  const create=()=>new TtsVoices({root,dataDir:root,voxPython:process.execPath,spawnImpl});
  return {create,dir,bank,children,requests};
}

test('Lab activation requires an explicit eligible preset and persists only IDs', t=>{
  const {create,bank}=lab(t);
  const v=create();
  assert.throws(()=>v.selectModel('kiku-lab'));
  for(const change of [{acknowledged:false},{voice:'../clip'},{budget:'16'},{voice:'0'},
    {model:'text'},{model:'archive'},{model:'preview'}]) assert.throws(()=>v.selectLab({...selection,...change}));
  v.selectLab({...selection,voice:ref,extra:'ignored'});
  assert.doesNotMatch(readFileSync(v.file,'utf8'),/private words|ignored/);
  const next=create();
  assert.equal(next.view().model,'kiku-lab');
  assert.equal(next.view().lab.voice,ref);
  assert.equal(next.isPiper('kiku-lab'),false);
  assert.equal(next.configurationIssue(),'');
  const row=localVoiceModels(next.view()).find(m=>m.id==='tts-kiku-lab');
  assert.equal(row.deviceLabel,'CUDA');
  assert.equal(row.manualSelection,true);
  assert.equal(row.vramEstimateMb,4096);
  rmSync(join(bank,'codes.npy'));
  assert.match(create().configurationIssue(),/recording/);
  assert.equal(create().view().model,'kiku-lab');
});

test('Cascade replaces Lab references mid-call, drains old audio and reuses a warmed worker', async t=>{
  const {create,children,requests}=lab(t);
  const v=create();
  const s={pipeline:'cascade',output:{clear(){s.clears=(s.clears??0)+1;}}};
  const changes=new LiveModelChanges({live:{lease:{current:s}},tts:v,
    cascade:{cancelAll(){},async drain(){},resetFailure(){}}});
  await changes.selectVoice(s,()=>v.selectLab(selection));
  const key=v.draftVoiceKey();
  assert.equal(await v.warmLab(),true);
  assert.equal(await v.warmLab(),true);
  assert.equal(requests.length,1);
  const chunks=[];
  for await (const chunk of v.synthesize('One two three four.',{language:'en'})) chunks.push(chunk);
  assert.equal(chunks.length,2);
  assert.ok(chunks.every(pcm=>pcm.length>0 && pcm.length<4096));
  assert.equal(children.length,1);
  assert.equal(v.workerDevice,'cuda');
  await changes.selectVoice(s,()=>v.selectLab({...selection,voice:ref}));
  assert.equal(s.clears,2);
  assert.equal(children[0].killed,true);
  assert.notEqual(v.draftVoiceKey(),key);
  assert.equal(s.modelPaused,false);
  for await (const chunk of v.synthesize('Hallo.',{language:'de'})) assert.ok(chunk.length);
  assert.deepEqual(children[1].args.slice(-3),['echo',ref,'4']);
  assert.ok(requests.every(req=>Object.keys(req).sort().join(',')==='id,text'));
  v.stopWorker();
});

test('Lab cancellation discards pending PCM and releases the worker', async t=>{
  const {create,children}=lab(t);
  const v=create();
  v.selectLab(selection);
  const controller=new AbortController();
  const job=v.synthesize('Hello.',{signal:controller.signal}).next();
  await new Promise(resolve=>setImmediate(resolve));
  controller.abort();
  await assert.rejects(job,/aborted/);
  assert.equal(children[0].killed,true);
  assert.equal(v.worker,null);
});
