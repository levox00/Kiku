import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp, mkdir, writeFile, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {cascadeComponents, mergeModelRoster, findAsrGguf} from '../src/models/cascade.js';
import {recommend} from '../src/recommend.js';

async function fixture(t){
  const root=await mkdtemp(join(tmpdir(),'haru-components-'));
  t.after(()=>rm(root,{recursive:true,force:true,maxRetries:5,retryDelay:100}));
  return root;
}
const healthy=(url)=>Promise.resolve({ok:String(url).includes(':8081/health')});
const down=()=>Promise.resolve({ok:false});

test('cascade components report real paths, install state and runtime health', async t => {
  const root=await fixture(t), local=join(root,'local'), models=join(root,'Brain_Cascade_Starter','models');
  await mkdir(join(models,'dialog'),{recursive:true});
  await mkdir(join(models,'brain'),{recursive:true});
  await mkdir(join(models,'tts'),{recursive:true});
  await writeFile(join(models,'dialog','Qwen3.5-4B-heretic-Q8_0.gguf'),'x');
  await writeFile(join(models,'brain','Qwen3.5-2B-Q8_0.gguf'),'x');
  await writeFile(join(models,'tts','de_DE-thorsten-medium.onnx'),'x');
  await writeFile(join(models,'tts','de_DE-thorsten-medium.onnx.json'),'{}');
  // The speech.cpp cache folder is a hash: discovery must not hardcode it.
  await mkdir(join(local,'speech.cpp','models','deadbeef1234'),{recursive:true});
  await writeFile(join(local,'speech.cpp','models','deadbeef1234','parakeet-tdt-0.6b-v3-q8_0.gguf'),'gguf');
  const piper=join(root,'piper.exe');
  await writeFile(piper,'');
  const settings={cascadeAsrModel:'parakeet-tdt-0.6b-v3:q8_0',cascadeDialogModel:'Qwen3.5-4B-heretic-Q8_0',cascadeBrainModel:'Qwen3.5-2B-Q8_0',cascadeTtsModel:'Brain_Cascade_Starter/models/tts/de_DE-thorsten-medium.onnx'};
  const rows=await cascadeComponents({root,env:{LOCALAPPDATA:local},settings,fetchImpl:healthy,piperExe:piper});
  const byId=Object.fromEntries(rows.map((r)=>[r.id,r]));
  assert.equal(rows.length,4);
  assert.ok(rows.every((r)=>r.component===true && typeof r.role==='string'));
  assert.ok(rows.every((r)=>Array.isArray(r.pipelines) && r.pipelines.length===1 && r.pipelines[0]==='cascade'));
  assert.equal(byId['cascade-asr'].installed,true);
  assert.match(byId['cascade-asr'].path,/deadbeef1234/);
  assert.equal(byId['cascade-asr'].backend,'speech.cpp');
  assert.deepEqual(byId['cascade-asr'].languages,['de','en','multi']);
  assert.equal(byId['cascade-dialog'].loaded,false,'health alone does not identify a model');
  assert.equal(byId['cascade-brain'].loaded,false,'8082 is not running');
  assert.equal(byId['cascade-tts'].loaded,false,'piper exists');
  assert.equal(byId['cascade-dialog'].active,false,'a settings string alone does not prove which model is running');
});

test('missing files and runtimes are reported, never copied or invented', async t => {
  const root=await fixture(t);
  const rows=await cascadeComponents({root,env:{LOCALAPPDATA:join(root,'nothing')},settings:{},fetchImpl:down,piperExe:join(root,'no-piper.exe')});
  for(const row of rows){
    assert.equal(row.installed,false,row.id);
    assert.equal(row.loaded,false,row.id);
    assert.equal(row.active,false,row.id);
    assert.equal(row.support.status,'missing',row.id);
  }
  assert.equal(rows.find((r)=>r.id==='cascade-asr').path,null);
  assert.match(rows.find((r)=>r.id==='cascade-dialog').path,/Brain_Cascade_Starter/);
});

test('the ASR GGUF is discovered anywhere under the speech.cpp cache', async t => {
  const root=await fixture(t), dir=join(root,'speech.cpp','models');
  await mkdir(join(dir,'aa','bb'),{recursive:true});
  await writeFile(join(dir,'aa','bb','parakeet-tdt-0.6b-v3-f16.gguf'),'x');
  assert.match(findAsrGguf(dir),/aa[\\/]bb/);
  assert.equal(findAsrGguf(join(root,'missing')),null);
});

test('the roster merges manager models and components without duplicates', async t => {
  const root=await fixture(t);
  const components=await cascadeComponents({root,env:{},settings:{},fetchImpl:down,piperExe:''});
  const models=[{id:'haru-q4',label:'Haru Q4',pipelines:['semi-full-duplex']}];
  const merged=mergeModelRoster(models,components);
  assert.equal(merged.length,1+components.length);
  assert.equal(new Set(merged.map((m)=>m.id)).size,merged.length);
  assert.equal(mergeModelRoster([...models,components[0]],components).length,1+components.length,'a repeated component is not duplicated');
});

test('cascade recommendation now sees the real components', async t => {
  const root=await fixture(t), local=join(root,'local'), models=join(root,'Brain_Cascade_Starter','models');
  for(const d of ['dialog','brain','tts'])await mkdir(join(models,d),{recursive:true});
  await writeFile(join(models,'dialog','Qwen3.5-4B-heretic-Q8_0.gguf'),'x');
  await writeFile(join(models,'brain','Qwen3.5-2B-Q8_0.gguf'),'x');
  await writeFile(join(models,'tts','de_DE-thorsten-medium.onnx'),'x');
  await writeFile(join(models,'tts','de_DE-thorsten-medium.onnx.json'),'{}');
  await mkdir(join(local,'speech.cpp','models','hash'),{recursive:true});
  await writeFile(join(local,'speech.cpp','models','hash','parakeet-tdt-0.6b-v3-q8_0.gguf'),'x');
  const rows=await cascadeComponents({root,env:{LOCALAPPDATA:local},settings:{},fetchImpl:down,piperExe:''});
  const options={gpu:{total:12227,used:1400,free:10827},catalog:rows,installed:rows.filter((r)=>r.installed).map((r)=>r.id),pipeline:'cascade'};
  assert.deepEqual(recommend({...options,language:'en'}).models,[],'the German-only Piper voice cannot answer in English');
  const rec=recommend({...options,language:'auto'});
  assert.deepEqual(rec.choices[0].languages,['de']);
  assert.deepEqual(recommend({...options,language:'de'}).models,rec.models);
  assert.equal(rec.kind,'cascade');
  assert.equal(rec.models.length,3);
  assert.ok(rec.models.includes('cascade-dialog'),'the 4B dialog model is the conversation layer');
  assert.ok(!rec.models.includes('cascade-brain'),'the 2B brain builder stays out of the voice cascade');
  assert.ok(rec.vramEstimateMb>0);
  assert.match(rec.why,/ASR Parakeet/);
  const none=recommend({gpu:{total:12227,free:10827},catalog:rows.map((r)=>({...r,installed:false,support:{status:'missing'}})),installed:[],pipeline:'cascade'});
  assert.deepEqual(none.models,[]);
});
