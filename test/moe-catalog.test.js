import test from 'node:test';
import assert from 'node:assert/strict';
import {join} from 'node:path';
import {TEXT_MODELS, DEFAULT_DIALOG_ID} from '../src/models/text-catalog.js';
import {TextModels} from '../src/models/text-manager.js';

const moe = TEXT_MODELS.filter(m => m.id.startsWith('dialog-moe-'));

test('MoE families expose separate opt-in dialog bundles with pinned GGUF files', () => {
  const groups = Object.groupBy(moe, m => m.resources.family);
  assert.equal(Object.keys(groups).length, 5);
  assert.equal(new Set(moe.map(m => m.dir)).size, 15);
  assert.equal(new Set(moe.map(m => m.files[0].sha256)).size, 15);
  for (const [family, entries] of Object.entries(groups)) {
    assert.deepEqual(entries.map(m => m.resources.edition), ['Original','Unsloth','Abliterated']);
    assert.ok(['LiquidAI','ibm-granite','Qwen','google'].includes(entries[0].resources.source));
    assert.match(entries[1].repo, /^unsloth\//);
    assert.match(entries[2].repo, /^mradermacher\/.*abliterated/i);
    for (const m of entries) {
      assert.equal(m.id, family + '-' + m.resources.edition.toLowerCase());
      assert.notEqual(m.id, DEFAULT_DIALOG_ID);
      assert.equal(m.manualSelection, true);
      assert.equal(m.role, 'dialog');
      assert.equal(m.support.status, 'experimental');
      assert.deepEqual(m.pipelines, ['cascade']);
      assert.match(m.revision, /^[a-f0-9]{40}$/);
      assert.equal(m.files.length, 1);
      const [file] = m.files;
      assert.match(file.name, /^[\w.-]+\.gguf$/);
      assert.match(file.sha256, /^[a-f0-9]{64}$/);
      assert.equal(file.size, m.resources.downloadBytes);
      assert.ok(m.resources.fullGpuMiB * 1024**2 > file.size);
      assert.ok(m.label.includes(m.quantization));
    }
  }
});

test('MoE roster preserves full GPU estimate on CPU and respects explicit devices', () => {
  const root = join(import.meta.dirname, 'missing-moe-test-root');
  const service = new TextModels({root, manager:{dataDir:root,dirFor:m=>join(root,m.dir)}});
  const rows = service.list().filter(m => m.id.startsWith('dialog-moe-'));
  assert.equal(rows.filter(m => m.preferredBackend === 'cpu').length, 9);
  for (const row of rows) {
    const large = row.resources.downloadBytes > 12 * 1024**3;
    assert.equal(service.backendFor(row), large ? 'cpu' : 'auto');
    assert.equal(row.vramEstimateMb, large ? 0 : row.resources.fullGpuMiB);
    for (const explicit of ['cpu','cuda','vulkan']) assert.equal(service.backendFor(row,explicit), explicit);
    assert.ok(!row.active && !row.installed && !row.loaded);
  }
});
