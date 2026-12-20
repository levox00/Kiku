// Client for the local brain service (Brain_Cascade_Starter, 127.0.0.1:8766).
// See docs/BRAIN_CASCADE_INTEGRATION.md section 3 for the endpoint contract.
//
// Hard rules:
// - Every request has a bounded timeout (AbortController, default 2 s). The
//   voice path never awaits this client; callers fire-and-forget or await
//   outside the audio loop.
// - Errors are explicit BrainError instances with a stable code, the endpoint
//   and the HTTP status. Error messages never contain transcript text, search
//   queries or user ids, so they are safe to log.
// - Audience arguments (users) must come from authenticated host context,
//   never from model output or untrusted UI.

export const DEFAULT_BRAIN_URL = 'http://127.0.0.1:8766';
export const DEFAULT_BRAIN_TIMEOUT_MS = 2000;

// Only the voice capture path uses this prefilter. Never drop a manually
// submitted segment or change what the listener, dialogue or moderation hears.
// Match the entire utterance. A greeting followed by a fact still goes through.
const FILLER = new Set((
  'ah aha ahh also danke dankeschön dankeschon doch echt genau gut hallo hey hi hm hmm hmmm ja jo jup klar kiku ' +
  'mh mhm mhh moin nee nein na nö nun ok okay schön so super tschüss und wow äh ähm alright bye cool great hello huh ' +
  'indeed mm mmm nah nice no nope oh right sure thanks uh uhm um well yeah yep yes yo yup'
).split(' '));
const CHATTER = [
  /^(?:thank you(?: very much)?|you re welcome|see you(?: later)?|good (?:morning|evening|night)|how are you(?: doing)?)$/u,
  /^(?:guten (?:morgen|tag|abend)|gute nacht|alles (?:klar|gut)|vielen dank|bis (?:bald|später|dann)|wie geht(?: es dir| s)?)$/u,
  /^(?:(?:can|do) you hear me(?: now)?|kannst du mich (?:jetzt )?hören|hörst du mich(?: jetzt)?)$/u,
  /^(?:(?:mic|microphone|sound|mikrofon) (?:check|test)|test(?:ing)?(?: one two(?: three)?| eins zwei(?: drei)?)?)$/u,
];
function skipCallSegment(text) {
  const words = String(text ?? '').toLowerCase().match(/[\p{Letter}\p{Number}]+/gu) ?? [];
  if (!words.length || words.every(word => FILLER.has(word))) return true;
  const line = words.join(' ');
  if (/(?:^| )(?:(?:do not|don t) (?:remember|save)|nicht merken|nicht speichern|vergiss das)(?: |$)/u.test(line)) return true;
  if (/(?:^| )(?:my (?:password|api key) is|mein (?:passwort|api schlüssel) ist)(?: |$)/u.test(line)) return true;
  const plain = line.replace(/^(?:hey |hi )?kiku /, '').replace(/ kiku$/, '');
  return CHATTER.some(pattern => pattern.test(plain));
}

export class BrainError extends Error {
  constructor(code, message, { endpoint = '', status = null, cause = null } = {}) {
    super(message);
    this.name = 'BrainError';
    this.code = code;
    this.endpoint = endpoint;
    this.status = status;
    this.cause = cause;
  }
}

const clean = (v) => String(v ?? '').trim();
const isId = (v) => /^[\w:.-]{1,180}$/.test(clean(v));

// Tolerant of either server convention: a comma list and repeated params.
function audienceFields(users) {
  // The service must authorize every listener. Never silently omit a listener
  // from a large room or discard a missing or malformed ID.
  const list = Array.isArray(users) ? Array.from(users, clean) : null;
  if (!list || list.length > 50 || !list.every(isId)) {
    throw new BrainError('brain_bad_argument', 'A valid audience of at most 50 listeners is required.');
  }
  return list.length ? { users: list.join(','), user: list } : {};
}

export class BrainClient {
  constructor({ baseUrl = DEFAULT_BRAIN_URL, token = '', timeoutMs = DEFAULT_BRAIN_TIMEOUT_MS, fetchImpl = globalThis.fetch, log = () => {} } = {}) {
    if (typeof fetchImpl !== 'function') throw new Error('BrainClient needs fetch.');
    this.baseUrl = String(baseUrl || DEFAULT_BRAIN_URL).replace(/\/+$/, '');
    this.token = clean(token);
    this.timeoutMs = Number.isFinite(Number(timeoutMs)) && Number(timeoutMs) > 0 ? Math.min(60000, Number(timeoutMs)) : DEFAULT_BRAIN_TIMEOUT_MS;
    this.fetchImpl = fetchImpl;
    this.log = log;
  }

  get url() { return this.baseUrl; }

  async request(method, path, { query = null, body = null, timeoutMs = this.timeoutMs, signal = null } = {}) {
    const url = new URL(this.baseUrl + path);
    if (query) for (const [key, value] of Object.entries(query)) {
      if (value === undefined || value === null || value === '') continue;
      if (Array.isArray(value)) for (const item of value) url.searchParams.append(key, String(item));
      else url.searchParams.set(key, String(value));
    }
    const controller = new AbortController();
    const ms = Number.isFinite(Number(timeoutMs)) && Number(timeoutMs) > 0 ? Number(timeoutMs) : this.timeoutMs;
    const timer = setTimeout(() => controller.abort(new BrainError('brain_timeout', `Brain request timed out after ${ms} ms.`, { endpoint: path })), ms);
    timer.unref?.();
    const onAbort = () => controller.abort(signal.reason);
    if (signal) {
      if (signal.aborted) controller.abort(signal.reason);
      else signal.addEventListener('abort', onAbort, { once: true });
    }
    try {
      const headers = { accept: 'application/json' };
      if (body !== null) headers['content-type'] = 'application/json';
      if (this.token) headers.authorization = `Bearer ${this.token}`;
      const res = await this.fetchImpl(url, { method, redirect:'error', headers, ...(body !== null ? { body: JSON.stringify(body) } : {}), signal: controller.signal });
      const text = await res.text();
      if (!res.ok) {
        // The service answers {ok:false,error:{code,message}}. Surface its message
        // (never the request query or body) so callers can act on it.
        let detail = '';
        try { const parsed = JSON.parse(text); detail = String(parsed?.error?.message ?? parsed?.error ?? '').slice(0, 200); } catch {}
        throw new BrainError('brain_http_error', `Brain service returned HTTP ${res.status}${res.statusText ? ' ' + res.statusText : ''}.${detail ? ' ' + detail : ''}`, { endpoint: path, status: res.status });
      }
      if (!text) return null;
      try { return JSON.parse(text); }
      catch { throw new BrainError('brain_bad_json', 'Brain service returned invalid JSON.', { endpoint: path, status: res.status }); }
    } catch (e) {
      if (e instanceof BrainError) throw e;
      if (signal?.aborted) throw new BrainError('brain_aborted', 'Brain request was cancelled.', { endpoint: path, cause: e });
      if (controller.signal.aborted) throw new BrainError('brain_timeout', `Brain request timed out after ${ms} ms.`, { endpoint: path, cause: e });
      throw new BrainError('brain_unreachable', `Brain service is not reachable at ${this.baseUrl}.`, { endpoint: path, cause: e });
    } finally {
      clearTimeout(timer);
      if (signal) signal.removeEventListener('abort', onAbort);
    }
  }

  // Read-only endpoints.
  health(opts) { return this.request('GET', '/health', opts); }
  status(opts) { return this.request('GET', '/status', opts); }
  scopes(opts) { return this.request('GET', '/scopes', opts); }
  pending({ scope, ...opts } = {}) { return this.request('GET', '/pending', { ...opts, query: { scope } }); }
  async snapshot({ scope, users = [], limit = 500, cursor, ...opts } = {}) {
    return this.request('GET', '/snapshot', { ...opts, query: { scope, ...audienceFields(users), limit: Math.max(1,Math.min(2000,Number(limit)||500)), cursor } });
  }
  async events({ after = 0, scope, users = [], limit = 200, ...opts } = {}) {
    return this.request('GET', '/events', { ...opts, query: { after: Math.max(0, Number(after) || 0), scope, ...audienceFields(users), limit } });
  }
  async person(id, { scope, users = [], ...opts } = {}) {
    if (!isId(id)) return Promise.reject(new BrainError('brain_bad_argument', 'A valid person id is required.', { endpoint: '/person' }));
    return this.request('GET', `/person/${encodeURIComponent(clean(id))}`, { ...opts, query: { scope, ...audienceFields(users) } });
  }
  async memory(id, { scope, users = [], ...opts } = {}) {
    if (!isId(id)) return Promise.reject(new BrainError('brain_bad_argument', 'A valid memory id is required.', { endpoint: '/memory' }));
    return this.request('GET', `/memory/${encodeURIComponent(clean(id))}`, { ...opts, query: { scope, ...audienceFields(users) } });
  }
  async search({ scope, users = [], query = '', limit = 10, ...opts } = {}) {
    return this.request('GET', '/search', { ...opts, query: { scope, ...audienceFields(users), q: query, limit: Math.max(1, Math.min(50, Number(limit) || 10)) } });
  }

  // The voice orchestrator uses the same scoped, audience-checked search route.
  retrieve(args = {}) { return this.search(args); }

  // Mutations. The local control bridge additionally requires its bearer token
  // before it proxies any of these (control/docs/BRIDGE.md).
  voiceState({ voiceBusy, callEnded, rememberRequested, freeVramMib, ...opts } = {}) {
    const body = {};
    for (const [key, value] of [['voice_busy', voiceBusy], ['call_ended', callEnded], ['remember_requested', rememberRequested]]) {
      if (value !== undefined) {
        if (typeof value !== 'boolean') return Promise.reject(new BrainError('brain_bad_argument', 'Voice state flags must be booleans.', { endpoint: '/voice' }));
        body[key] = value;
      }
    }
    if (freeVramMib !== undefined) {
      if (freeVramMib !== null && (!Number.isSafeInteger(freeVramMib) || freeVramMib < 0)) return Promise.reject(new BrainError('brain_bad_argument', 'Free VRAM must be a non-negative integer.', { endpoint: '/voice' }));
      body.free_vram_mib = freeVramMib;
    }
    return this.request('POST', '/voice', { ...opts, body });
  }
  async ingestCallSegment(segment) {
    if (skipCallSegment(segment?.text)) return { skipped:true };
    return this.ingest(segment);
  }
  ingest({ scope, session, speaker, externalId, atMs = Date.now(), text, ...opts } = {}) {
    const body = { scope: clean(scope), session: clean(session), speaker: clean(speaker), external_id: clean(externalId), at_ms: Math.max(0, Math.round(Number(atMs) || Date.now())), text: String(text ?? '').slice(0, 4096) };
    return this.request('POST', '/ingest', { ...opts, body });
  }
  process({ scope, session, ...opts } = {}) {
    return this.request('POST', '/process', { ...opts, body: { scope: clean(scope), session: clean(session) } });
  }
  approve({ scope, id, ...opts } = {}) {
    return this.request('POST', '/approve', { ...opts, body: { scope: clean(scope), id: Number(id) } });
  }
  revoke({ scope, userId, ...opts } = {}) {
    // The service's RevokeRequest field is `user` (deny_unknown_fields).
    return this.request('POST', '/revoke', { ...opts, body: { scope: clean(scope), user: clean(userId) } });
  }
  // Trusted consent flow only (never model output). The DB actor has a Grant
  // command; the HTTP surface of the service must expose it for this to work.
  grant({ scope, userId, name = '', ...opts } = {}) {
    return this.request('POST', '/grant', { ...opts, body: { scope: clean(scope), user: clean(userId), name: clean(name).slice(0, 100) } });
  }

  // True when the service answers /health within the timeout; never throws.
  async available(timeoutMs = 500) {
    try { await this.health({ timeoutMs }); return true; } catch { return false; }
  }
}

export default BrainClient;
