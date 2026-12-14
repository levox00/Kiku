import test from 'node:test';
import assert from 'node:assert/strict';
import {TEXT_MODELS, DEFAULT_DIALOG_ID} from '../src/models/text-catalog.js';

const compact = TEXT_MODELS.filter(m => /^dialog-(minicpm5-2b|ministral3-3b|granite42-3b)(-|$)/.test(m.id));

test('small dialogue downloads keep distinct sources, digests and installation paths', () => {
  const sources = {
    'dialog-minicpm5-2b': {Original:'openbmb', Abliterated:'Abiray', Heretic:'saidutta69'},
    'dialog-ministral3-3b': {Original:'mistralai', Unsloth:'unsloth', Abliterated:'mradermacher', 'Original Q8':'mistralai'},
    'dialog-granite42-3b': {Original:'ibm-granite', Abliterated:'mradermacher'},
  };
  assert.equal(compact.length, 9);
  assert.equal(new Set(compact.map(m => m.dir)).size, 9);
  assert.equal(new Set(compact.map(m => m.files[0].sha256)).size, 9);
  for (const [family, editions] of Object.entries(sources)) {
    const rows = compact.filter(m => m.resources.family === family);
    assert.deepEqual(Object.fromEntries(rows.map(m => [m.resources.edition,m.resources.source])), editions);
    for (const m of rows) {
      assert.equal(m.dir, 'text/' + m.id);
      assert.notEqual(m.id, DEFAULT_DIALOG_ID);
      assert.equal(m.role, 'dialog');
      assert.equal(m.backend, 'llama.cpp');
      assert.equal(m.resources.experts, undefined);
      assert.deepEqual(m.pipelines, ['cascade']);
      assert.match(m.revision, /^[a-f0-9]{40}$/);
      assert.equal(m.files.length, 1);
      const [file] = m.files;
      assert.match(file.sha256, /^[a-f0-9]{64}$/);
      assert.equal(file.size, m.resources.downloadBytes);
      if (m.id !== 'dialog-ministral3-3b') {
        assert.equal(m.manualSelection, true);
        assert.match(file.name, /^[\w.-]+-Q4_K_M\.gguf$/);
      }
    }
  }
});

test('existing Ministral Q8 selections and weights remain valid alongside Q4', () => {
  const m = compact.find(m => m.id === 'dialog-ministral3-3b');
  assert.equal(m.files[0].name, 'Ministral-3-3B-Instruct-2512-Q8_0.gguf');
  assert.equal(m.files[0].sha256, '8c2b72eb5861304fcfd5e82f1eddd6efa4115737f4239fd216a028a8852413ef');
  assert.equal(m.manualSelection, false);
  assert.equal(m.vramEstimateMb, 5120);
  assert.equal(m.quantization, 'Q8_0');
});
