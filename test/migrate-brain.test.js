import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, rm } from 'node:fs/promises';
import { existsSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { Store } from '../src/store.js';
import { migrateBrain, importKey } from '../setup/migrate-brain.mjs';

async function fixture(t) {
  const root = await mkdtemp(join(tmpdir(), 'haru-migrate-'));
  const dataDir = join(root, 'companion-studio');
  const backupDir = join(root, 'backups');
  const store = new Store(dataDir);
  const s1 = '10:20', s2 = '10:30';
  store.bootstrap(s1); store.bootstrap(s2);
  const a = store.create(s1, 'memory', { category: 'work', content: 'Works at a bakery', about: 'Alex', kind: 'fact' });
  const a2 = store.create(s1, 'memory', { category: 'work', content: 'Works at a bakery', about: 'Alex', kind: 'fact' });
  const old = store.create(s1, 'memory', { category: 'place', content: 'Lived in Munich', about: 'Alex', kind: 'fact' });
  store.update(s1, 'memory', old.id, { validTo: 1 }, old.rev);
  const b = store.create(s2, 'memory', { category: 'hobby', content: 'Likes cats', about: 'Sam', kind: 'preference' });
  const rows = store.db.prepare("SELECT id,scope,body,updated FROM items WHERE kind='memory'").all();
  store.close();
  t.after(() => rm(root, { recursive: true, force: true }));
  return { root, dataDir, backupDir, rows, ids: { a: a.id, a2: a2.id, old: old.id, b: b.id } };
}

test('imports app memories with provenance, scopes and timestamps, then is idempotent', async (t) => {
  const f = await fixture(t);
  const first = await migrateBrain({ dataDir: f.dataDir, backupDir: f.backupDir });
  assert.equal(first.ok, true);
  assert.equal(first.before.itemsMemories, 4);
  assert.equal(first.before.brainMemories, 0);
  assert.equal(first.imported, 4);
  assert.equal(first.duplicates, 1);
  assert.equal(first.after.mappings, 4);
  assert.equal(first.after.brainMemories, 3);
  assert.equal(first.after.active, 2);
  assert.equal(first.after.historical, 1);
  assert.equal(first.after.scopes, 2);
  assert.equal(first.after.people, 2);
  assert.match(first.rollback, /Rollback/);
  assert.ok(existsSync(first.backup), 'a verified backup exists');

  const db = new DatabaseSync(join(f.dataDir, 'studio.sqlite'), { readOnly: true });
  for (const id of Object.values(f.ids)) assert.ok(db.prepare('SELECT 1 FROM brain_import WHERE map_key=?').get(importKey(id)), 'every item has a mapping');
  const original = f.rows.find((r) => r.id === f.ids.b);
  const memory = db.prepare("SELECT * FROM memories WHERE scope=? AND value='Likes cats'").get('10:30');
  assert.ok(memory);
  assert.equal(memory.subject, '30');
  assert.equal(memory.created_ms, original.updated);
  assert.equal(memory.kind, 'preference');
  const m1 = db.prepare('SELECT new_memory_id FROM brain_import WHERE map_key=?').get(importKey(f.ids.a));
  const m2 = db.prepare('SELECT new_memory_id FROM brain_import WHERE map_key=?').get(importKey(f.ids.a2));
  assert.equal(m1.new_memory_id, m2.new_memory_id, 'a duplicate maps to the same row');
  const historical = db.prepare("SELECT status FROM memories WHERE value='Lived in Munich'").get();
  assert.equal(historical.status, 'historical');
  assert.equal(db.prepare("SELECT count(*) n FROM memories WHERE scope='10:20' AND value='Likes cats'").get().n, 0, 'scopes stay isolated');
  db.close();

  const app = new DatabaseSync(join(f.dataDir, 'studio.sqlite'), { readOnly: true });
  assert.equal(app.prepare("SELECT count(*) n FROM items WHERE kind='memory'").get().n, 4, 'app rows are untouched');
  app.close();

  const second = await migrateBrain({ dataDir: f.dataDir, backupDir: f.backupDir });
  assert.equal(second.imported, 0);
  assert.equal(second.skipped, 4);
  assert.equal(second.after.brainMemories, 3);
  assert.equal(second.after.mappings, 4);
});

test('a dry run backs up but leaves the live database untouched', async (t) => {
  const f = await fixture(t);
  const report = await migrateBrain({ dataDir: f.dataDir, backupDir: f.backupDir, dryRun: true });
  assert.equal(report.dryRun, true);
  assert.equal(report.imported, 4);
  const db = new DatabaseSync(join(f.dataDir, 'studio.sqlite'), { readOnly: true });
  assert.equal(db.prepare("SELECT name FROM sqlite_master WHERE name='memories'").get(), undefined);
  db.close();
});

test('a revoked person is not resurrected by the import', async (t) => {
  const f = await fixture(t);
  await migrateBrain({ dataDir: f.dataDir, backupDir: f.backupDir });
  const db = new DatabaseSync(join(f.dataDir, 'studio.sqlite'));
  db.prepare("UPDATE people SET allowed=0 WHERE scope='10:20' AND user_id='20'").run();
  db.prepare("DELETE FROM brain_import WHERE old_id IN (?,?,?)").run(f.ids.a, f.ids.a2, f.ids.old);
  db.prepare("DELETE FROM memories WHERE scope='10:20'").run();
  db.close();
  const report = await migrateBrain({ dataDir: f.dataDir, backupDir: f.backupDir });
  assert.equal(report.blocked, 3);
  assert.equal(report.imported, 0);
});

test('a missing database fails without creating anything', async (t) => {
  const root = await mkdtemp(join(tmpdir(), 'haru-migrate-empty-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  await assert.rejects(migrateBrain({ dataDir: join(root, 'nope'), backupDir: join(root, 'backups') }), /No database/);
});
