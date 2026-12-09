// Projection of the real SQLite brain into the graph the Brain UI renders
// (control/docs/BRAIN_GRAPH.md sections 4, 9, 11 and 14). Nothing here is
// invented: nodes and edges come from persisted items, prefs, tags and links.
import { MEMORY_KINDS } from './brain.js';

const SELF = 'self';
const KIND_ORDER = { self: 0, person: 1, topic: 2, memory: 3 };
const clean = (v) => String(v ?? '').replace(/\s+/g, ' ').trim();
const short = (v, n) => clean(v).slice(0, n);
const userOfScope = (scope) => {
  const s = String(scope ?? '');
  if (!s || s === '@bot') return null;
  const parts = s.split(':');
  return parts.length > 1 ? parts.at(-1) : null;
};
const tagsOf = (m) => [...new Set((Array.isArray(m?.keywords) ? m.keywords : []).map((x) => clean(x)).filter(Boolean))].slice(0, 12);
const isSelfMemory = (m, selfName) => {
  if (m.scope === '@bot') return true;
  const name = clean(selfName).toLowerCase();
  return !!name && clean(m.about).toLowerCase() === name;
};

function allRows(store, kind) {
  // store.row() parses the body but drops the SQL scope column, so put it back.
  return store.db.prepare('SELECT * FROM items WHERE kind=? ORDER BY updated DESC').all(kind).map((r) => ({ ...store.row(r), scope: r.scope }));
}
function allMemories(store) { return allRows(store, 'memory'); }
function allPersons(store) { return allRows(store, 'person'); }
function allScopes(store) {
  return store.db.prepare('SELECT scope FROM prefs UNION SELECT scope FROM items').all().map((r) => r.scope).filter((s) => s && s !== '@bot');
}
function memorySummary(m) {
  return { id: m.id, kind: m.kind ?? 'fact', category: m.category ?? '', content: m.content ?? '', about: m.about ?? '', scope: m.scope ?? '', at: m.updated ?? null };
}

export function projectGraph(store, { scope = null } = {}) {
  const only = scope ? String(scope) : null;
  const memories = allMemories(store).filter((m) => !only || m.scope === only);
  const personRows = allPersons(store).filter((p) => !only || p.scope === only);
  const scopes = allScopes(store).filter((s) => !only || s === only);
  const memoryIds = new Set(memories.map((m) => m.id));
  const nodes = new Map();
  const edges = new Map();
  const addNode = (node) => { if (!nodes.has(node.id)) nodes.set(node.id, node); return nodes.get(node.id); };
  // Edges are undirected: the same pair/kind is stored once and its weight counts the real relations behind it.
  const addEdge = (from, to, kind, weight = 1) => {
    if (!from || !to || from === to) return;
    const [a, b] = from < to ? [from, to] : [to, from];
    const key = kind + ':' + a + ':' + b;
    const edge = edges.get(key);
    if (edge) edge.weight = (edge.weight ?? 1) + weight;
    else edges.set(key, { from, to, kind, weight });
  };

  const identity = store.identity();
  const prefs = store.prefs(only ?? '@bot');
  let character = null;
  try { if (prefs.character) character = store.get(only ?? '@bot', 'character', prefs.character); } catch {}
  const selfName = character?.name || identity.name;
  addNode({ id: SELF, kind: 'self', label: selfName, subtype: 'character', at: character?.updated ?? null });

  // Persons are Discord users really known from person rows or scopes.
  const people = new Map();
  const touchPerson = (userId, { name = '', at = null } = {}) => {
    if (!userId) return;
    const person = people.get(userId) ?? { userId, name: '', at: null };
    if (name) person.name = name;
    if (at && (!person.at || at > person.at)) person.at = at;
    people.set(userId, person);
  };
  for (const row of personRows) touchPerson(row.userId, { name: row.name, at: row.lastSeen ?? row.updated });
  for (const s of scopes) touchPerson(userOfScope(s));
  for (const m of memories) touchPerson(userOfScope(m.scope), { at: m.updated });
  for (const p of people.values()) {
    addNode({ id: 'person:' + p.userId, kind: 'person', label: p.name || 'User ' + p.userId, subtype: 'discord-user', at: p.at });
    addEdge(SELF, 'person:' + p.userId, 'self-person');
  }

  for (const m of memories) addNode({ id: 'memory:' + m.id, kind: 'memory', label: short(m.content, 80) || '(empty memory)', subtype: MEMORY_KINDS.includes(m.kind) ? m.kind : 'fact', at: m.updated ?? null });

  const topics = new Map();
  for (const m of memories) {
    const mid = 'memory:' + m.id;
    const uid = userOfScope(m.scope);
    if (uid && people.has(uid)) addEdge('person:' + uid, mid, 'person-memory');
    if (isSelfMemory(m, selfName)) addEdge(SELF, mid, 'self-memory');
    for (const tag of tagsOf(m)) {
      topics.set(tag, (topics.get(tag) ?? 0) + 1);
      addEdge(mid, 'topic:' + tag, 'memory-topic');
    }
    for (const link of Array.isArray(m.links) ? m.links : []) if (memoryIds.has(link)) addEdge(mid, 'memory:' + link, 'memory-memory');
    if (m.supersededBy && memoryIds.has(m.supersededBy)) addEdge(mid, 'memory:' + m.supersededBy, 'memory-memory');
  }
  for (const [tag, count] of topics) addNode({ id: 'topic:' + tag, kind: 'topic', label: tag, subtype: 'tag', at: null, weight: count });

  // Weight is the real degree (or the real memory count for topics), never an invented importance.
  const degree = new Map();
  for (const e of edges.values()) {
    degree.set(e.from, (degree.get(e.from) ?? 0) + 1);
    degree.set(e.to, (degree.get(e.to) ?? 0) + 1);
  }
  for (const node of nodes.values()) node.weight = degree.get(node.id) ?? 0;

  const list = [...nodes.values()].sort((a, b) => (KIND_ORDER[a.kind] ?? 9) - (KIND_ORDER[b.kind] ?? 9) || a.id.localeCompare(b.id));
  return { revision: store.eventHead(), nodes: list, edges: [...edges.values()] };
}

export function nodeDetails(store, id, { scope = null } = {}) {
  const raw = String(id ?? '');
  if (raw === SELF) return selfDetails(store, scope);
  const sep = raw.indexOf(':');
  const kind = sep < 0 ? raw : raw.slice(0, sep);
  const key = sep < 0 ? '' : raw.slice(sep + 1);
  if (kind === 'person') return personDetails(store, key, scope);
  if (kind === 'memory') return memoryDetails(store, key);
  if (kind === 'topic') return topicDetails(store, key);
  return { ok: false, error: 'Unknown node.' };
}

function selfDetails(store, scope = null) {
  const s = scope ? String(scope) : '@bot';
  const identity = store.identity();
  let p = store.prefs(s), character = null, characterScope = s;
  try { if (p.character) character = store.get(s, 'character', p.character); } catch {}
  // The self node is global: without a scope fall back to the most recent real character.
  if (!character) {
    const row = store.db.prepare("SELECT * FROM items WHERE kind='character' ORDER BY updated DESC LIMIT 1").get();
    if (row) { character = store.row(row); characterScope = row.scope; }
  }
  if (s === '@bot' && characterScope !== '@bot') p = store.prefs(characterScope);
  const memories = allMemories(store).filter((m) => m.scope === s || m.scope === characterScope || isSelfMemory(m, character?.name || identity.name));
  return {
    ok: true,
    node: { id: SELF, kind: 'self', label: character?.name || identity.name, subtype: 'character', at: character?.updated ?? null, weight: memories.length },
    self: {
      identity,
      character,
      personality: { mode: p.mode, stable: p.stable ?? {}, adaptive: p.adaptive ?? {}, adaptiveMeta: p.adaptiveMeta ?? {}, mood: p.mood ?? null, bond: p.bond ?? null },
      memories: memories.map(memorySummary),
    },
  };
}

function personDetails(store, userId, scope = null) {
  const only = scope ? String(scope) : null;
  const rows = allPersons(store).filter((r) => r.userId === userId && (!only || r.scope === only)).sort((a, b) => (b.lastSeen ?? 0) - (a.lastSeen ?? 0));
  const memories = allMemories(store).filter((m) => userOfScope(m.scope) === userId && (!only || m.scope === only));
  const grouped = {};
  for (const m of memories) (grouped[m.kind ?? 'fact'] ??= []).push(memorySummary(m));
  const firstSeen = Math.min(...[...rows.map((r) => Number(r.firstSeen)), ...memories.map((m) => Number(m.updated))].filter(Number.isFinite));
  const lastUpdate = Math.max(...[...rows.map((r) => Number(r.lastSeen)), ...memories.map((m) => Number(m.updated))].filter(Number.isFinite));
  const name = rows.find((r) => r.name)?.name || 'User ' + userId;
  return {
    ok: true,
    node: { id: 'person:' + userId, kind: 'person', label: name, subtype: 'discord-user', at: Number.isFinite(lastUpdate) ? lastUpdate : null, weight: memories.length },
    person: { id: rows[0]?.id ?? null, userId, name, firstSeen: Number.isFinite(firstSeen) ? firstSeen : null, lastUpdate: Number.isFinite(lastUpdate) ? lastUpdate : null, seen: rows.reduce((n, r) => n + (r.seen ?? 1), 0), scopes: [...new Set(rows.map((r) => r.scope))] },
    memories: grouped,
  };
}

function memoryDetails(store, itemId) {
  const r = store.db.prepare("SELECT * FROM items WHERE kind='memory' AND id=?").get(itemId);
  if (!r) return { ok: false, error: 'Unknown node.' };
  const m = { ...store.row(r), scope: r.scope };
  return { ok: true, node: { id: 'memory:' + m.id, kind: 'memory', label: short(m.content, 80) || '(empty memory)', subtype: m.kind ?? 'fact', at: m.updated ?? null, weight: tagsOf(m).length }, memory: m };
}

function topicDetails(store, rawTag) {
  let tag = rawTag;
  try { tag = decodeURIComponent(rawTag); } catch {}
  const memories = allMemories(store).filter((m) => tagsOf(m).includes(tag));
  return {
    ok: true,
    node: { id: 'topic:' + tag, kind: 'topic', label: tag, subtype: 'tag', at: memories[0]?.updated ?? null, weight: memories.length },
    topic: { tag, memories: memories.map(memorySummary) },
  };
}
