import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {CATALOG, PIPELINES, modelById, supportsPipeline, pipelineLabel, ensurePipeline} from '../src/models/catalog.js';
import {ModelManager} from '../src/models/manager.js';

test('every catalog model declares the pipelines it can actually serve', () => {
  for (const m of CATALOG) {
    assert.ok(Array.isArray(m.pipelines), m.id + ' has no pipeline metadata');
    assert.equal(m.pipelines.length === 0, m.support.status === 'download-only', m.id);
    for (const p of m.pipelines) assert.ok(PIPELINES.includes(p), m.id + ' has unknown pipeline ' + p);
  }
});

test('full-duplex speech models are semi-full-duplex, not cascade components', () => {
  for (const m of CATALOG.filter((x) => x.capabilities?.fullDuplex)) {
    assert.ok(supportsPipeline(m, 'semi-full-duplex'), m.id);
    assert.equal(supportsPipeline(m, 'cascade'), false, m.id + ' is not a cascade component');
  }
  assert.equal(pipelineLabel('cascade'), 'the 3-layer cascade');
  assert.equal(pipelineLabel('semi-full-duplex'), 'the semi-full-duplex pipeline');
  assert.equal(supportsPipeline({pipelines:['cascade']}, 'cascade'), true);
  assert.equal(supportsPipeline({pipelines:['cascade']}, 'semi-full-duplex'), false);
});

test('activation rejects a pipeline the model does not support with a clear message', () => {
  const haru=modelById('haru-q6');
  assert.equal(ensurePipeline(haru, 'semi-full-duplex'), 'semi-full-duplex');
  assert.throws(() => ensurePipeline(haru, 'cascade'), /Haru-4B Q6_K does not support the 3-layer cascade/);
  assert.throws(() => ensurePipeline(haru, 'turbo'), /Unknown pipeline/);
});

test('the manager list keeps pipelines on every model', async t => {
  const root=await mkdtemp(join(tmpdir(),'haru-pipelines-'));
  t.after(() => rm(root, {recursive:true, force:true, maxRetries:5, retryDelay:100}));
  const mgr=new ModelManager({root, exe:'speech.exe'});
  mgr.installed=()=>false;
  const list=await mgr.list();
  assert.equal(list.length, CATALOG.length);
  assert.deepEqual(list.map(m => m.pipelines), CATALOG.map(m => m.pipelines));
  assert.deepEqual(modelById('haru-q6').pipelines, ['semi-full-duplex']);
});
