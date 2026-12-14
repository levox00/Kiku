import test from 'node:test';
import assert from 'node:assert/strict';
import {TEXT_MODELS, DEFAULT_DIALOG_ID} from '../src/models/text-catalog.js';

test('LFM3 editions are independent local conversation downloads outside the MoE group', () => {
  const family = TEXT_MODELS.filter(m => m.id.startsWith('dialog-lfm3-'));
  assert.deepEqual(family.map(m => m.resources.edition), ['Original', 'Abliterated', 'Uncensored']);
  assert.deepEqual(family.map(m => m.resources.source), ['LiquidAI', 'Vortecks', 'AtomicChat']);
  assert.deepEqual(family.map(m => m.quantization), ['Q6_K', 'Q6_K', 'AD-Q6_K']);
  assert.equal(new Set(family.map(m => m.dir)).size, 3);
  assert.equal(new Set(family.map(m => m.files[0].sha256)).size, 3);
  for (const model of family) {
    const {id, resources, files} = model;
    assert.equal(id, 'dialog-lfm3-1.7b-' + resources.edition.toLowerCase());
    assert.notEqual(id, DEFAULT_DIALOG_ID);
    assert.equal(model.role, 'dialog');
    assert.equal(model.manualSelection, true);
    assert.equal(model.backend, 'llama.cpp');
    assert.equal(model.license, 'LFM-1.0');
    assert.deepEqual(model.pipelines, ['cascade']);
    assert.equal(resources.experts, undefined);
    assert.equal(model.dir, 'text/' + id);
    assert.match(model.revision, /^[0-9a-f]{40}$/);
    assert.equal(files.length, 1);
    assert.match(files[0].name, /^LFM3-1\.7B[\w.-]*-Q6_K\.gguf$/);
    assert.match(files[0].sha256, /^[0-9a-f]{64}$/);
    assert.equal(files[0].size, resources.downloadBytes);
    assert.ok(resources.downloadBytes > 0 && resources.downloadBytes < model.vramEstimateMb * 1024**2);
  }
});
