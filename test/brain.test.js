import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { reconcile, retrievability, reinforce, rankMemories, memoryBrief, personalityBrief, reflect, linkCandidates, evictionCandidates, normalizeMemory, memoryScore } from '../src/brain.js';
import { Store } from '../src/store.js';

const DAY = 86400000;
const uuid = (n) => '00000000-0000-4000-8000-' + String(n).padStart(12, '0');
const mem = (id, content, extra = {}) => normalizeMemory({ id, kind: 'fact', category: 'general', content, importance: 3, lastUsed: Date.now(), ...extra });

test('reconcile separates duplicates, paraphrases, contradictions and unrelated facts', () => {
  const rows = [mem('old', 'I live in Munich', { category: 'place', about: 'Alex' })];
  assert.equal(reconcile(rows, mem('next', 'I live in Munich', { category: 'place', about: 'Alex' })).action, 'noop');
  assert.equal(reconcile(rows, mem('next', 'I live in Munich!', { category: 'place', about: 'Alex' })).action, 'merge');
  const moved = reconcile(rows, mem('next', 'I now live in Berlin', { category: 'place', about: 'Alex' }));
  assert.equal(moved.action, 'supersede');
  assert.equal(moved.target.id, 'old');
  const likes = reconcile(rows, mem('next', 'I like guitar', { category: 'place', about: 'Alex' }));
  assert.equal(likes.action, 'add');
  const forced = reconcile(rows, { ...mem('next', 'Different wording', { category: 'place', about: 'Alex' }), supersedes: 'old' });
  assert.equal(forced.action, 'supersede');
});

test('reconcile never merges facts about different people', () => {
  const rows = [mem('old', 'Likes dark roast coffee', { category: 'food', about: 'Alex' })];
  const other = reconcile(rows, mem('next', 'Likes dark roast coffee', { category: 'food', about: 'Sam' }));
  assert.equal(other.action, 'add');
});

test('retrievability decays and reinforcement strengthens the trace', () => {
  const row = mem('m', 'Likes coffee', { strength: 20, lastUsed: Date.now() - 30 * DAY, useCount: 0 });
  const before = retrievability(row);
  assert.ok(before > 0 && before < 0.3);
  const next = reinforce(row);
  assert.ok(next.strength > 20);
  assert.equal(next.useCount, 1);
  assert.ok(retrievability({ ...row, ...next }) > before);
});

test('ranking excludes superseded and expired rows and diversifies near-duplicates', () => {
  const now = Date.now();
  const rows = [
    mem('a', 'coffee beans from the local roaster', { category: 'food', importance: 4 }),
    mem('a2', 'coffee beans from the local roaster', { category: 'food', importance: 4 }),
    mem('b', 'coffee beans from the local roaster', { category: 'food', importance: 4 }),
    mem(uuid(1), 'coffee beans from the local roaster', { category: 'food', supersededBy: uuid(2) }),
    mem('gone', 'coffee beans from the local roaster', { category: 'food', expiresAt: now - 1 })
  ];
  const { ranked, expired } = rankMemories(rows, { query: 'coffee beans', limit: 2, now });
  assert.ok(ranked.every((r) => r.id !== uuid(1) && r.id !== 'gone'));
  assert.deepEqual(expired, ['gone']);
  assert.equal(ranked.length, 2);
});

test('briefing always includes pinned core memory', () => {
  const text = memoryBrief([mem('a', 'Likes coffee', { category: 'food' })], { core: [mem('core', 'Never share private data', { pinned: true, kind: 'boundary' })] });
  assert.match(text, /Always relevant/);
  assert.match(text, /Never share private data/);
  assert.match(text, /Likes coffee/);
});

test('reflection proposes one insight per repeated cluster and skips covered clusters', () => {
  const rows = [
    mem('a', 'Alex works at a bakery', { category: 'work', about: 'Alex' }),
    mem('b', 'Alex likes the morning shift', { category: 'work', about: 'Alex' }),
    mem('c', 'Alex wants more free time', { category: 'work', about: 'Alex' })
  ];
  const first = reflect(rows, { minCluster: 3 });
  assert.equal(first.candidates.length, 1);
  assert.equal(first.candidates[0].kind, 'insight');
  const covered = [...rows, normalizeMemory({ ...first.candidates[0], id: 'insight', cluster: 'work\u0000Alex' })];
  assert.equal(reflect(covered, { minCluster: 3 }).candidates.length, 0);
});

test('write-time linking and heat-based eviction order', () => {
  const rows = [
    mem('a', 'I like coffee', { category: 'food' }),
    mem('b', 'I like tea and coffee', { category: 'food' })
  ];
  const links = linkCandidates(rows, mem('new', 'I like coffee in the morning', { category: 'food' }));
  assert.ok(links.includes('b'));
  const weak = evictionCandidates([
    mem('strong', 'Likes coffee', { importance: 5, pinned: true }),
    mem('weak', 'Old fact', { importance: 1, lastUsed: Date.now() - 200 * DAY })
  ]);
  assert.equal(weak[0].id, 'weak');
  assert.ok(!weak.some((r) => r.id === 'strong'));
});

test('brief gives behaviour guidance without an unprompted identity declaration', () => {
  const stranger = personalityBrief({ language: 'en', name: 'Haru', bond: { familiarity: 2, sessions: 0 }, mood: { label: 'tired' } });
  assert.doesNotMatch(stranger, /not an assistant|not an AI|kein Assistent/i);
  assert.match(stranger, /talk like a friend/i);
  assert.match(stranger, /warm, direct, casual/i);
  assert.match(stranger, /never bring it up unprompted/i);
  assert.match(stranger, /friend in a live voice call/i);
  assert.match(stranger, /barely know each other/i);
  assert.match(stranger, /tired/i);
  const close = personalityBrief({ language: 'en', name: 'Haru', bond: { familiarity: 85, sessions: 14 }, stable: { humor: 'dry' } });
  assert.match(close, /close friends/i);
  assert.match(close, /do not reset/i);
  assert.match(close, /14 sessions/i);
  const de = personalityBrief({ language: 'de', name: 'Haru', bond: { familiarity: 45, sessions: 3 } });
  assert.doesNotMatch(de, /kein Assistent/i);
  assert.match(de, /warm, direkt, locker/i);
  assert.match(de, /befreundet/i);
  const brief = memoryBrief([mem('a', 'Likes coffee', { category: 'food' })]);
  assert.match(brief, /about your friend/i);
  assert.match(brief, /do not recite/i);
});

test('store reconciles on write, reinforces on recall and reflects into candidates', async (t) => {
  const dir = await mkdtemp(join(tmpdir(), 'haru-brain-'));
  const store = new Store(dir);
  t.after(() => { store.close(); return rm(dir, { recursive: true, force: true }); });
  const s = '1:2';
  const a = store.remember(s, { category: 'place', content: 'I live in Munich', about: 'Alex', kind: 'fact' });
  assert.equal(a.state, 'created');
  assert.equal(store.remember(s, { category: 'place', content: 'I live in Munich', about: 'Alex' }).state, 'duplicate');
  const moved = store.remember(s, { category: 'place', content: 'I now live in Berlin', about: 'Alex' });
  assert.equal(moved.state, 'superseded');
  assert.equal(moved.replaced, a.memory.id);
  const old = store.get(s, 'memory', a.memory.id);
  assert.equal(old.supersededBy, moved.memory.id);
  assert.ok(old.validTo);
  const recalled = store.retrieve(s, { query: 'live berlin', limit: 5 });
  assert.deepEqual(recalled.map((r) => r.id), [moved.memory.id]);
  const strength = recalled[0].strength;
  assert.ok(strength > 0);
  await new Promise((resolve) => setTimeout(resolve, 2));
  store.retrieve(s, { query: 'berlin', limit: 1 });
  assert.ok(store.get(s, 'memory', moved.memory.id).strength > strength);

  for (const content of ['Alex works at a bakery', 'Alex likes the morning shift', 'Alex wants more free time']) {
    store.remember(s, { category: 'work', content, about: 'Alex', kind: 'fact' });
  }
  const first = store.reflect(s, { minCluster: 3 });
  assert.ok(first.created >= 1);
  assert.ok(store.list(s, 'memoryCandidate', { limit: 100 }).some((r) => r.candidate.kind === 'insight'));
  assert.equal(store.reflect(s, { minCluster: 3 }).created, 0);

  store.create(s, 'memory', { category: 'hobby', content: 'Likes dark roast coffee', about: 'Alex' });
  store.create(s, 'memory', { category: 'hobby', content: 'Likes dark roast coffee', about: 'Alex' });
  const before = store.memoryStats(s).total;
  const consolidated = store.consolidate(s);
  assert.equal(consolidated.merged, 1);
  assert.equal(store.memoryStats(s).total, before - 1);
  assert.ok(consolidated.weak.length > 0);
  assert.ok(consolidated.weak[0].heat <= consolidated.weak.at(-1).heat);

  store.forgetMemory(s, moved.memory.id);
  assert.equal(store.get(s, 'memory', moved.memory.id).expiresAt > 0, true);
  assert.ok(!store.retrieve(s, { query: 'berlin', limit: 10 }).some((r) => r.id === moved.memory.id));
});

test('learned personality traits decay only after a long silence', async (t) => {
  const dir = await mkdtemp(join(tmpdir(), 'haru-personality-'));
  const store = new Store(dir);
  t.after(() => { store.close(); return rm(dir, { recursive: true, force: true }); });
  const s = '1:2';
  store.personality(s, {
    mode: 'adaptive',
    adaptive: { humor: 'dry', vocabulary: 'casual' },
    adaptiveMeta: {
      humor: { confidence: 0.7, updated: Date.now() - 60 * DAY },
      vocabulary: { confidence: 0.8, updated: Date.now() }
    }
  });
  const result = store.personalityDecay(s, { maxAgeDays: 45 });
  assert.equal(result.removed, 1);
  assert.equal(result.remaining, 1);
  assert.equal(store.prefs(s).adaptive.humor, undefined);
  assert.equal(store.prefs(s).adaptive.vocabulary, 'casual');
  assert.equal(store.personalityHistory(s).length >= 1, true);
  assert.equal(store.personalityDecay(s, { maxAgeDays: 45 }).removed, 0);
});
