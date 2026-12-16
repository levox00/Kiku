// Local control bridge for the Haru interface. Binds to 127.0.0.1 only; the
// bearer token lives in data/companion-studio/control-token and never leaves
// the machine. See control/docs/BRIDGE.md.
import { createServer } from 'node:http';
import { randomBytes, timingSafeEqual } from 'node:crypto';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const MAX_BODY = 64 * 1024;
const PRIVATE_GETS = new Set(['/api/personality', '/api/members', '/api/log', '/api/live-timing', '/api/servers',
  '/api/moderation', '/api/integrations', '/api/discord', '/api/discord/stop']);
const privateGet = path => path.startsWith('/api/brain/') || PRIVATE_GETS.has(path);
// A route returns STREAM after taking over the response itself (SSE, ...).
export const STREAM = Symbol('stream');

function send(res, code, body) {
  const payload = Buffer.from(JSON.stringify(body));
  res.writeHead(code, { 'Content-Type': 'application/json; charset=utf-8', 'Cache-Control': 'no-store', 'Content-Length': payload.length });
  res.end(payload);
}

export function startControlBridge({ dataDir, port = 8765, extractKey = '', handlers = {}, onRequest = null, log = console.log }) {
  const tokenFile = join(dataDir, 'control-token');
  let token = '';
  try { token = readFileSync(tokenFile, 'utf8').trim(); } catch {}
  if (!token) {
    token = randomBytes(24).toString('hex');
    mkdirSync(dataDir, { recursive: true });
    writeFileSync(tokenFile, token, { mode: 0o600 });
  }
  // Exact routes first; a key ending in * is a prefix route (e.g. /api/brain/node/*).
  const routeFor = (pathname) => {
    if (handlers[pathname]) return handlers[pathname];
    let best = null;
    for (const [key, fn] of Object.entries(handlers)) {
      if (!key.endsWith('*')) continue;
      const prefix = key.slice(0, -1);
      if (pathname.startsWith(prefix) && (!best || prefix.length > best.prefix.length)) best = { prefix, fn };
    }
    return best?.fn ?? null;
  };
  const authorized = (req, expected) => {
    const header = req.headers.authorization ?? '';
    const given = header.startsWith('Bearer ') ? header.slice(7) : '';
    const a = Buffer.from(given), b = Buffer.from(expected);
    return a.length === b.length && a.length > 0 && timingSafeEqual(a, b);
  };
  // Responses a route owns (SSE streams). They are ended on close so the HTTP
  // server can shut down instead of waiting forever for open sockets.
  const streams = new Set();
  const server = createServer(async (req, res) => {
    try {
      onRequest?.();
      const url = new URL(req.url ?? '/', 'http://127.0.0.1');
      const route = routeFor(url.pathname);
      if (!route) return send(res, 404, { error: 'Not found.' });
      const method = req.method ?? 'GET';
      const extraction = url.pathname === '/api/brain/extract';
      const auth = authorized(req, extraction ? extractKey : token);
      if (extraction && method !== 'POST') return send(res,405,{error:'POST required.'});
      if ((method !== 'GET' || privateGet(url.pathname)) && !auth) return send(res, 401, { error: 'Unauthorized.' });
      let body = null;
      if (method !== 'GET') {
        // Server avatars and Brain extraction schemas may be larger. Keep byte limits and UTF-8
        // intact even when a nickname spans more than one network chunk.
        const profile = method === 'POST' && url.pathname === '/api/integrations';
        const limit = profile || extraction ? 530 * 1024 : MAX_BODY;
        const chunks = [];
        let size = 0;
        for await (const chunk of req) {
          size += chunk.length;
          if (size > limit) return send(res, 413, { error: 'Body too large.' });
          chunks.push(chunk);
        }
        try { body = size ? JSON.parse(Buffer.concat(chunks).toString('utf8')) : {}; }
        catch { return send(res, 400, { error: 'Invalid JSON.' }); }
        if (!extraction && size > MAX_BODY && body?.page !== 'profile') return send(res, 413, { error: 'Body too large.' });
      }
      const out = await route({ method, url, body, auth, req, res });
      if (out === STREAM) {
        streams.add(res);
        res.once('close', () => streams.delete(res));
        return;
      }
      return send(res, res.statusCode, out ?? { ok: true });
    } catch (e) {
      if (!res.headersSent) return send(res, 500, { error: String(e?.message ?? e).slice(0, 300) });
      try { res.end(); } catch {}
    }
  });
  server.on('error', (e) => log(`[Control] Bridge failed: ${e?.code ?? e?.name ?? 'error'}`));
  server.listen(port, '127.0.0.1', () => log(`[Control] Bridge on http://127.0.0.1:${server.address()?.port ?? port}`));
  server.unref?.();
  let closing = null;
  return {
    server,
    get port() { return server.address()?.port ?? port; },
    tokenFile,
    close: () => closing ??= new Promise((done) => {
      for (const res of streams) { try { res.end(); } catch {} }
      streams.clear();
      if (!server.listening) return done();
      server.close(() => done());
      server.closeIdleConnections?.();
    }),
  };
}

// ---------------------------------------------------------------------------
// Brain event push (control/docs/LIVE_BRAIN.md section 2)
//
// The SQLite outbox stays the single source of truth. Each SSE subscriber only
// remembers a cursor (last delivered seq); on every notification it re-reads
// eventsSince(cursor) and writes the frames. There is no in-memory event queue,
// so a slow client cannot grow server memory: delivery pauses on socket
// backpressure and resumes from the outbox on 'drain'. If a subscriber's socket
// buffer exceeds maxBufferedBytes anyway, the stream is closed (documented
// choice) and the client reconnects with since/Last-Event-ID, replaying exactly
// the missing events. Reconnects can neither miss nor duplicate an event.
// ---------------------------------------------------------------------------
export const SSE_HEARTBEAT_MS = 15000;
export const SSE_MAX_BUFFERED_BYTES = 256 * 1024;
const REPLAY_BATCH = 200;

export function createBrainEventStream({ store, heartbeatMs = SSE_HEARTBEAT_MS, maxBufferedBytes = SSE_MAX_BUFFERED_BYTES, log = () => {} }) {
  const subscribers = new Set();
  const detachers = new Set();
  let heartbeat = null;
  let closed = false;
  let scheduled = false;

  const frame = (e) => `id: ${e.seq}\nevent: brain\ndata: ${JSON.stringify(e)}\n\n`;

  function stopHeartbeat() {
    if (!heartbeat) return;
    clearInterval(heartbeat);
    heartbeat = null;
  }

  function drop(sub, reason) {
    if (sub.closed) return;
    sub.closed = true;
    subscribers.delete(sub);
    try { sub.res.end(); } catch {}
    if (!subscribers.size) stopHeartbeat();
    if (reason) log(`[Brain] Closed a subscriber stream: ${reason}.`);
  }

  function pump(sub) {
    if (closed || sub.closed || sub.blocked) return;
    for (;;) {
      if (sub.res.writableLength > maxBufferedBytes) return drop(sub, 'socket buffer limit exceeded; reconnect with since');
      const events = store.eventsSince(sub.lastSeq, { limit: REPLAY_BATCH });
      if (!events.length) return;
      for (const event of events) {
        sub.lastSeq = event.seq;
        if (!sub.res.write(frame(event))) {
          sub.blocked = true;
          sub.res.once('drain', () => { sub.blocked = false; pump(sub); });
          return;
        }
      }
      if (events.length < REPLAY_BATCH) return;
    }
  }

  function subscribe({ req, res, since = 0 }) {
    if (closed) {
      try { res.writeHead(503, { 'Content-Type': 'application/json', 'Cache-Control': 'no-store' }); res.end('{"error":"Stream closed."}'); } catch {}
      return null;
    }
    res.writeHead(200, {
      'Content-Type': 'text/event-stream; charset=utf-8',
      'Cache-Control': 'no-store',
      Connection: 'keep-alive',
      'X-Accel-Buffering': 'no',
    });
    res.write(': connected\n\n');
    const sub = { res, lastSeq: Math.max(0, Math.floor(Number(since) || 0)), closed: false, blocked: false };
    subscribers.add(sub);
    const remove = () => {
      if (sub.closed) return;
      sub.closed = true;
      subscribers.delete(sub);
      if (!subscribers.size) stopHeartbeat();
    };
    res.on('close', remove);
    res.on('error', remove);
    if (!heartbeat) {
      heartbeat = setInterval(() => {
        for (const s of subscribers) {
          if (s.blocked || s.res.writableLength >= maxBufferedBytes) continue;
          try { s.res.write(': ping\n\n'); } catch {}
        }
      }, heartbeatMs);
      heartbeat.unref?.();
    }
    pump(sub);
    return sub;
  }

  // GET /api/brain/events/stream?since=<seq>  (Last-Event-ID is honoured too)
  function handle({ url, req, res }) {
    const raw = url.searchParams.get('since') ?? req?.headers?.['last-event-id'] ?? '0';
    subscribe({ req, res, since: raw });
    return STREAM;
  }

  // Coalesced push notification. Deferred to a microtask on purpose: Store
  // mutations emit inside synchronous transactions, so the microtask runs only
  // after COMMIT and a subscriber can never read an uncommitted event (a
  // rolled-back emit simply finds nothing).
  function notify() {
    if (closed || scheduled) return;
    scheduled = true;
    queueMicrotask(() => {
      scheduled = false;
      for (const sub of [...subscribers]) pump(sub);
    });
  }

  // Dispatcher wiring: notify after every outbox insert on this store.
  function attach(target = store) {
    if (target.__brainEventsAttached) return () => {};
    const emit = target.emit;
    target.emit = function (...args) {
      const result = emit.apply(this, args);
      notify();
      return result;
    };
    Object.defineProperty(target, '__brainEventsAttached', { value: true, configurable: true });
    const detach = () => {
      if (!target.__brainEventsAttached) return;
      delete target.__brainEventsAttached;
      delete target.emit;
    };
    detachers.add(detach);
    return detach;
  }

  function close() {
    if (closed) return;
    closed = true;
    stopHeartbeat();
    for (const sub of [...subscribers]) drop(sub);
    for (const detach of detachers) detach();
    detachers.clear();
  }

  return { handle, notify, attach, close, subscribe, get subscribers() { return subscribers.size; } };
}
