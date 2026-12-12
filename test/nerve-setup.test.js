import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, mkdir, writeFile, rm, readFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { freshCascade, installNerve, nerveModels } from '../setup/nerve-models.mjs';
import { cascadeOverrides } from '../setup/config.mjs';

async function temp(t) {
  const root=await mkdtemp(join(tmpdir(),'nerve-install-'));
  t.after(()=>rm(root,{recursive:true,force:true}));
  return root;
}

test('fresh setup skips existing settings, previous installs and external providers', async t=>{
  const root=await temp(t);
  assert.equal(freshCascade(root,{}),true);
  for (const key of ['HARU_DIALOG_URL','HARU_ASR_MODEL','KIKU_SOV_OMNI_URL']) {
    assert.equal(freshCascade(root,{[key]:'active'}),false);
    await writeFile(join(root,'.env'),key+'=active\n');
    assert.equal(freshCascade(root,{}),false);
    await writeFile(join(root,'.env'),'# '+key+'=ignored\n');
  }
  assert.equal(freshCascade(root,{}),true);
  for (const file of ['tts-voices.json','asr-model.json','cascade-text-models.json','model-state.json','control-settings.json','studio.sqlite','tools.json']) {
    const dir=file==='tools.json'?join(root,'setup'):join(root,'data','companion-studio');
    await mkdir(dir,{recursive:true});
    const path=join(dir,file);
    await writeFile(path,'existing');
    assert.equal(freshCascade(root,{}),false,file);
    assert.equal(await readFile(path,'utf8'),'existing');
    await rm(path);
  }
});

test('launcher preserves configured models and never forwards a key to another provider',()=>{
  const config={HARU_DIALOG_URL:'https://example.test/chat',HARU_DIALOG_MODEL:'other',HARU_DIALOG_KEY:'sample',
    HARU_ASR_MODEL:'local',HARU_ASR_DEVICE:'cpu'};
  assert.deepEqual(cascadeOverrides(config,{}),config);
  assert.equal(cascadeOverrides(config,{HARU_DIALOG_URL:'http://127.0.0.1:8081'}).HARU_DIALOG_KEY,'');
  assert.equal(cascadeOverrides(config,{HARU_DIALOG_KEY:'different'}).HARU_DIALOG_KEY,'sample');
  assert.throws(()=>cascadeOverrides({HARU_DIALOG_URL:'http://example.test'},{}),/HTTPS/);
  assert.throws(()=>cascadeOverrides({HARU_DIALOG_URL:'https://x@example.test'},{}),/HTTPS/);
  assert.deepEqual(cascadeOverrides({HARU_DIALOG_KEY:'sample'},{}),{});
});

test('installer checks hashes, disk budget and completion for each pinned default in sequence',async t=>{
  const root=await temp(t);
  const bytes=nerveModels.flatMap(m=>m.files).reduce((n,f)=>n+f.size,0);
  const logs=[],downloads=[];
  const manager={root,dirFor:m=>join(root,m.dir),installed:()=>true,
    async downloadFiles(m,{onProgress}){downloads.push(m.id); onProgress({percent:1});}};
  const budget=bytes+512*1024**2;
  const opts={log:line=>logs.push(line),space:async()=>({bavail:budget-1,bsize:1})};
  await assert.rejects(installNerve(manager,opts),/disk space/);
  assert.deepEqual(downloads,[]);
  const m=nerveModels[0];
  await mkdir(manager.dirFor(m),{recursive:true});
  await writeFile(join(manager.dirFor(m),m.files[0].name+'.part'),'x');
  await installNerve(manager,opts);
  assert.deepEqual(downloads,['asr-nemotron35-stream','dialog-qwen3-0.6b-f32','tts-voxcpm2']);
  assert.ok(logs.every(line=>!line.includes('undefined')));
  assert.equal(logs.filter(line=>line.endsWith('100%')).length,3);
  downloads.length=0;
  await assert.rejects(installNerve({...manager,installed:()=>false},opts),/Incomplete/);
  assert.equal(downloads.length,1);
  const controller=new AbortController();
  controller.abort();
  await assert.rejects(installNerve(manager,{...opts,signal:controller.signal}),{name:'AbortError'});
  assert.equal(downloads.length,1);
});
