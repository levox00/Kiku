// Bridge routes from the Rune UI to the local brain service
// (BRAIN_CASCADE_INTEGRATION.md sections 3-4, control/docs/BRIDGE.md).
//
// Read routes are GET; mutations (process/approve/revoke) are POST and are only
// reachable through the control bridge's bearer-token check (startControlBridge
// rejects every non-GET request without the token from control-token).
//
// Scope and audience are host-side arguments: the UI may ask for a scope it is
// inspecting, but the values are validated here and never come from model JSON.
import { BrainError } from '../src/brain-client.js';

const SCOPE_RE = /^\d{1,20}:\d{1,20}$/;
const SNOWFLAKE = /^\d{17,20}$/;
const SESSION_RE = /^[\w:.-]{1,180}$/;
const MAX_AUDIENCE = 50;

export function brainScope(value) {
  const scope = String(value ?? '').trim();
  if (!SCOPE_RE.test(scope)) throw new Error('Scope must look like <guildId>:<userId> (Discord snowflakes).');
  return scope;
}

export function brainAudience(value, scope) {
  const raw = Array.isArray(value) ? value : String(value ?? '').split(',');
  const ids = [...new Set(raw.map((v) => String(v ?? '').trim()).filter(Boolean))];
  if (!ids.length && scope) ids.push(scope.split(':')[1]);
  if (ids.length > MAX_AUDIENCE) throw new Error(`At most ${MAX_AUDIENCE} audience ids are allowed.`);
  for (const id of ids) if (!SNOWFLAKE.test(id)) throw new Error('Every audience id must be a 17-20 digit Discord id.');
  return ids;
}

function scopeOf({ url, body }, fallback) {
  return brainScope(body?.scope ?? url.searchParams.get('scope') ?? fallback ?? '');
}
function audienceOf({ url }, scope) {
  const repeated = url.searchParams.getAll('user');
  const value = repeated.length ? repeated : url.searchParams.get('users');
  return brainAudience(value, scope);
}
const wrap = (result) => (result && typeof result === 'object' && !Array.isArray(result) ? { ok: true, ...result } : { ok: true, data: result ?? null });
const tail = (url, prefix) => decodeURIComponent(url.pathname.slice(prefix.length));

export function brainBridgeHandlers({ client, defaultScope = () => '', log = () => {} } = {}) {
  if (!client) throw new Error('brainBridgeHandlers needs a brain client.');
  const guarded = (fn) => async (ctx) => {
    try { return wrap(await fn(ctx)); }
    catch (e) {
      // Keep the message short and free of transcript text.
      const message = e instanceof BrainError ? e.message : String(e?.message ?? e).slice(0, 300);
      log(`[Brain] ${ctx?.method ?? 'GET'} ${ctx?.url?.pathname ?? ''} failed: ${message}`);
      throw e instanceof BrainError ? new BrainError(e.code, message, { endpoint: e.endpoint, status: e.status }) : new Error(message);
    }
  };
  return {
    '/api/brain/service/health': guarded(() => client.health()),
    '/api/brain/service/status': guarded(() => client.status()),
    '/api/brain/service/scopes': guarded(() => client.scopes()),
    '/api/brain/service/snapshot': guarded((ctx) => { const scope = scopeOf(ctx, defaultScope()); return client.snapshot({ scope, users: audienceOf(ctx, scope) }); }),
    '/api/brain/service/events': guarded((ctx) => {
      const scope = scopeOf(ctx, defaultScope());
      return client.events({ after: Number(ctx.url.searchParams.get('after')) || 0, scope, users: audienceOf(ctx, scope), limit: Number(ctx.url.searchParams.get('limit')) || 200 });
    }),
    '/api/brain/service/pending': guarded((ctx) => client.pending({ scope: scopeOf(ctx, defaultScope()) })),
    '/api/brain/service/person/*': guarded((ctx) => {
      const scope = scopeOf(ctx, defaultScope());
      const id = tail(ctx.url, '/api/brain/service/person/');
      if (!id) throw new Error('Person id required.');
      return client.person(id, { scope, users: audienceOf(ctx, scope) });
    }),
    '/api/brain/service/memory/*': guarded((ctx) => {
      const scope = scopeOf(ctx, defaultScope());
      const id = tail(ctx.url, '/api/brain/service/memory/');
      if (!id) throw new Error('Memory id required.');
      return client.memory(id, { scope, users: audienceOf(ctx, scope) });
    }),
    '/api/brain/service/search': guarded((ctx) => {
      const scope = scopeOf(ctx, defaultScope());
      return client.search({ scope, users: audienceOf(ctx, scope), query: String(ctx.url.searchParams.get('q') ?? '').slice(0, 200), limit: Number(ctx.url.searchParams.get('limit')) || 10 });
    }),
    // Mutations: only reachable with the control bridge bearer token.
    '/api/brain/service/process': guarded((ctx) => {
      if (ctx.method !== 'POST') throw new Error('Use POST.');
      const scope = scopeOf(ctx, defaultScope());
      const session = String(ctx.body?.session ?? '').trim();
      if (!SESSION_RE.test(session)) throw new Error('A valid session id is required.');
      return client.process({ scope, session });
    }),
    '/api/brain/service/approve': guarded((ctx) => {
      if (ctx.method !== 'POST') throw new Error('Use POST.');
      const scope = scopeOf(ctx, defaultScope());
      const id = Number(ctx.body?.id);
      if (!Number.isInteger(id) || id <= 0) throw new Error('A positive memory id is required.');
      return client.approve({ scope, id });
    }),
    '/api/brain/service/revoke': guarded((ctx) => {
      if (ctx.method !== 'POST') throw new Error('Use POST.');
      const scope = scopeOf(ctx, defaultScope());
      const userId = String(ctx.body?.userId ?? ctx.body?.user_id ?? '').trim();
      if (!SNOWFLAKE.test(userId)) throw new Error('A 17-20 digit Discord user id is required.');
      return client.revoke({ scope, userId });
    }),
  };
}
