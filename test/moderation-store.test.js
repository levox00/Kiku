import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { Store, UserError } from '../src/store.js';

const guild = '111111111111111111', otherGuild = '222222222222222222';
const speaker = '333333333333333333', other = '444444444444444444';
const scope = guild + ':' + speaker;

async function fixture(t) {
  const dir = await mkdtemp(join(tmpdir(), 'kiku-points-'));
  let store = new Store(dir);
  t.after(async () => {
    store.close();
    await rm(dir, {recursive:true, force:true, maxRetries:5, retryDelay:100});
  });
  return {store, reopen() { store.close(); store = new Store(dir); return store; }};
}

test('points and reset keys survive restart but never cross account or server boundaries', async t => {
  const {store, reopen} = await fixture(t);
  assert.equal(store.moderationScore(guild, speaker, 0, 0), 0);
  store.setModerationScore(guild, speaker, 2, 0);
  const [{key}] = store.moderationScores(guild, 0, 0);
  assert.match(key, /^[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/);
  store.setModerationScore(guild, speaker, 7, 1);
  store.setModerationScore(guild, other, 8, 2);
  store.setModerationScore(otherGuild, speaker, 9, 3);
  const s = reopen();
  assert.equal(s.moderationScore(guild, speaker, 0, 4), 7);
  assert.notEqual(s.moderationScores(otherGuild, 0, 4)[0].key, key);
  assert.equal(s.resetModerationScore(otherGuild, key), false);
  assert.equal(s.resetModerationScore(guild, key), true);
  assert.equal(s.resetModerationScore(guild, key), false);
  assert.equal(s.moderationScore(guild, speaker, 0, 4), 0);
  assert.equal(s.moderationScore(guild, other, 0, 4), 8);
  assert.equal(s.moderationScore(otherGuild, speaker, 0, 4), 9);
  s.setModerationScore(guild, speaker, 1, 5);
  assert.equal(s.resetModerationScore(guild, key), false, 'a stale reset cannot remove new points');
  s.setModerationScore(guild, speaker, 0, 6);
  assert.deepEqual(s.moderationScores(guild, 0, 6).map(row => row.points), [8]);
});

test('inactivity runs from the last hit and changing the window only changes the read', async t => {
  const {store:s} = await fixture(t);
  s.setModerationScore(guild, speaker, 2, 0);
  s.setModerationScore(guild, speaker, 4, 50000);
  const before = s.db.prepare('SELECT total_changes() AS n').get().n;
  for (const [minutes, at, expected] of [
    [1, 109999, 4], [1, 110000, 0], [2, 110000, 4], [0, 999999999, 4],
  ]) {
    assert.equal(s.moderationScore(guild, speaker, minutes, at), expected);
    assert.deepEqual(s.moderationScores(guild, minutes, at).map(row => row.points), expected ? [expected] : []);
  }
  assert.equal(s.db.prepare('SELECT total_changes() AS n').get().n, before);
  s.setModerationScore(guild, speaker, 1, 110001);
  assert.equal(s.moderationScore(guild, speaker, 0, 110002), 1);
});

test('the list exposes only a local display name, points and opaque reset key', async t => {
  const {store:s} = await fixture(t);
  s.notePerson(otherGuild + ':' + speaker, {userId:speaker, name:'Elsewhere'});
  s.notePerson(scope, {userId:other, name:'Wrong member'});
  s.setModerationScore(guild, speaker, 2, 1);
  const [{key}] = s.moderationScores(guild, 0, 1);
  const unknown = [{key, name:'Unknown speaker', points:2}];
  assert.deepEqual(s.moderationScores(guild, 0, 1), unknown);
  for (const name of ['', speaker, '<@' + other + '>']) {
    s.notePerson(scope, {userId:speaker, name});
    assert.deepEqual(s.moderationScores(guild, 0, 1), unknown);
  }
  s.notePerson(scope, {userId:speaker, name:'Alex', transcript:'private words'});
  s.notePerson(guild + ':' + other, {userId:other, name:'Alex'});
  s.setModerationScore(guild, other, 1, 2);
  const rows = s.moderationScores(guild, 0, 2);
  assert.notEqual(rows[0].key, key);
  assert.deepEqual(rows, [{key:rows[0].key, name:'Alex', points:1}, {key, name:'Alex', points:2}]);
});

test('only the 100 most recent unexpired totals are returned, with older rows still addressable', async t => {
  const {store:s} = await fixture(t);
  for (let i=1; i<=102; i++) s.setModerationScore(guild, String(i), i, i * 1000);
  const rows = s.moderationScores(guild, 0, 102000);
  assert.equal(rows.length, 100);
  assert.equal(rows[0].points, 102);
  assert.equal(rows.at(-1).points, 3);
  assert.equal(s.moderationScore(guild, '1', 0, 102000), 1);
  assert.equal(s.moderationScores(guild, 1, 102000).length, 60);
});

test('friendship, personal backups and Brain events remain separate from moderation points', async t => {
  const {store:s} = await fixture(t);
  s.recordSession(scope, 1200);
  const friendship = s.friendship(guild, speaker);
  const backup = s.exportPersonal(scope);
  const head = s.eventHead();
  s.setModerationScore(guild, speaker, 123, 10);
  assert.deepEqual(s.exportPersonal(scope), backup);
  assert.deepEqual(s.friendship(guild, speaker), friendship);
  assert.equal(s.eventHead(), head);
  backup.data.personality.points = 0;
  backup.data.privacy.moderationScore = 0;
  s.importPersonal(scope, backup);
  s.resetBond(scope);
  assert.equal(s.moderationScore(guild, speaker, 0, 11), 123);
});

test('invalid input cannot change existing scores and accumulated points have a hard cap', async t => {
  const {store:s} = await fixture(t);
  s.setModerationScore(guild, speaker, 1000001, 2);
  for (const id of ['', '-1', '1:2', '1'.repeat(21), 123, [speaker], undefined]) {
    assert.throws(() => s.moderationScore(guild, id, 0, 3), UserError);
    assert.throws(() => s.setModerationScore(id, speaker, 0, 3), UserError);
    assert.throws(() => s.moderationScores(id, 0, 3), UserError);
  }
  for (const value of [-1, 1.5, '2', null, NaN, Infinity, Number.MAX_SAFE_INTEGER+1]) {
    assert.throws(() => s.setModerationScore(guild, speaker, value, 3), UserError);
    assert.throws(() => s.setModerationScore(guild, speaker, 0, value), UserError);
    assert.throws(() => s.moderationScore(guild, speaker, value, 3), UserError);
    assert.throws(() => s.moderationScores(guild, 0, value), UserError);
  }
  for (const key of [null, speaker, {}, 'invalid']) assert.equal(s.resetModerationScore(guild, key), false);
  assert.equal(s.moderationScore(guild, speaker, 0, 3), 1000000);
});
