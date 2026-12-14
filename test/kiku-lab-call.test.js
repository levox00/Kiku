import { pcmWav } from '../src/speech-worker.js';
import { prepareLocalReference } from '../src/audio.js';
import test from 'node:test';
import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { PassThrough } from 'node:stream';
import { mkdtempSync, mkdirSync, rmSync, writeFileSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { LabBackbone } from '../src/models/lab-backbone.js';
import { TtsVoices } from '../src/tts-voices.js';
import { LiveModelChanges } from '../src/live-model-changes.js';
import { localVoiceModels } from '../src/models/studio-roster.js';

const selection = {model:'echo',voice:'1',budget:'4',acknowledged:true};
const ref = 'ref-'+'a'.repeat(32);
function lab(t, sharedRoles=[]) {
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
  const echo={sharedRoles,id:'echo',name:'Kiku Echo',ready:true,calls:true,kind:'voice',customReference:true,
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
      const result=req.op==='chat' ?
        {role:req.role,finish:'stop',content:req.messages[0].content.includes('exact JSON') ?
          '{"ok":true}' : req.role==='brain' ? '{"facts":[]}' : 'Hello.'} :
        req.text.split(' ').length>2 ? {split:true} :
        {sharedRoles,rate:44100,device:'cuda',pcm:Buffer.alloc(4096,4).toString('base64')};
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

test('interrupting a warm Lab voice drops stale playback without a cold reload', async t=>{
  const {create,children,requests}=lab(t);
  const v=create();
  v.selectLab(selection);
  await v.warmLab();
  const controller=new AbortController();
  const job=v.synthesize('First.',{signal:controller.signal}).next();
  await new Promise(resolve=>setImmediate(resolve));
  controller.abort();
  await assert.rejects(job,/aborted/);
  assert.equal((await Array.fromAsync(v.synthesize('Next.'))).length,1);
  assert.equal(children.length,1);
  assert.deepEqual(requests.map(r=>r.text),['Ready.','First.','Next.']);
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


test('a transcript edit invalidates cached voice prompts without changing the saved reference ID',async t=>{
  const {create,bank,children}=lab(t);
  const v=create();
  v.selectLab({...selection,voice:ref});
  const old=v.draftVoiceKey();
  assert.ok(await v.warmLab());
  writeFileSync(join(bank,'metadata.json'),JSON.stringify({id:ref,name:'Renamed',transcript:'Updated words'}));
  assert.match(v.view().models[0].label,/Renamed/);
  assert.notEqual(v.draftVoiceKey(),old);
  assert.ok(await v.warmLab());
  assert.equal(children.length,2);
  assert.ok(children[0].killed);
  assert.equal(v.state.lab.voice,ref);
  v.stopWorker();
});

test('both local roles serve chat on the same warmed voice worker, then return to dedicated models',async t=>{
  const {create,children,requests}=lab(t,['dialog','brain']);
  const voices=create();
  voices.selectLab(selection);
  const loaded=[],stopped=[];
  const selected={dialog:'chat',brain:'memory'};
  const text={selected,running:new Map(Object.entries(selected)),
    async unload(role){stopped.push(role);this.running.delete(role);},
    async load(id){loaded.push(id);}};
  const mux=new LabBackbone(voices,text,{ports:{dialog:0,brain:0}});
  t.after(()=>mux.close());
  assert.deepEqual(mux.status(),{dialog:'fallback',brain:'fallback'});
  await mux.sync();
  assert.deepEqual(mux.status(),{dialog:'shared',brain:'shared'});
  assert.deepEqual(stopped,['dialog','brain']);
  assert.deepEqual(loaded,[]);
  for(const role of ['dialog','brain']){
    assert.ok(mux.active(role));
    const port=mux.routes.get(role).server.address().port;
    const r=await fetch('http://127.0.0.1:'+port+'/v1/chat/completions',{
      method:'POST',headers:{'content-type':'application/json'},
      body:JSON.stringify({messages:[{role:'user',content:'Good morning'}],stream:role==='dialog'})});
    assert.equal(r.status,200);
    assert.equal((await r.json()).choices[0].message.content,role==='brain'?'{"facts":[]}':'Hello.');
  }
  assert.equal(children.length,1);
  assert.equal(requests.filter(r=>r.op==='chat').length,4);
  voices.stopWorker();
  voices.state.model='amy';
  await mux.sync(undefined,true);
  assert.deepEqual(loaded,['chat','memory']);
  assert.equal(mux.routes.size,0);
});

test('failed Lab chat verification restores only the displaced local model',async t=>{
  const {create}=lab(t,['dialog']);
  const voices=create();
  voices.selectLab(selection);
  voices.labChat=async()=> '{"ok":false}';
  const actions=[];
  const text={selected:{dialog:'chat',brain:'memory'},running:new Map([['dialog',{}],['brain',{}]]),
    async unload(role){actions.push('stop '+role);this.running.delete(role);},
    async load(id){actions.push('load '+id);this.running.set('dialog',{id});}};
  const mux=new LabBackbone(voices,text,{ports:{dialog:0,brain:0}});
  t.after(()=>mux.close());
  await mux.sync();
  assert.deepEqual(actions,['stop dialog','load chat']);
  assert.deepEqual(mux.status(),{dialog:'fallback',brain:'dedicated'});
  assert.equal(mux.routes.size,0);
  voices.stopWorker();
});

test('Lab keeps external roles untouched and detects a stale voice',async t=>{
  const {create}=lab(t,['dialog','brain']);
  const voices=create();
  voices.selectLab(selection);
  const text={selected:{},running:new Map(),async unload(){assert.fail('External worker');}};
  const mux=new LabBackbone(voices,text,{externalBrain:true,ports:{dialog:0,brain:0}});
  t.after(()=>mux.close());
  assert.deepEqual(mux.status(),{dialog:'pending',brain:'external'});
  await mux.sync();
  assert.deepEqual(mux.status(),{dialog:'shared',brain:'external'});
  assert.equal(mux.routes.size,1);
  voices.state.lab={...voices.state.lab};
  assert.equal(mux.active('dialog'),false);
  voices.stopWorker();
});

test('a voice without verified roles never displaces a local text model',async t=>{
  const {create,children}=lab(t);
  const v=create();
  v.selectLab(selection);
  const routes=new LabBackbone(v,{running:new Map([['dialog',{}]]),unload(){assert.fail();}});
  await routes.sync();
  assert.equal(children.length,0);
  assert.equal(routes.routes.size,0);
});

test('long references can preview and save the same ten-second window without altering the source',async t=>{
  const {dir}=lab(t);
  const input=join(dir,'long.wav');
  const pcm=Buffer.alloc(16*44100*2);
  pcm.fill(33,44100*2*3);
  const original=pcmWav(pcm,44100);
  writeFileSync(input,original);
  for(const name of ['preview.wav','saved.wav']) {
    const output=join(dir,name);
    const info=await prepareLocalReference(input,output,{clipStart:3},44100);
    assert.equal(info.duration,10);
    assert.ok(readFileSync(output).subarray(-44100*2*10).every(n=>n===33));
  }
  assert.deepEqual(readFileSync(input),original);
  await assert.rejects(prepareLocalReference(input,join(dir,'invalid.wav'),{clipStart:-1},44100),/Invalid clip/);
});
