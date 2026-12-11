import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {powerSettings, mergePowerSettings, effectiveLanguage} from '../src/power-settings.js';
import {ModelManager} from '../src/models/manager.js';

test('power settings keep the historic idle defaults and add the downgrade knobs', () => {
  const d=powerSettings();
  assert.equal(d.idleUnloadMinutes,15);
  assert.equal(d.callIdleMinutes,5);
  assert.equal(d.autoDowngrade,true);
  assert.equal(d.asrSidecar,false);
  assert.equal(d.vramReserveMb,512);
  assert.equal(d.minFreeVramMb,1024);
  assert.equal(d.pressureUtilPercent,90);
  assert.equal(d.pressureFreeVramMb,2048);
  assert.equal(d.pressureHits,2);
  assert.equal(d.restoreHits,4);
});

test('an existing settings file without the new keys stays backward compatible', () => {
  const d=powerSettings({idleUnloadMinutes:30,callIdleMinutes:7},{autoDowngrade:false,vramReserveMb:700});
  assert.equal(d.idleUnloadMinutes,30);
  assert.equal(d.callIdleMinutes,7);
  assert.equal(d.autoDowngrade,false,'the manager value wins when the file has no autoDowngrade');
  assert.equal(d.vramReserveMb,700);
});

test('invalid stored values fall back instead of corrupting the manager', () => {
  const d=powerSettings({pressureHits:0,vramReserveMb:'x',asrSidecar:'yes'});
  assert.equal(d.pressureHits,2);
  assert.equal(d.vramReserveMb,512);
  assert.equal(d.asrSidecar,false);
});

test('merge validates ranges, booleans and ignores unknown keys', () => {
  const base=powerSettings();
  assert.equal(mergePowerSettings(base,{autoDowngrade:false}).autoDowngrade,false);
  assert.equal(mergePowerSettings(base,{asrSidecar:true}).asrSidecar,true);
  assert.equal(mergePowerSettings(base,{vramReserveMb:1024}).vramReserveMb,1024);
  assert.throws(()=>mergePowerSettings(base,{pressureUtilPercent:101}),/between 0 and 100/);
  assert.throws(()=>mergePowerSettings(base,{autoDowngrade:'yes'}),/true or false/);
  assert.throws(()=>mergePowerSettings(base,{asrSidecar:1}),/true or false/);
  assert.deepEqual(mergePowerSettings(base,{nonsense:1}),base);
});

test('target user id defaults empty, round-trips and rejects non-snowflakes', () => {
  assert.equal(powerSettings().targetUserId, '');
  const saved=mergePowerSettings(powerSettings(), {targetUserId:'123456789012345678'});
  assert.equal(saved.targetUserId, '123456789012345678');
  assert.equal(mergePowerSettings(saved, {targetUserId:''}).targetUserId, '');
  assert.throws(() => mergePowerSettings(saved, {targetUserId:'123'}), /17-20/);
  assert.throws(() => mergePowerSettings(saved, {targetUserId:'x'.repeat(18)}), /17-20/);
  assert.throws(() => mergePowerSettings(saved, {targetUserId:'1'.repeat(21)}), /17-20/);
});

test('target user id survives a restart of the settings reader', () => {
  assert.equal(powerSettings({targetUserId:'123456789012345678'}).targetUserId, '123456789012345678');
  assert.equal(powerSettings({targetUserId:'not-a-snowflake'}).targetUserId, '');
});

test('listening defaults to everyone and validates the allow-list', () => {
  const d=powerSettings();
  assert.equal(d.listenAll,true);
  assert.deepEqual(d.listenUserIds,[]);
  const limited=mergePowerSettings(d,{listenAll:false,listenUserIds:['123456789012345678','123456789012345678','223456789012345678']});
  assert.equal(limited.listenAll,false);
  assert.deepEqual(limited.listenUserIds,['123456789012345678','223456789012345678'],'ids are unique');
  assert.throws(() => mergePowerSettings(d,{listenAll:'no'}), /true or false/);
  assert.throws(() => mergePowerSettings(d,{listenUserIds:'123'}), /list/);
  assert.throws(() => mergePowerSettings(d,{listenUserIds:['123']}), /17-20/);
  const tooMany=Array.from({length:51},(_,i)=>String(100000000000000000n+BigInt(i)));
  assert.throws(() => mergePowerSettings(d,{listenUserIds:tooMany}), /50/);
});

test('stored listening values are sanitized on read', () => {
  const d=powerSettings({listenAll:'yes',listenUserIds:['123456789012345678','bad','123456789012345678']});
  assert.equal(d.listenAll,true);
  assert.deepEqual(d.listenUserIds,['123456789012345678']);
});

test('enforceHeadroom reads the applied thresholds instead of hardcoded values', async t => {
  const root=await mkdtemp(join(tmpdir(),'haru-power-'));
  t.after(()=>rm(root,{recursive:true,force:true,maxRetries:5,retryDelay:100}));
  const gpu={total:12227,used:4227,free:8000,util:40};
  const mgr=new ModelManager({root,dataDir:join(root,'data'),exe:'speech.exe',gpuProbe:async()=>gpu});
  mgr.installed=()=>true;
  mgr.unload=async()=>{mgr.client=null;};
  mgr.load=async(id)=>{mgr.client={id};return {loadMs:1,info:null};};
  mgr.activeId='haru-q6';mgr.client={id:'haru-q6'};mgr.preferredId='haru-q6';mgr.loadedUsageMb=8200;
  // With the historic thresholds this GPU is calm; an 8 GB floor makes it pressured.
  mgr.applyPowerSettings({minFreeVramMb:8192,pressureHits:1});
  const r=await mgr.enforceHeadroom({});
  assert.equal(r.pressure,true);
  assert.equal(r.changed,false);
  assert.equal(mgr.activeId,'haru-q6');
});

test('autoDowngrade=false disables enforceHeadroom after settings are applied', async t => {
  const root=await mkdtemp(join(tmpdir(),'haru-power-off-'));
  t.after(()=>rm(root,{recursive:true,force:true,maxRetries:5,retryDelay:100}));
  const mgr=new ModelManager({root,dataDir:join(root,'data'),exe:'speech.exe',gpuProbe:async()=>({total:12227,used:11727,free:500,util:95})});
  mgr.client={id:'haru-q6'};mgr.activeId='haru-q6';
  mgr.applyPowerSettings({autoDowngrade:false});
  assert.equal((await mgr.enforceHeadroom({immediate:true})).skipped,'disabled');
});

test('duplex and cascadeEnabled are one architecture switch with cascade as default', () => {
  const defaults = powerSettings({}, {});
  assert.equal(defaults.duplex, false);
  assert.equal(defaults.cascadeEnabled, true);
  const legacy = powerSettings({ cascadeEnabled: false }, {});
  assert.equal(legacy.duplex, true);
  const duplex = mergePowerSettings(defaults, { duplex: true });
  assert.equal(duplex.cascadeEnabled, false);
  assert.equal(mergePowerSettings(duplex, { cascadeEnabled: true }).duplex, false);
  assert.throws(() => mergePowerSettings(defaults, { duplex: 'yes' }), /Duplex/);
});

test('cascade TTS defaults to the installed thorsten Piper voice', () => {
  assert.match(powerSettings().cascadeTtsModel, /de_DE-thorsten-medium\.onnx$/);
});

test('language mode defaults to auto, validates and resolves per-model overrides', () => {
  const d=powerSettings();
  assert.equal(d.languageMode,'auto');
  assert.deepEqual(d.modelLanguages,{});
  const forced=mergePowerSettings(d,{languageMode:'de'});
  assert.equal(forced.languageMode,'de');
  assert.equal(effectiveLanguage(forced,'haru-q4'),'de');
  const overridden=mergePowerSettings(forced,{modelLanguages:{'haru-q4':'en','haru-q8':'auto'}});
  assert.equal(effectiveLanguage(overridden,'haru-q4'),'en','an explicit per-model override wins');
  assert.equal(effectiveLanguage(overridden,'haru-q8'),'de','auto inherits the global mode');
  assert.equal(effectiveLanguage({languageMode:'auto'},'haru-q4'),'auto');
  assert.throws(() => mergePowerSettings(d,{languageMode:'xx'}), /Language must be auto or one of/);
  assert.throws(() => mergePowerSettings(d,{modelLanguages:{'haru-q4':'xx'}}), /Language for haru-q4/);
  assert.throws(() => mergePowerSettings(d,{modelLanguages:[]}), /must be an object/);
});


test('dialog GPU offload settings persist validated limits independently of the backend', () => {
  assert.equal(powerSettings().dialogGpuLayers, 99);
  assert.equal(powerSettings({dialogGpuLayers:'26'}).dialogGpuLayers, 99);
  const updated=mergePowerSettings(powerSettings(),{dialogBackend:'cuda',dialogGpuLayers:26});
  assert.equal(powerSettings(updated).dialogGpuLayers,26);
  assert.equal(powerSettings(updated).dialogBackend,'cuda');
  const cpu=powerSettings(mergePowerSettings(updated,{dialogBackend:'cpu'}));
  assert.equal(cpu.dialogBackend,'cpu');
  assert.equal(cpu.dialogGpuLayers,26);
  assert.equal(mergePowerSettings(updated,{dialogGpuLayers:22}).dialogGpuLayers,22);
  assert.equal(powerSettings(mergePowerSettings(updated,{dialogGpuLayers:12})).dialogGpuLayers,12);
  assert.throws(()=>mergePowerSettings(updated,{dialogGpuLayers:0}), /Choose 12, 22 or 26 layers/);
  assert.throws(()=>mergePowerSettings(updated,{dialogGpuLayers:24.5}), /Choose 12, 22 or 26 layers/);
});
