import {test} from 'node:test';
import assert from 'node:assert/strict';
import {DatabaseSync} from 'node:sqlite';
import {existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync} from 'node:fs';
import {join,dirname} from 'node:path';
import {tmpdir} from 'node:os';
import {performance} from 'node:perf_hooks';
import {backupProfile,linkMissingModels,migrateProfile,restoreProfile,verifyProfile} from '../setup/studio-profile.mjs';
import {acquireLauncherLock} from '../setup/studio-session.mjs';

const database='data/companion-studio/studio.sqlite';
const text=path=>readFileSync(path,'utf8');
function write(root,name,body){
  const path=join(root,name);
  mkdirSync(dirname(path),{recursive:true});
  writeFileSync(path,body);
}

function fixture(t){
  const base=mkdtempSync(join(tmpdir(),'Kiku migration '));
  const source=join(base,'Old checkout'),dest=join(base,'New Studio');
  for(const name of ['models','Brain_Cascade_Starter/models','vendor','.venv','.venv-tts']){
    write(source,name+'/sample.bin','model');
  }
  write(source,'.env','KIKU_FIXTURE=yes');
  write(source,'setup/tools.json','{"node":"old"}');
  write(source,'data/backups/history.txt','previous snapshot');
  write(source,'data/haru-meta.json','{}');
  write(source,'data/companion-studio/control-token','expired');
  write(source,'data/companion-studio/voices/references/test.wav','voice');
  write(source,'data/companion-studio/tts-references/example.wav','sample');
  write(source,'data/companion-studio/waifu.json','{}');
  write(source,'data/companion-studio/model-state.json','{"voice":1}');
  write(dest,'.env.example','template');
  write(dest,'.env','template');
  write(dest,'setup/tools.json','{"node":"new"}');
  const db=new DatabaseSync(join(source,database));
  db.exec("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; CREATE TABLE memories(id INTEGER PRIMARY KEY, status TEXT, value TEXT);");
  db.exec("BEGIN; WITH RECURSIVE seq(id) AS (SELECT 1 UNION ALL SELECT id+1 FROM seq WHERE id<10000) INSERT INTO memories SELECT id, CASE WHEN id%2=0 THEN 'review' ELSE 'active' END, hex(zeroblob(128)) FROM seq; COMMIT;");
  assert.ok(existsSync(join(source,database+'-wal')));
  t.after(()=>{db.close();rmSync(base,{recursive:true,force:true,maxRetries:5});});
  return {base,source,dest,db};
}

function assertDatabase(root){
  const db=new DatabaseSync(join(root,database),{readOnly:true});
  try{
    assert.equal(db.prepare('SELECT count(*) n FROM memories').get().n,10000);
    assert.equal(db.prepare("SELECT count(*) n FROM memories WHERE status='review'").get().n,5000);
    assert.equal(db.prepare('PRAGMA integrity_check').get().integrity_check,'ok');
  }finally{db.close();}
}

test('migrates committed WAL rows, credentials, voices, UI settings and both model trees',async t=>{
  const {source,dest,db}=fixture(t);
  db.exec("BEGIN; INSERT INTO memories VALUES(10001,'review','uncommitted')");
  const start=performance.now();
  const snapshot=await migrateProfile(source,dest);
  t.diagnostic('10,000 rows, snapshot + check + migration in '+Math.round(performance.now()-start)+' ms');
  db.exec('ROLLBACK');
  await verifyProfile(snapshot);
  assertDatabase(snapshot);
  assertDatabase(dest);
  assert.equal(text(join(dest,'setup/tools.json')),'{"node":"new"}');
  assert.equal(text(join(snapshot,'setup/tools.json')),'{"node":"old"}');
  for(const file of ['.env','data/haru-meta.json','data/backups/history.txt','data/companion-studio/voices/references/test.wav',
    'data/companion-studio/tts-references/example.wav','data/companion-studio/waifu.json','data/companion-studio/model-state.json']){
    assert.equal(text(join(source,file)),text(join(dest,file)));
  }
  for(const name of ['models','Brain_Cascade_Starter/models','vendor','.venv','.venv-tts']){
    assert.equal(realpathSync(join(dest,name)),realpathSync(join(source,name)));
  }
  for(const name of ['data/launcher.lock','data/companion-studio/control-token',database+'-wal',database+'-shm']){
    assert.ok(!existsSync(join(dest,name)));
  }
  await assert.rejects(migrateProfile(source,dest),/Destination/);
  assertDatabase(dest);
});

test('verified snapshot restores into a new profile and refuses tampering or overwrites',async t=>{
  const {base,source,dest}=fixture(t);
  const snapshot=await backupProfile(source);
  const another=await backupProfile(source);
  assert.notEqual(snapshot,another);
  await restoreProfile(snapshot,dest);
  assertDatabase(dest);
  await assert.rejects(restoreProfile(snapshot,dest),/Destination/);
  write(snapshot,'.env','changed');
  await assert.rejects(restoreProfile(snapshot,join(base,'empty')),/digest/);
  write(another,'data/companion-studio/unexpected.json','{}');
  await assert.rejects(verifyProfile(another),/inventory/);
});

test('refuses concurrent migration and preserves newer settings, credentials and model folders',async t=>{
  const {source,dest}=fixture(t);
  const unlock=acquireLauncherLock(source);
  try{await assert.rejects(migrateProfile(source,dest),/launcher/);}finally{unlock();}
  write(dest,'models/installed','local');
  await assert.rejects(migrateProfile(source,dest),/model folder/);
  write(dest,'.env','local');
  await assert.rejects(migrateProfile(source,dest),/credentials/);
  write(dest,'.env','template');
  write(dest,'data/companion-studio/waifu.json','local');
  await assert.rejects(migrateProfile(source,dest),/profile data/);
  assert.equal(text(join(dest,'data/companion-studio/waifu.json')),'local');
  assert.equal(text(join(dest,'models/installed')),'local');
});

test('linked profile paths and broken databases stop updates before activation',async t=>{
  const {source,dest}=fixture(t);
  symlinkSync(join(source,'vendor'),join(source,'data/companion-studio/trap'),'junction');
  await assert.rejects(backupProfile(source),/Linked/);
  write(dest,database,'broken database');
  await assert.rejects(backupProfile(dest));
  assert.equal(text(join(dest,database)),'broken database');
});

test('model repair fills only the missing Brain tree, leaves newer data and runtimes alone',async t=>{
  const {source,dest}=fixture(t);
  write(dest,'models/current.gguf','newer model');
  write(dest,'.env','newer settings');
  mkdirSync(join(dest,'data/companion-studio'),{recursive:true});
  const db=new DatabaseSync(join(dest,database));
  db.exec("CREATE TABLE memories(id INTEGER PRIMARY KEY); INSERT INTO memories VALUES(42);");
  db.close();
  const before=readFileSync(join(dest,database));
  linkMissingModels(source,dest);
  linkMissingModels(source,dest);
  assert.equal(realpathSync(join(dest,'Brain_Cascade_Starter/models')),realpathSync(join(source,'Brain_Cascade_Starter/models')));
  assert.equal(text(join(dest,'models/current.gguf')),'newer model');
  assert.equal(text(join(dest,'.env')),'newer settings');
  assert.deepEqual(readFileSync(join(dest,database)),before);
  for(const name of ['vendor','.venv','.venv-tts','models/sample.bin'])assert.ok(!existsSync(join(dest,name)));
});
