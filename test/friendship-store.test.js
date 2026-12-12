import {test} from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
import {Store} from '../src/store.js';

async function fixture(t) {
  const dir = await mkdtemp(join(tmpdir(), 'kiku-friendship-'));
  const store = new Store(dir);
  t.after(async () => {
    store.close();
    await rm(dir, {recursive:true, force:true, maxRetries:5, retryDelay:100});
  });
  return store;
}

test('earned friendship and banter survive a restart and only one idle adjustment applies on return', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'kiku-bond-reopen-'));
  t.after(() => rm(dir, {recursive:true, force:true, maxRetries:5}));
  const key = '10:20';
  let s = new Store(dir);
  try {
    for (let i=0; i<5; i++) s.recordSession(key, 1800);
    const bond = s.prefs(key).bond;
    assert.equal(bond.familiarity, 30);
    s.setPrefs(key, {banter:false, bond:{...bond, lastAt:Date.now()-5*86400000}});
  } finally { s.close(); }
  s = new Store(dir);
  try {
    assert.deepEqual(s.friendship('10','20'), {score:27.6, banter:false});
    s.recordSession(key, 600);
    assert.deepEqual(s.friendship('10','20'), {score:31.1, banter:false});
    assert.equal(s.prefs(key).bond.seconds, 9600);
    assert.equal(s.prefs(key).bond.sessions, 6);
  } finally { s.close(); }
});

test('one score follows each account across servers, independent of shared display names', async t => {
  const s = await fixture(t);
  const at = Date.now();
  for (const [guildId, userId, familiarity] of [['10','20',30], ['10','21',60], ['100','20',99]]) {
    const key = guildId + ':' + userId;
    s.notePerson(key, {userId, name:'Alex', transcript:'private sentence'});
    s.setPrefs(key, {bond:{sessions:2, seconds:90, familiarity, lastAt:at}, banter:userId !== '20'});
  }
  s.notePerson('10:20', {userId:'21', name:'Wrong scope'});
  s.notePerson('10:21:99', {userId:'21:99', name:'Invalid ID'});
  s.notePerson('10:22', {userId:'23', name:'Wrong user'});
  s.bootstrap('10:24');
  const rows = s.friendships('10').sort((a,b) => a.score - b.score);
  assert.deepEqual(rows, [
    {name:'Alex', score:60, level:'close friend', sessions:2, seconds:90, banter:true},
    {name:'Alex', score:99, level:'close friend', sessions:2, seconds:90, banter:false},
  ]);
  assert.deepEqual(s.friendship('10','20'), {score:99, banter:false});
  assert.deepEqual(s.friendship('100','20'), {score:99, banter:false});
  assert.throws(() => s.friendships('1*'));
  assert.throws(() => s.friendship('10','20:99'));
});

test('migration combines old balances in time order once and preserves every server’s other settings', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'kiku-legacy-'));
  t.after(() => rm(dir, {recursive:true, force:true, maxRetries:5}));
  const db = new DatabaseSync(join(dir,'studio.sqlite'));
  const at = Date.now(), user = '123456789012345670', other = '123456789012345671';
  const a = '10:' + user, b = '11:' + user;
  const first = {sessions:5, seconds:5400, familiarity:29, lastAt:at - 5*86400000};
  const second = {sessions:2, seconds:1800, familiarity:8, lastAt:at};
  try {
    db.exec('CREATE TABLE prefs (scope TEXT PRIMARY KEY, body TEXT NOT NULL)');
    const put = db.prepare('INSERT INTO prefs VALUES (?,?)');
    put.run(b, JSON.stringify({bond:second,banter:true,stable:{humor:'dry'}}));
    put.run(a, JSON.stringify({bond:first,banter:false,autoMemory:true}));
    put.run('10:'+other, JSON.stringify({bond:{...second,familiarity:80}}));
    put.run('12:'+other, JSON.stringify({bond:{...second,familiarity:45}}));
    for (const key of ['@bot', 'local:'+user, a+':extra']) {
      put.run(key,JSON.stringify({bond:second}));
    }
  } finally { db.close(); }
  const expected = {sessions:7, seconds:7200, familiarity:34.6, lastAt:at};
  for (let pass=0; pass<2; pass++) {
    const s = new Store(dir);
    try {
      for (const key of [a,b,'12:'+user]) {
        assert.deepEqual(s.prefs(key).bond,expected);
        assert.equal(s.prefs(key).banter,false);
      }
      assert.deepEqual(s.friendship('10',other),{score:100,banter:true});
      assert.deepEqual(s.prefs('@bot').bond,second);
      assert.equal(s.prefs(a).autoMemory,true);
      assert.equal(s.prefs(b).autoMemory,false);
      assert.deepEqual(s.prefs(a).stable,{});
      assert.deepEqual(s.prefs(b).stable,{humor:'dry'});
      assert.equal(s.friendships('11')[0].score,34.6);
      s.bootstrap('13:'+user);
      assert.deepEqual(s.friendships('13'),[]);
      s.setPrefs(a,{memoryLimit:3});
      for(const row of s.db.prepare('SELECT body FROM prefs WHERE scope IN (?,?,?)').all(a,b,'13:'+user)){
        const local=JSON.parse(row.body);
        assert.equal('bond' in local || 'banter' in local,false);
      }
      assert.equal(s.db.prepare('SELECT count(*) n FROM account_bonds').get().n,2);
      if(pass===1)s.resetBond(b);
    } finally { s.close(); }
  }
  const reopened = new Store(dir);
  try {
    assert.deepEqual(reopened.friendship('10',user),{score:0,banter:false});
    assert.deepEqual(reopened.friendship('11',other),{score:100,banter:true});
  } finally { reopened.close(); }
});

test('a failed account migration rolls back changes to every server profile', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'kiku-rollback-'));
  t.after(() => rm(dir, {recursive:true, force:true, maxRetries:5}));
  const file=join(dir,'studio.sqlite');
  let db=new DatabaseSync(file);
  const old=JSON.stringify({bond:{familiarity:20,sessions:4,seconds:3600,lastAt:Date.now()}});
  try {
    db.exec(`CREATE TABLE prefs (scope TEXT PRIMARY KEY, body TEXT NOT NULL);
      CREATE TRIGGER reject_update BEFORE UPDATE ON prefs WHEN OLD.scope='11:20'
      BEGIN SELECT RAISE(ABORT, 'simulated failure'); END;`);
    db.prepare('INSERT INTO prefs VALUES (?,?),(?,?)').run('10:20',old,'11:20',old);
  } finally { db.close(); }
  assert.throws(()=>new Store(dir), /simulated failure/);
  db=new DatabaseSync(file);
  try {
    assert.deepEqual(db.prepare('SELECT body FROM prefs').all().map(row=>row.body),[old,old]);
    db.exec('DROP TRIGGER reject_update');
  } finally { db.close(); }
  const s=new Store(dir);
  try { assert.equal(s.friendship('11','20').score,40); } finally { s.close(); }
});

test('activity and names in another guild cannot change this guild’s speaker list or conversation history', async t => {
  const s=await fixture(t);
  s.notePerson('10:20',{userId:'20',name:'Alex'});
  s.notePerson('10:21',{userId:'21',name:'Jamie'});
  s.db.prepare("UPDATE items SET updated=CASE scope WHEN '10:21' THEN 20 ELSE 10 END").run();
  s.notePerson('11:20',{userId:'20',name:'Robin'});
  s.create('11:20','memory',{category:'food',content:'private tea'});
  s.recordSession('11:20',1200);
  assert.deepEqual(s.friendships('10').map(row=>[row.name,row.score]),[['Jamie',0],['Alex',6]]);
  assert.deepEqual(s.snapshot('10:20').memories,[]);
  assert.equal(s.snapshot('10:20').preferences.bond.familiarity,6);
  assert.equal(s.snapshot('11:20').memories[0].content,'private tea');
});

test('reads apply idle decay without writing it twice or exposing generated user labels', async t => {
  const s = await fixture(t);
  const userId = '123456789012345678';
  const key = '10:' + userId;
  assert.deepEqual(s.friendship('10',userId), {score:0, banter:true});
  s.notePerson(key, {userId});
  const bond = {sessions:5, seconds:401, familiarity:31, lastAt:Date.now()-5*86400000};
  s.setPrefs(key, {bond});
  const before = s.db.prepare('SELECT total_changes() AS n').get().n;
  for (let i=0; i<2; i++) {
    assert.deepEqual(s.friendship('10',userId), {score:28.6, banter:true});
    assert.deepEqual(s.friendships('10'), [
      {name:'Unknown speaker', score:28.6, level:'acquaintance', sessions:5, seconds:401, banter:true},
    ]);
  }
  assert.deepEqual(s.prefs(key).bond, bond);
  assert.equal(s.db.prepare('SELECT total_changes() AS n').get().n, before);
  s.notePerson(key, {userId, name:'Mira'});
  assert.equal(s.friendships('10')[0].name, 'Mira');
});

test('returns only the latest 50 speakers, including new speakers and older session-only records', async t => {
  const s = await fixture(t);
  for (let i=1; i<=55; i++) {
    const key = '10:' + i;
    s.notePerson(key, {userId:String(i), name:'Speaker ' + i});
    s.db.prepare('UPDATE items SET updated=? WHERE scope=?').run(i, key);
  }
  s.setPrefs('10:56', {bond:{sessions:1, seconds:120, lastAt:100, familiarity:0.7}});
  const rows = s.friendships('10');
  assert.equal(rows.length, 50);
  assert.equal(rows[0].name, 'Unknown speaker');
  assert.equal(rows[0].sessions, 1);
  assert.deepEqual(rows[1], {name:'Speaker 55', score:0, level:'stranger', sessions:0, seconds:0, banter:true});
  assert.equal(rows.at(-1).name, 'Speaker 7');
});

test('a malformed score never grants friendship privileges or concatenates invalid counters', async t => {
  const s = await fixture(t);
  s.notePerson('10:20', {userId:'20', name:'Test'});
  for (const familiarity of ['99', -1, 101, null, {}, [99]]) {
    s.setPrefs('10:20', {bond:{sessions:'8', seconds:-200, familiarity}});
    assert.deepEqual(s.friendship('10','20'), {score:0, banter:true});
    assert.deepEqual(s.friendships('10')[0], {name:'Test', score:0, level:'stranger', sessions:0, seconds:0, banter:true});
  }
  assert.equal(s.recordSession('10:20', 180).bond.sessions, 1);
});

test('restoring a personal backup cannot replace local friendship history or revoke a banter opt-out', async t => {
  const s = await fixture(t);
  const bond = {sessions:2, seconds:1800, familiarity:8, lastAt:Date.now()};
  s.setPrefs('10:20', {bond, banter:false});
  const doc = s.exportPersonal('10:20');
  assert.deepEqual(doc.data.personality.bond, bond);
  doc.data.personality.bond = {sessions:600, seconds:90000, familiarity:100, lastAt:Date.now()};
  doc.data.personality.banter = true;
  doc.data.privacy.banter = true;
  doc.data.privacy.autoMemory = true;
  s.importPersonal('10:20', doc);
  assert.equal(s.prefs('10:20').autoMemory, true);
  assert.deepEqual(s.prefs('10:20').bond, bond);
  assert.deepEqual(s.friendship('10','20'), {score:8, banter:false});
  s.importPersonal('10:21', doc);
  assert.deepEqual(s.friendship('10','21'), {score:0, banter:true});
});
