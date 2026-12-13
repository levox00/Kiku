import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, rm, mkdir, writeFile, stat, readFile } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { CATALOG, migrateS2sModelId, modelById, isUsable, isDownloadable, supportsPipeline } from '../src/models/catalog.js';
import { ModelManager } from '../src/models/manager.js';
import { MoshiWorker } from '../src/models/moshi.js';
import { ModelJobs } from '../src/model-jobs.js';

test('all speech catalog entries expose only their implemented live backends and pipelines',()=>{
  const live = new Map([
    ['haru-q6','speechcpp'],['personaplex','moshi'],['moshika','moshi'],['moshiko','moshi'],
  ]);
  const unavailable = new Map([['saturn','blocked'],['minicpm-o','blocked'],['sov-omni-1-mini','download-only']]);
  assert.deepEqual(new Set(CATALOG.map(m=>m.id)),new Set([...live.keys(),...unavailable.keys()]));
  for(const entry of CATALOG){
    if(live.has(entry.id)){
      assert.equal(entry.backend,live.get(entry.id));
      assert.ok(isUsable(entry) && isDownloadable(entry));
      assert.deepEqual(entry.pipelines,['semi-full-duplex']);
    }else{
      assert.equal(entry.support.status,unavailable.get(entry.id));
      assert.equal(isUsable(entry),false);
      assert.equal(isDownloadable(entry),entry.support.status==='download-only');
    }
  }
});

async function fixture(t) {
  const root = await mkdtemp(join(tmpdir(), 'haru-model-test-'));
  t.after(() => rm(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 }));
  return root;
}

test('catalog offers Haru Q6 only and exposes explicit blockers', () => {
  assert.deepEqual(CATALOG.filter(m => m.family === 'Haru-4B').map(m => m.id), ['haru-q6']);
  assert.ok(isUsable(modelById('haru-q6')));
  for (const id of ['haru-q4', 'haru-q5', 'haru-q8', 'haru-torch']) {
    assert.equal(modelById(id), null);
    assert.equal(migrateS2sModelId(id), 'haru-q6');
  }
  assert.equal(migrateS2sModelId('personaplex'), 'personaplex');
  for (const id of ['saturn', 'minicpm-o']) {
    const m = modelById(id);
    assert.equal(m.support.status, 'blocked');
    assert.ok(m.support.reason.length > 40, id + ' needs a concrete blocker');
    assert.equal(isUsable(m), false);
  }
  // moshi.cpp models are integrated as real backends; their limits live in the reason.
  const pp = modelById('personaplex');
  assert.equal(pp.backend, 'moshi');
  assert.ok(isUsable(pp));
  assert.equal(pp.capabilities.voiceCloning, true);
  assert.match(pp.support.reason, /frames\/s/);
  assert.equal(modelById('moshika').support.status, 'experimental');
  assert.equal(modelById('moshika').tool, 'moshi-sts');
  assert.equal(modelById('moshiko').manualDownload, true);
  assert.equal(new Set(CATALOG.map((m) => m.id)).size, CATALOG.length);
});

test('moshi models pin every file and refuse unsupported languages before spawning', async () => {
  for (const id of ['personaplex', 'moshika', 'moshiko']) {
    const m = modelById(id);
    assert.equal(m.backend, 'moshi');
    assert.ok(m.files.length >= (id === 'moshiko' ? 3 : 4));
    for (const f of m.files) {
      assert.match(f.sha256, /^[0-9a-f]{64}$/);
      assert.ok(f.size > 0);
    }
  }
  const w = new MoshiWorker({ exe: 'missing.exe', modelDir: 'missing', modelRoot: 'missing', languages: ['en'] });
  await assert.rejects(w.session({ card: { language: 'de' } }), /EN only/);
  assert.equal(w.running, false);
});

test('external audio download stays out of Kiku inference and recommendation inputs', async (t) => {
  const root = await fixture(t);
  const external = modelById('sov-omni-1-mini');
  assert.equal(isDownloadable(external), true);
  assert.equal(isUsable(external), false);
  assert.equal(supportsPipeline(external, 'semi-full-duplex'), false);
  assert.equal(supportsPipeline(external, 'cascade'), false);
  assert.equal(external.files.filter(f => /^model-.*safetensors$/.test(f.name)).length, 14);
  assert.ok(external.files.every(f => f.size > 0 && /^[a-f0-9]{64}$/.test(f.sha256)));
  const manager = new ModelManager({ root, fetchImpl: () => assert.fail('Unexpected network request') });
  assert.equal((await manager.detail(external.id)).installed, false);
  await assert.rejects(manager.activate(external.id), /external vLLM/i);
  let downloads = 0;
  manager.install = async id => { assert.equal(id, external.id); downloads++; };
  const jobs = new ModelJobs({ manager });
  assert.throws(() => jobs.start('benchmark', external.id), /external vLLM/i);
  assert.throws(() => jobs.start('load', external.id), /external vLLM/i);
  assert.equal(downloads, 0);
  assert.equal(jobs.start('download', external.id).running, true);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(downloads, 1);
  assert.equal(jobs.status().phase, 'done');
});

test('installed() requires every declared file at the exact size', async (t) => {
  const root = await fixture(t);
  const mgr = new ModelManager({ root, exe: 'speech.exe' });
  const m = { dir: 'fake', support: { status: 'supported' }, files: [{ name: 'model.gguf', size: 3 }] };
  await mkdir(join(root, 'models', 'fake'), { recursive: true });
  await writeFile(join(root, 'models', 'fake', 'model.gguf'), 'abc');
  assert.equal(mgr.installed(m), true);
  await writeFile(join(root, 'models', 'fake', 'model.gguf'), 'abcd');
  assert.equal(mgr.installed(m), false);
});

test('downloadFile verifies SHA-256 and reuses a complete file', async (t) => {
  const root = await fixture(t);
  const data = Buffer.from('small model payload');
  const sha256 = createHash('sha256').update(data).digest('hex');
  let calls = 0;
  const mgr = new ModelManager({ root, exe: 'speech.exe', fetchImpl: async () => { calls++; return new Response(data, { status: 200, headers: { 'content-length': String(data.length) } }); } });
  const m = { id: 'fake', repo: 'owner/repo', dir: 'fake' };
  const f = { name: 'weights.gguf', size: data.length, sha256 };
  const first = await mgr.downloadFile(m, f, {});
  assert.equal(first.bytes, data.length);
  assert.deepEqual(await readFile(join(root, 'models', 'fake', 'weights.gguf')), data);
  const second = await mgr.downloadFile(m, f, {});
  assert.equal(second.skipped, true);
  assert.equal(calls, 1);
});

test('multi-file download reports whole-model progress across reused and resumed files', async t => {
  const root=await fixture(t),first=Buffer.from('abc'),second=Buffer.from('defghij');
  const hash=data=>createHash('sha256').update(data).digest('hex');
  const m={id:'fake',repo:'owner/repo',dir:'fake',files:[{name:'a.bin',size:first.length,sha256:hash(first)},{name:'b.bin',size:second.length,sha256:hash(second)}]};
  await mkdir(join(root,'models','fake'),{recursive:true});
  await writeFile(join(root,'models','fake','a.bin'),first);
  await writeFile(join(root,'models','fake','b.bin.part'),second.subarray(0,2));
  let range;
  const mgr=new ModelManager({root,exe:'speech.exe',fetchImpl:async(_url,options)=>{range=options.headers.Range;return new Response(second.subarray(2),{status:206,headers:{'content-length':String(second.length-2)}});}});
  const progress=[];await mgr.downloadFiles(m,{onProgress:p=>progress.push(p)});
  assert.equal(range,'bytes=2-');
  assert.ok(progress.some(p=>p.fileIndex===2&&p.received===5&&p.total===10));
  assert.ok(progress.every((p,i)=>i===0||p.received>=progress[i-1].received));
  assert.equal(progress.at(-1).phase,'verify');assert.equal(progress.at(-1).percent,1);
  assert.deepEqual(await readFile(join(root,'models','fake','b.bin')),second);
});

test('unknown model size remains indeterminate instead of reporting a false percentage', async t => {
  const root=await fixture(t),data=Buffer.from('payload');
  const mgr=new ModelManager({root,exe:'speech.exe',fetchImpl:async()=>new Response(data)});
  const progress=[];await mgr.downloadFiles({id:'fake',repo:'owner/repo',dir:'fake',files:[{name:'a.bin'}]},{onProgress:p=>progress.push(p)});
  assert.ok(progress.length>0);assert.ok(progress.every(p=>p.percent===null&&p.total===null));
  await assert.rejects(mgr.downloadFiles({id:'missing'}),/no downloadable files/i);
});

test('single-file progress uses the HTTP content length when catalog size is unknown', async t => {
  const root=await fixture(t),data=Buffer.from('payload');
  const mgr=new ModelManager({root,exe:'speech.exe',fetchImpl:async()=>new Response(data,{headers:{'content-length':String(data.length)}})});
  const progress=[];await mgr.downloadFiles({id:'fake',repo:'owner/repo',dir:'fake',files:[{name:'a.bin'}]},{onProgress:p=>progress.push(p)});
  assert.ok(progress.some(p=>p.total===data.length&&p.percent===0));
  assert.equal(progress.at(-1).percent,1);
});

test('corrupt download is rejected and never published', async (t) => {
  const root = await fixture(t);
  const data = Buffer.from('payload');
  const mgr = new ModelManager({ root, exe: 'speech.exe', fetchImpl: async () => new Response(data, { status: 200, headers: { 'content-length': String(data.length) } }) });
  const m = { id: 'fake', repo: 'owner/repo', dir: 'fake' };
  await assert.rejects(mgr.downloadFile(m, { name: 'w.gguf', size: data.length, sha256: '0'.repeat(64) }, {}), /SHA-256/);
  await assert.rejects(stat(join(root, 'models', 'fake', 'w.gguf')), /ENOENT/);
});

test('init never silently replaces a saved selection whose files are missing', async (t) => {
  const root = await fixture(t);
  const dataDir = join(root, 'data');
  await mkdir(dataDir, { recursive: true });
  await writeFile(join(dataDir, 'model-state.json'), JSON.stringify({ active: 'haru-q6' }));
  const mgr = new ModelManager({ root, dataDir, exe: 'speech.exe' });
  mgr.catalog = [{ id: 'tiny', label: 'Tiny', dir: 'tiny', files: [{ name: 'a.bin', size: 1 }], support: { status: 'supported' } }];
  await mkdir(join(root, 'models', 'tiny'), { recursive: true });
  await writeFile(join(root, 'models', 'tiny', 'a.bin'), 'x');
  const cur = await mgr.init({ autoLoad: false });
  assert.equal(cur.id, null);
  assert.match(cur.lastError, /selected/i);
  assert.equal(mgr.activeId, null);
});

test('activation unloads first, persists the new selection and reports rollback', async (t) => {
  const root = await fixture(t);
  const mgr = new ModelManager({ root, exe: 'speech.exe', gpuProbe: async () => ({ total: 12227, used: 1400, free: 10827, util: 5 }) });
  mgr.installed = () => true;
  const events = [];
  let failTarget = null;
  mgr.unload = async () => { events.push('unload'); mgr.client = null; };
  mgr.load = async (id) => {
    events.push('load:' + id);
    if (failTarget === id) throw new Error('simulated load failure');
    mgr.client = { id };
    return { loadMs: 1, info: null };
  };
  mgr.activeId = 'personaplex';
  mgr.client = { id: 'personaplex' };
  const ok = await mgr.activate('haru-q6');
  assert.equal(ok.changed, true);
  assert.equal(mgr.activeId, 'haru-q6');
  assert.deepEqual(events, ['unload', 'load:haru-q6']);
  assert.deepEqual(JSON.parse(await readFile(join(root, 'data', 'model-state.json'), 'utf8')).active, 'haru-q6');

  events.length = 0;
  failTarget = 'personaplex';
  await assert.rejects(mgr.activate('personaplex'), /previous model was restored/i);
  assert.equal(mgr.activeId, 'haru-q6', 'rollback keeps the previously working model selected');
  assert.deepEqual(events, ['unload', 'load:personaplex', 'unload', 'load:haru-q6']);
});

test('activation is rejected while another switch is in progress', async (t) => {
  const root = await fixture(t);
  const mgr = new ModelManager({ root, exe: 'speech.exe', gpuProbe: async () => ({ total: 12227, used: 1400, free: 10827, util: 5 }) });
  mgr.installed = () => true;
  mgr.switching = true;
  await assert.rejects(mgr.activate('haru-q6'), /already in progress/i);
});
test('a failed load does not resurrect a previously unloaded model', async (t) => {
  const root = await fixture(t);
  const mgr = new ModelManager({root,exe:'speech.exe',gpuProbe:async()=>({total:12227,used:1000,free:11227,util:0})});
  mgr.installed = () => true;
  mgr.activeId = 'haru-q6'; mgr.client = null;
  const loads=[];mgr.unload=async()=>{};
  mgr.load=async id=>{loads.push(id);throw new Error('test failure');};
  await assert.rejects(mgr.activate('personaplex'), /could not be loaded/i);
  assert.deepEqual(loads,['personaplex']);
  assert.equal(mgr.client,null);
});
test('automatic fallback loads a smaller model but keeps the saved selection', async (t) => {
  const root = await fixture(t);
  const gpu = { total: 12227, used: 6927, free: 5300, util: 5 };
  const mgr = new ModelManager({ root, dataDir: join(root, 'data'), exe: 'speech.exe', gpuProbe: async () => gpu });
  mgr.installed = () => true;
  mgr.catalog = [modelById('personaplex'), {...modelById('moshika'), vramEstimateMb:4600}];
  mgr.unload = async () => { mgr.client = null; };
  mgr.load = async (id) => { mgr.client = { id }; return { loadMs: 1, info: null }; };
  mgr.activeId = 'personaplex';
  mgr.client = { id: 'personaplex' };
  mgr.preferredId = 'personaplex';
  const result = await mgr.activate('personaplex', { force: true });
  assert.equal(result.changed, true);
  assert.equal(result.degraded, true);
  assert.equal(mgr.activeId, 'moshika');
  assert.equal(mgr.preferredId, 'personaplex');
  const state = JSON.parse(await readFile(join(root, 'data', 'model-state.json'), 'utf8'));
  assert.deepEqual([state.active, state.preferred], ['moshika', 'personaplex']);
  assert.equal(result.model.preferredLabel, 'NVIDIA PersonaPlex 7B');
  assert.equal(result.model.degraded.from, 'personaplex');
});

test('automatic switching never selects a quantization above the saved model', async (t) => {
  const root = await fixture(t);
  const gpu = { total: 12227, used: 3227, free: 9000, util: 5 };
  const mgr = new ModelManager({ root, dataDir: join(root, 'data'), exe: 'speech.exe', gpuProbe: async () => gpu });
  mgr.installed = () => true;
  mgr.unload = async () => { mgr.client = null; };
  mgr.load = async (id) => { mgr.client = { id }; return { loadMs: 1, info: null }; };
  mgr.activeId = 'personaplex';
  mgr.client = { id: 'personaplex' };
  mgr.preferredId = 'personaplex';
  const result = await mgr.activate('haru-q6', { auto: true, force: true });
  assert.equal(result.changed, true);
  assert.equal(mgr.activeId, 'personaplex', 'the saved model stays the ceiling');
  assert.equal(mgr.preferredId, 'personaplex');
});

test('health() keeps the GPU probe callable for automatic fallback', async (t) => {
  const root = await fixture(t);
  const gpu = { total: 12227, used: 11727, free: 500, util: 95 };
  const mgr = new ModelManager({ root, dataDir: join(root, 'data'), exe: 'speech.exe', gpuProbe: async () => gpu });
  mgr.installed = () => true;
  mgr.unload = async () => { mgr.client = null; };
  mgr.load = async (id) => { mgr.client = { id }; return { loadMs: 1, info: null }; };
  mgr.activeId = 'personaplex';
  mgr.client = { id: 'personaplex' };
  mgr.preferredId = 'personaplex';
  mgr.loadedUsageMb = 9200;
  await mgr.health();
  assert.equal(typeof mgr.gpuProbe, 'function');
  assert.equal(typeof mgr.gpu, 'object', 'the last GPU reading stays available for /model');
  await assert.doesNotReject(mgr.enforceHeadroom({ busy: false, reason: 'test', restore: false }));
});

test('enforceHeadroom reports pressure when Haru has no smaller variant and is disabled by setAutoDegrade(false)', async (t) => {
  const root = await fixture(t);
  const probes = [{ total: 12227, used: 11727, free: 500, util: 95 }, { total: 12227, used: 3227, free: 9000, util: 10 }];
  let n = 0;
  const mgr = new ModelManager({ root, dataDir: join(root, 'data'), exe: 'speech.exe', gpuProbe: async () => probes[Math.min(n++, probes.length - 1)] });
  mgr.installed = () => true;
  mgr.unload = async () => { mgr.client = null; };
  mgr.load = async (id) => { mgr.client = { id }; return { loadMs: 1, info: null }; };
  mgr.activeId = 'haru-q6';
  mgr.client = { id: 'haru-q6' };
  mgr.preferredId = 'haru-q6';
  mgr.loadedUsageMb = 8200;
  const result = await mgr.enforceHeadroom({ immediate: true });
  assert.equal(result.changed, false);
  assert.equal(result.pressure, true);
  assert.match(result.reason, /No smaller installed model/);
  assert.equal(mgr.activeId, 'haru-q6');
  assert.equal(mgr.preferredId, 'haru-q6');
  await mgr.setAutoDegrade(false);
  const off = await mgr.enforceHeadroom({ immediate: true });
  assert.equal(off.skipped, 'disabled');
  const state = JSON.parse(await readFile(join(root, 'data', 'model-state.json'), 'utf8'));
  assert.equal(state.autoDegrade, false);
});

test('init migrates retired Haru selections and persists Q6', async (t) => {
  const root = await fixture(t);
  const dataDir = join(root, 'data');
  await mkdir(dataDir, { recursive: true });
  await writeFile(join(dataDir, 'model-state.json'), JSON.stringify({ active: 'haru-q4', preferred: 'haru-q5', autoDegrade: false }));
  const mgr = new ModelManager({ root, dataDir, exe: 'speech.exe', gpuProbe: async () => ({ total: 12227, used: 1400, free: 10827, util: 5 }) });
  mgr.installed = () => true;
  mgr.load = async (id) => { mgr.client = { id }; return { loadMs: 1, info: null }; };
  const cur = await mgr.init();
  assert.equal(cur.id, 'haru-q6');
  assert.equal(cur.preferredId, 'haru-q6');
  const state = JSON.parse(await readFile(join(dataDir, 'model-state.json'), 'utf8'));
  assert.deepEqual([state.active, state.preferred, state.autoDegrade], ['haru-q6', 'haru-q6', false]);
});

test('PersonaPlex prompt includes the scoped brain context and preserves the character',()=>{
  const w=new MoshiWorker({exe:'unused',modelDir:'unused',modelRoot:'unused'});
  const prompt=w.systemPrompt({name:'Haru',description:'A curious friend',language:'en'},{memoryBrief:'Alex likes black coffee.',stable:{traits:'warm'}});
  assert.match(prompt,/Alex likes black coffee/);assert.match(prompt,/curious friend/);assert.match(prompt,/Haru/);
});
