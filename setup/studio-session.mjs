import { timingSafeEqual } from 'node:crypto';
import { closeSync, mkdirSync, openSync, readFileSync, statSync, unlinkSync, writeFileSync } from 'node:fs';
import { relative, resolve } from 'node:path';

const validKey = value => typeof value === 'string' && /^[a-fA-F0-9]{32}$/.test(value);
const failure = (status, message) => Object.assign(new Error(message), {studioStatus:status});

// Consume these two variables before constructing model/audio workers. The
// key never goes into a file, command line, status response or log message.
export function takeStudioSession(env = process.env) {
  const key = env.KIKU_STUDIO_SESSION;
  const parent = env.KIKU_STUDIO_PARENT;
  delete env.KIKU_STUDIO_SESSION;
  delete env.KIKU_STUDIO_PARENT;
  if (!key) return null;
  if (!validKey(key) || (parent && (!/^[1-9]\d{0,9}$/.test(parent) || Number(parent) > 0x7fffffff))) {
    throw failure('config', 'Invalid Studio startup parameters.');
  }
  return {key, parent:Number(parent) || 0};
}

export function studioHostEnv(root, entry, session) {
  if (!session) return {};
  if (relative(resolve(root, 'setup/studio-host.mjs'), entry)) {
    throw failure('custom', 'Start a custom BOT_ENTRY manually.');
  }
  return {KIKU_STUDIO_SESSION:session.key, ...(session.parent && {KIKU_STUDIO_PARENT:String(session.parent)})};
}

const codes = new Set(['starting','login','registering','ready','stopping','token','intents','guild',
  'port','locked','config','custom','network','startup']);
export function studioMarker(session, code, write = console.log) {
  if (session) write('KIKU_STUDIO_STATUS=' + (codes.has(code) ? code : 'startup'));
}

export function startupStatus(error, fallback = 'startup') {
  if (codes.has(error?.studioStatus)) return error.studioStatus;
  const message = String(error?.message ?? '');
  if (error?.code === 'TokenInvalid' || error?.code === 4004 || error?.status === 401 ||
      /authentication failed|DISCORD_TOKEN/i.test(message)) return 'token';
  if ([4013,4014].includes(error?.code) || /(?:invalid|disallowed) intents/i.test(message)) return 'intents';
  if (/DISCORD_GUILD_ID/i.test(message) || [10004,50001,50013].includes(error?.code)) return 'guild';
  if (error?.code === 'EADDRINUSE') return 'port';
  if (['ENOTFOUND','ECONNRESET','ETIMEDOUT','ECONNREFUSED','EAI_AGAIN'].includes(error?.code)) return 'network';
  return fallback;
}

// Signal 0 only checks existence. Lack of access does not prove that the
// parent or an existing launcher has gone away.
function processExists(pid) {
  try { process.kill(pid, 0); return true; }
  catch (error) { return error.code !== 'ESRCH'; }
}

export function watchStudioParent(session, onExit, exists = processExists) {
  const check = () => {
    if (session?.parent && !exists(session.parent)) onExit();
  };
  const timer = session?.parent ? setInterval(check, 500).unref() : null;
  return {check, close:() => clearInterval(timer)};
}

export async function connectStudioBot({client, events, token, guildId, commands, lifecycle}) {
  // The gateway's login promise and ClientReady may settle in either order.
  // A terminal shard close can otherwise leave the latter pending forever.
  let ready, disconnected;
  const gateway = new Promise((resolve, reject) => {
    ready = resolve;
    disconnected = event => reject(failure(startupStatus(event, 'network'), 'Discord gateway disconnected.'));
    client.once(events.ClientReady, ready);
    client.once(events.ShardDisconnect, disconnected);
  });
  try {
    await Promise.all([client.login(token), gateway]);
  } finally {
    client.off(events.ClientReady, ready);
    client.off(events.ShardDisconnect, disconnected);
  }
  if (lifecycle.stopping) return;
  lifecycle.registering();
  try {
    const guild = await client.guilds.fetch(guildId);
    // Keep individual guild upserts so other registered bot commands survive.
    for (const command of commands) {
      if (lifecycle.stopping) return;
      await guild.commands.create(command);
    }
  } catch (error) {
    throw failure(startupStatus(error, 'guild'), 'Discord command registration failed.');
  }
  lifecycle.ready();
}

export function acquireLauncherLock(root, exists = processExists) {
  const dir = resolve(root, 'data');
  mkdirSync(dir, {recursive:true});
  const path = resolve(dir, 'launcher.lock');
  const record = JSON.stringify({pid:process.pid, started:Date.now()});
  const locked = () => failure('locked', 'Another launcher is running. Stop it first.');
  function create() {
    const fd = openSync(path, 'wx');
    try { writeFileSync(fd, record); } finally { closeSync(fd); }
  }
  try { create(); } catch (error) {
    if (error.code !== 'EEXIST') throw error;
    // Serialize stale-file recovery so that two starting processes cannot
    // both remove a stale lock and then remove each other's new lock.
    const recovery = path + '.recover';
    let fd;
    try { fd = openSync(recovery, 'wx'); }
    catch (e) { if (e.code === 'EEXIST') throw locked(); throw e; }
    try {
      let pid;
      try { pid = JSON.parse(readFileSync(path, 'utf8')).pid; } catch {}
      if (Number.isInteger(pid) && pid > 0 ? exists(pid) : Date.now() - statSync(path).mtimeMs <= 600_000) throw locked();
      unlinkSync(path);
      create();
    } catch (e) {
      if (e.code === 'EEXIST' || e.code === 'ENOENT') throw locked();
      throw e;
    } finally {
      closeSync(fd);
      unlinkSync(recovery);
    }
  }
  return () => {
    try { if (readFileSync(path, 'utf8') === record) unlinkSync(path); } catch {}
  };
}

function deny(res, status, error) {
  res.statusCode = status;
  return {ok:false, error};
}

export function studioLifecycle({session, connected, busy, shutdown, write, exists, localOnly=false}) {
  let phase = 'login', mutations = 0;
  const owns = value => !!session && validKey(value) && timingSafeEqual(Buffer.from(value), Buffer.from(session.key));
  const update = value => {
    phase = value;
    studioMarker(session, phase, write);
  };
  const stop = () => {
    if (phase === 'stopping') return true;
    if (mutations || busy()) return false;
    closing();
    studioMarker(session, 'stopping', write);
    // Do not await bridge.close() in its own request. shutdown reserves the
    // process synchronously and the bridge drains the response normally.
    void shutdown();
    return true;
  };
  const parent = watchStudioParent(session, stop, exists);
  function closing() {
    parent.close();
    phase = 'stopping';
  }
  const status = ({method, req, res}) => {
    if (method !== 'GET') return deny(res, 405, 'method');
    const ready = phase === 'ready' && !!connected();
    return {ok:true, ready, ...(localOnly && {localOnly:true}), managed:!!session, owned:owns(req.headers['x-kiku-session']),
      phase:!ready && phase === 'ready' ? 'reconnecting' : phase};
  };
  const requestStop = ({method, body, res}) => {
    if (method !== 'POST') return deny(res, 405, 'method');
    if (!owns(body?.session)) return deny(res, 403, 'not_owned');
    if (!stop()) return deny(res, 409, 'busy');
    res.setHeader('Connection', 'close');
    return {ok:true, stopping:true};
  };
  return {
    get stopping() { return phase === 'stopping'; },
    login() { parent.check(); if (phase !== 'stopping') update('login'); },
    registering() { if (phase !== 'stopping') update('registering'); },
    ready() {
      parent.check();
      // Keep observing the owner. If Studio closes during a call or a job,
      // stop at the next idle check instead of leaving a hidden bot running.
      if (phase !== 'stopping') {
        phase = 'ready';
        if (connected()) studioMarker(session, phase, write);
      }
    },
    closing,
    handlers(routes) {
      // Include in-flight asynchronous writes (e.g. resolving a member before
      // live.join reserves a call). Polls and open SSE streams are idle.
      const guarded = Object.entries(routes).map(([path, handler]) => [path, async request => {
        if (phase === 'stopping') return deny(request.res, 503, 'stopping');
        if (request.method === 'GET') return handler(request);
        mutations++;
        try { return await handler(request); } finally { mutations--; }
      }]);
      return {...Object.fromEntries(guarded), '/api/discord':status, '/api/discord/stop':requestStop};
    },
  };
}
