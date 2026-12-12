#!/usr/bin/env node
// One-time (and repeatable) migration of the existing app database into the
// Brain Cascade schema (docs/BRAIN_CASCADE_INTEGRATION.md section 2).
//
//   1. checkpoint the WAL, so studio.sqlite is self-contained
//   2. copy studio.sqlite (+ -wal/-shm if present) to data/backups/studio-<ts>.sqlite
//   3. verify the backup opens and passes quick_check
//   4. add the starter schema (Brain_Cascade_Starter/sql/schema.sql) in place
//   5. import items(kind='memory') with stable provenance import:item:<id>,
//      the original scope/timestamps and a brain_import mapping row
//
// Re-running is safe: every imported item is keyed by import:item:<id> in
// brain_import and skipped. The app tables are never modified or deleted.
//
// Usage:
//   node setup/migrate-brain.mjs [--dry-run] [--json]
//        [--data-dir <dir>] [--db <file>] [--backup-dir <dir>] [--schema <file>]
import { DatabaseSync } from 'node:sqlite';
import { copyFileSync, existsSync, mkdirSync, readFileSync, rmSync } from 'node:fs';
import { basename, dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { tmpdir } from 'node:os';

export const IMPORT_KIND = 'memory';
export const importKey = (id) => `import:item:${id}`;
const DEFAULT_SCHEMA = fileURLToPath(new URL('../Brain_Cascade_Starter/sql/schema.sql', import.meta.url));

const KIND_MAP = { fact: 'fact', preference: 'preference', event: 'experience', relationship: 'relationship', boundary: 'communication', goal: 'goal', routine: 'experience', insight: 'fact' };
const BRAIN_KINDS = new Set(['preference', 'interest', 'project', 'goal', 'experience', 'fact', 'relationship', 'communication']);
const clean = (v) => String(v ?? '').replace(/\s+/g, ' ').trim();

export function brainKindFor(body = {}) {
  const mapped = KIND_MAP[String(body.kind ?? '')];
  if (mapped) return mapped;
  const category = String(body.category ?? '').toLowerCase();
  if (/pref|like|favorite|favourite/.test(category)) return 'preference';
  if (/work|job|project|code|study|school/.test(category)) return 'project';
  if (/goal|plan|wish|want/.test(category)) return 'goal';
  if (/family|friend|partner|relation|people|person/.test(category)) return 'relationship';
  if (/hobb|interest|game|music|sport/.test(category)) return 'interest';
  if (/boundary|limit|privacy|rule/.test(category)) return 'communication';
  if (/event|happened|history|place|trip/.test(category)) return 'experience';
  return BRAIN_KINDS.has(category) ? category : 'fact';
}

export function predicateFor(body = {}) {
  const raw = clean(body.category || body.kind || 'imported').toLowerCase().normalize('NFKD').replace(/[\u0300-\u036f]/g, '');
  const predicate = raw.replace(/[^a-z0-9]+/g, '_').replace(/^_+|_+$/g, '').slice(0, 64);
  return predicate || 'imported';
}

function subjectFor(scope) {
  const s = String(scope ?? '');
  if (s === '@bot') return 'bot';
  const parts = s.split(':');
  const last = parts[parts.length - 1] ?? '';
  if (/^\d{1,20}$/.test(last)) return last;
  const safe = last.replace(/[^\w.-]/g, '').slice(0, 180);
  return safe || 'owner';
}

function displayNameFor(db, scope, userId) {
  try {
    for (const row of db.prepare("SELECT body FROM items WHERE scope=? AND kind='person'").all(scope)) {
      const body = JSON.parse(row.body);
      if (String(body.userId ?? '') === userId && body.name) return clean(body.name).slice(0, 100);
    }
  } catch {}
  return `User ${userId}`.slice(0, 100);
}

function ensureScopeAndPerson(db, scope, userId, name) {
  db.prepare('INSERT OR IGNORE INTO scopes(id) VALUES(?)').run(scope);
  const existing = db.prepare('SELECT allowed FROM people WHERE scope=? AND user_id=?').get(scope, userId);
  if (existing) return existing.allowed === 1;
  db.prepare('INSERT INTO people(scope,user_id,display_name,allowed) VALUES(?,?,?,1)').run(scope, userId, name);
  return true;
}

function tableCount(db, table) {
  try { return Number(db.prepare(`SELECT count(*) n FROM ${table}`).get().n); } catch { return 0; }
}
function hasTable(db, table) {
  return !!db.prepare("SELECT 1 x FROM sqlite_master WHERE type='table' AND name=?").get(table);
}

function checkpoint(dbPath) {
  const db = new DatabaseSync(dbPath);
  try {
    db.exec('PRAGMA busy_timeout=5000');
    const row = db.prepare('PRAGMA wal_checkpoint(TRUNCATE)').get() ?? {};
    if (Number(row.busy) === 1) {
      const error = new Error('The database is in use (WAL checkpoint busy). Close Haru/START.cmd and run the migration again.');
      error.code = 'db_busy';
      throw error;
    }
    return { log: Number(row.log ?? 0), checkpointed: Number(row.checkpointed ?? 0) };
  } finally { db.close(); }
}

function copyBackup(dbPath, backupDir, stamp) {
  mkdirSync(backupDir, { recursive: true });
  let target = join(backupDir, `studio-${stamp}.sqlite`);
  for (let n = 2; existsSync(target); n++) target = join(backupDir, `studio-${stamp}-${n}.sqlite`);
  copyFileSync(dbPath, target);
  const copied = [basename(target)];
  for (const suffix of ['-wal', '-shm']) {
    const source = dbPath + suffix;
    if (!existsSync(source)) continue;
    try { copyFileSync(source, target + suffix); copied.push(basename(target) + suffix); } catch {}
  }
  return target;
}

function verifyBackup(path) {
  let db;
  try { db = new DatabaseSync(path, { readOnly: true }); }
  catch { db = new DatabaseSync(path); }
  try {
    const check = db.prepare('PRAGMA quick_check').get();
    const value = Object.values(check ?? {})[0] ?? '';
    if (String(value).toLowerCase() !== 'ok') throw new Error('Backup verification failed: ' + String(value).slice(0, 120));
    db.prepare('SELECT count(*) FROM sqlite_master').get();
    return true;
  } finally { db.close(); }
}

function applySchemaAndImport(db, schema, { now = Date.now(), log = () => {} } = {}) {
  db.exec('PRAGMA busy_timeout=5000');
  db.exec(schema);
  db.exec(`CREATE TABLE IF NOT EXISTS brain_import(
    map_key TEXT PRIMARY KEY, old_kind TEXT NOT NULL, old_id TEXT NOT NULL,
    new_memory_id INTEGER NOT NULL, at_ms INTEGER NOT NULL)`);
  const rows = db.prepare("SELECT id, scope, body, updated FROM items WHERE kind='memory' ORDER BY updated, id").all();
  const stats = { scanned: rows.length, imported: 0, skipped: 0, duplicates: 0, blocked: 0, invalid: 0 };
  db.exec('BEGIN IMMEDIATE');
  try {
    const seen = db.prepare('SELECT new_memory_id FROM brain_import WHERE map_key=?');
    const findMemory = db.prepare("SELECT id FROM memories WHERE scope=? AND subject=? AND kind=? AND predicate=? AND value=? AND object_user=''");
    const insertMemory = db.prepare("INSERT INTO memories(scope,subject,kind,predicate,value,object_user,status,origin,created_ms) VALUES(?,?,?,?,?,'',?,'self_report',?)");
    const insertMap = db.prepare('INSERT INTO brain_import(map_key,old_kind,old_id,new_memory_id,at_ms) VALUES(?,?,?,?,?)');
    for (const row of rows) {
      const key = importKey(row.id);
      if (seen.get(key)) { stats.skipped++; continue; }
      let body;
      try { body = JSON.parse(row.body); } catch { stats.invalid++; continue; }
      const scope = String(row.scope ?? '').slice(0, 180) || '@unknown';
      const subject = subjectFor(scope);
      if (!ensureScopeAndPerson(db, scope, subject, displayNameFor(db, scope, subject))) { stats.blocked++; continue; }
      const value = clean(body.content).slice(0, 512);
      if (!value) { stats.invalid++; continue; }
      const kind = brainKindFor(body);
      const predicate = predicateFor(body);
      const historical = !!body.supersededBy || Number(body.validTo) > 0 || (Number(body.expiresAt) > 0 && Number(body.expiresAt) <= now);
      const status = historical ? 'historical' : 'active';
      const created = Number(row.updated) || now;
      let memory = findMemory.get(scope, subject, kind, predicate, value);
      if (memory) stats.duplicates++;
      else { const info = insertMemory.run(scope, subject, kind, predicate, value, status, created); memory = { id: Number(info.lastInsertRowid) }; }
      insertMap.run(key, IMPORT_KIND, row.id, memory.id, now);
      stats.imported++;
    }
    db.exec('COMMIT');
  } catch (e) {
    try { db.exec('ROLLBACK'); } catch {}
    throw e;
  }
  return stats;
}

const stamp = (d = new Date()) => d.toISOString().replace(/[:.]/g, '-');

export async function migrateBrain({ dataDir, dbPath, backupDir, schemaPath = DEFAULT_SCHEMA, dryRun = false, now = Date.now(), log = () => {} } = {}) {
  const data = resolve(dataDir ?? join(process.cwd(), 'data', 'companion-studio'));
  const dbFile = resolve(dbPath ?? join(data, 'studio.sqlite'));
  const backups = resolve(backupDir ?? join(dirname(data), 'backups'));
  if (!existsSync(dbFile)) throw new Error(`No database at ${dbFile}. Nothing to migrate.`);
  if (!existsSync(schemaPath)) throw new Error(`Brain schema not found at ${schemaPath}.`);

  log('[Migrate] Checkpointing WAL...');
  const checkpointInfo = checkpoint(dbFile);
  log(`[Migrate] Backup to ${backups}...`);
  const backup = copyBackup(dbFile, backups, stamp(new Date(now)));
  verifyBackup(backup);
  log(`[Migrate] Backup verified: ${backup}`);

  const schema = readFileSync(schemaPath, 'utf8');
  const readBefore = (path) => {
    const db = new DatabaseSync(path);
    try {
      if (!hasTable(db, 'items')) throw new Error('This database has no items table; is it the Haru Studio DB?');
      return {
        itemsMemories: Number(db.prepare("SELECT count(*) n FROM items WHERE kind='memory'").get().n),
        brainMemories: hasTable(db, 'memories') ? tableCount(db, 'memories') : 0,
        mappings: hasTable(db, 'brain_import') ? tableCount(db, 'brain_import') : 0,
      };
    } finally { db.close(); }
  };
  const before = readBefore(dbFile);

  let stats, target = dbFile, scratch = null;
  if (dryRun) {
    scratch = join(tmpdir(), `haru-migrate-dry-${process.pid}-${now}.sqlite`);
    copyFileSync(backup, scratch);
    target = scratch;
  }
  try {
    const db = new DatabaseSync(target);
    try { stats = applySchemaAndImport(db, schema, { now, log }); }
    finally { db.close(); }
    const db2 = new DatabaseSync(target);
    const after = {
      brainMemories: tableCount(db2, 'memories'),
      mappings: tableCount(db2, 'brain_import'),
      active: Number(db2.prepare("SELECT count(*) n FROM memories WHERE status='active'").get().n),
      historical: Number(db2.prepare("SELECT count(*) n FROM memories WHERE status='historical'").get().n),
      review: Number(db2.prepare("SELECT count(*) n FROM memories WHERE status='review'").get().n),
      scopes: tableCount(db2, 'scopes'),
      people: tableCount(db2, 'people'),
    };
    db2.close();
    const rollback = dryRun
      ? 'Dry run only: the live database was not changed.'
      : `Rollback: stop the app, delete ${basename(dbFile)} (-wal/-shm), and copy ${backup} back to ${dbFile}. The brain tables are additive; to undo only the import, delete brain_import rows and the memories they reference.`;
    return { ok: true, dryRun, db: dbFile, backup, verified: true, checkpoint: checkpointInfo, before, ...stats, after, rollback };
  } finally {
    if (scratch) { try { rmSync(scratch, { force: true }); } catch {} }
  }
}

function parseArgs(argv) {
  const out = { dryRun: false, json: false };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--dry-run') out.dryRun = true;
    else if (a === '--json') out.json = true;
    else if (a === '--data-dir') out.dataDir = argv[++i];
    else if (a === '--db') out.dbPath = argv[++i];
    else if (a === '--backup-dir') out.backupDir = argv[++i];
    else if (a === '--schema') out.schemaPath = argv[++i];
    else throw new Error(`Unknown argument: ${a}`);
  }
  return out;
}

if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) {
  const args = parseArgs(process.argv.slice(2));
  migrateBrain({ ...args, log: args.json ? () => {} : (line) => console.log(line) })
    .then((report) => {
      if (args.json) { console.log(JSON.stringify(report, null, 2)); return; }
      console.log('');
      console.log(`[Migrate] ${report.dryRun ? 'DRY RUN - no live changes' : 'Done'}`);
      console.log(`  before: ${report.before.itemsMemories} app memories, ${report.before.brainMemories} brain memories, ${report.before.mappings} mappings`);
      console.log(`  import: ${report.imported} imported, ${report.skipped} already mapped, ${report.duplicates} merged into an existing row, ${report.blocked} blocked by revoked consent, ${report.invalid} invalid`);
      console.log(`  after:  ${report.after.brainMemories} brain memories (${report.after.active} active, ${report.after.historical} historical, ${report.after.review} review), ${report.after.mappings} mappings, ${report.after.scopes} scopes, ${report.after.people} people`);
      console.log('');
      console.log('  ' + report.rollback);
    })
    .catch((e) => { console.error('[Migrate] Failed: ' + (e?.message ?? e)); process.exitCode = 1; });
}
