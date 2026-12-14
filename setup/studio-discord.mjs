import { closeSync, fsyncSync, lstatSync, openSync, readFileSync, renameSync, unlinkSync, writeFileSync } from 'node:fs';
import { speechKeyNames } from '../src/models/api-tts.js';
import { EOL } from 'node:os';
import { relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { isDeepStrictEqual, parseEnv } from 'node:util';

// Only these local error codes may cross the desktop bridge. In particular,
// never serialize an exception, request, Discord response or dotenv object.
class SetupError extends Error {}
const fail = code => { throw new SetupError(code); };
const invalid = {ok:false, error:'invalid-request'};
const decode = bytes => new TextDecoder('utf-8', {fatal:true, ignoreBOM:true}).decode(bytes);
const validId = id => typeof id === 'string' && /^[1-9]\d{16,19}$/.test(id) && BigInt(id) <= 0xffffffffffffffffn;
const validToken = value => typeof value === 'string' && /^[A-Za-z0-9._-]{16,512}$/.test(value) && !value.includes('YOUR_');
const parse = text => parseEnv(text.replace(/^\uFEFF/, ''));

function inspect(root, text) {
  const env = parse(text ?? '');
  const host = resolve(root, 'setup/studio-host.mjs');
  const entry = resolve(root, env.BOT_ENTRY?.trim() || host);
  return {
    ok:true, hasToken:validToken(env.DISCORD_TOKEN),
    guildId:validId(env.DISCORD_GUILD_ID) ? env.DISCORD_GUILD_ID : '',
    autoStart:env.KIKU_DISCORD_AUTOSTART?.trim() !== '0',
    custom:relative(host, entry) !== '', mode:text === null ? 'missing' : 'existing',
  };
}

function read(path) {
  const info = lstatSync(path, {throwIfNoEntry:false});
  if (!info) return null;
  if (!info.isFile() || info.nlink !== 1) fail('config-error');
  const text = decode(readFileSync(path));
  if (text.includes('\0')) fail('config-error');
  return text;
}

function update(text, values) {
  const bom = text.startsWith('\uFEFF') ? '\uFEFF' : '';
  const body = text.slice(bom.length);
  const eol = body.match(/\r?\n/)?.[0] ?? EOL;
  const missing = new Set(Object.keys(values));
  // Match complete assignments, including quoted multiline values, so a line
  // inside another value cannot be confused with a setting. Preserve comments,
  // export prefixes, whitespace, quote style, mixed line endings and the BOM.
  const assignment = /^([ \t]*(?:export[ \t]+)?([^\s=#]+)[ \t]*=[ \t]*)("[^"]*"|'[^']*'|`[^`]*`|[^#\r\n]*?)([ \t]*(?:#[^\r\n]*)?)(?=\r?$)/gm;
  let next = body.replace(assignment, (line, prefix, key, value, suffix) => {
    if (!Object.hasOwn(values, key)) return line;
    missing.delete(key);
    const quote = /^["'`]/.test(value) ? value[0] : '';
    if (quote && (value.length < 2 || !value.endsWith(quote))) fail('config-error');
    const gap = !value && suffix.startsWith('#') ? ' ' : '';
    return prefix + quote + values[key] + quote + gap + suffix;
  });
  if (missing.size) {
    const terminated = body.endsWith('\n');
    if (body && !terminated) next += eol;
    next += [...missing].map(key => key + '=' + values[key]).join(eol);
    if (!body || terminated) next += eol;
  }
  // The launcher uses the same Node parser. Refuse ambiguous edits instead
  // of silently changing any unrelated value or storing an unusable token.
  if (!isDeepStrictEqual(parseEnv(next), {...parseEnv(body), ...values})) fail('config-error');
  return bom + next;
}

function commit(path, original, next) {
  // The exclusive sibling doubles as a lock for concurrent desktop writers.
  // Re-read after the network round trip to detect edits made in another app.
  const temp = path + '.kiku.tmp';
  let fd;
  try { fd = openSync(temp, 'wx', 0o600); }
  catch (error) { if (error.code === 'EEXIST') fail('config-changed'); throw error; }
  let renamed = false;
  try {
    writeFileSync(fd, next);
    fsyncSync(fd);
    closeSync(fd);
    fd = undefined;
    if (read(path) !== original) fail('config-changed');
    renameSync(temp, path);
    renamed = true;
  } finally {
    if (fd !== undefined) closeSync(fd);
    if (!renamed) unlinkSync(temp);
  }
}

async function verify(token, guildId, fetchImpl) {
  const signal = AbortSignal.timeout(10000);
  async function get(path) {
    try {
      const response = await fetchImpl('https://discord.com/api/v10' + path, {
        signal, redirect:'error', credentials:'omit',
        headers:{Authorization:'Bot ' + token, 'User-Agent':'DiscordBot (https://github.com/levox00/Kiku, 1.0)'},
      });
      if (response.status !== 200 || response.redirected) {
        await response.body?.cancel();
        if (response.status === 401) fail('invalid-token');
        if (response.status === 429) fail('rate-limited');
        if (guildId && path.startsWith('/guilds/') && [403,404].includes(response.status)) fail('guild-unavailable');
        fail('discord-unavailable');
      }
      return await response.json();
    } catch (error) {
      if (error instanceof SetupError) throw error;
      fail('discord-unavailable');
    }
  }
  const me = await get('/users/@me');
  if (!validId(me?.id)) fail('discord-unavailable');
  if (me.bot !== true) fail('invalid-token');
  if (guildId) {
    const guild = await get('/guilds/' + guildId);
    if (guild?.id !== guildId || guild.unavailable) fail('guild-unavailable');
    return guildId;
  }
  const guilds = await get('/users/@me/guilds?limit=2');
  if (!Array.isArray(guilds) || !guilds.every(g => validId(g?.id))) fail('discord-unavailable');
  if (!guilds.length) fail('no-guilds');
  if (guilds.length > 1) fail('multiple-guilds');
  return guilds[0].id;
}

// The host reloads one local credential. Never take a key or filename from
// the HTTP bridge, or include parsed dotenv data in a desktop response.
export function reloadSpeechKey(voices, id, root = process.cwd()) {
  if (!Object.hasOwn(speechKeyNames, id)) fail('invalid-request');
  const env = parse(read(resolve(root, '.env')) ?? '');
  voices.replaceApiKey(id, env[speechKeyNames[id]]?.trim() || '');
}

function apiKeys(request, path, original, environment) {
  const {action, provider, value} = request;
  if (action !== 'api-keys') {
    if (typeof provider !== 'string' || !Object.hasOwn(speechKeyNames, provider)) return invalid;
    const name = speechKeyNames[provider];
    if (environment[name] !== undefined) fail('managed-key');
    if (action === 'save-api-key' &&
        (typeof value !== 'string' || !/^[a-zA-Z0-9._~+\/=-]{1,2048}$/.test(value))) fail('invalid-key');
    const template = original ?? read(path + '.example') ?? '';
    const next = update(template, {[name]:action === 'remove-api-key' ? '' : value});
    if (next !== original) commit(path, original, next);
    else if (read(path) !== original) fail('config-changed');
    original = next;
  }
  const env = parse(original ?? '');
  return {ok:true, providers:Object.fromEntries(Object.entries(speechKeyNames).map(([id,name]) =>
    [id, {managed:environment[name] !== undefined, saved:!!env[name]?.trim()}]))};
}

const fields = {'api-keys':[], 'save-api-key':['provider','value'], 'remove-api-key':['provider'], inspect:[], resolve:[], auto:['autoStart'], save:['autoStart','token','guildId']};

export async function studioDiscord(request, {root = process.cwd(), fetchImpl = globalThis.fetch, environment = process.env} = {}) {
  try {
    const action = request?.action;
    if (typeof action !== 'string' || !Object.hasOwn(fields, action) ||
        Object.keys(request).some(k => k !== 'action' && !fields[action].includes(k)) ||
        (fields[action].includes('autoStart') && typeof request.autoStart !== 'boolean') ||
        (action === 'save' && (typeof request.token !== 'string' || (request.guildId !== undefined && typeof request.guildId !== 'string')))) return invalid;
    const path = resolve(root, '.env');
    const original = read(path);
    if (['api-keys','save-api-key','remove-api-key'].includes(action)) {
      return apiKeys(request, path, original, environment);
    }
    const status = inspect(root, original);
    if (action === 'inspect' || (action === 'resolve' && (!status.autoStart || status.guildId))) return status;
    const changes = {};
    if (action !== 'auto') {
      const env = parse(original ?? '');
      const token = request.token || env.DISCORD_TOKEN;
      if (!token) fail('missing-token');
      if (!validToken(token)) fail('invalid-token');
      const guildId = request.guildId ?? '';
      if (guildId && !validId(guildId)) fail('invalid-guild');
      if (request.token) changes.DISCORD_TOKEN = token;
      changes.DISCORD_GUILD_ID = await verify(token, guildId, fetchImpl);
    }
    if (action !== 'resolve') changes.KIKU_DISCORD_AUTOSTART = request.autoStart ? '1' : '0';
    const template = original ?? read(path + '.example') ?? '';
    const next = update(template, changes);
    if (next !== original) commit(path, original, next);
    else if (read(path) !== original) fail('config-changed');
    return inspect(root, next);
  } catch (error) {
    return {ok:false, error:error instanceof SetupError ? error.message : 'config-error'};
  }
}

async function main() {
  if (process.argv.length !== 2) return invalid;
  try {
    const chunks = [];
    let length = 0;
    for await (const chunk of process.stdin) {
      length += chunk.length;
      if (length > 16384) return invalid;
      chunks.push(chunk);
    }
    return await studioDiscord(JSON.parse(decode(Buffer.concat(chunks))));
  } catch { return invalid; }
}

if (process.argv[1] && !relative(fileURLToPath(import.meta.url), resolve(process.argv[1]))) {
  process.stdout.on('error', () => { process.exitCode = 1; });
  process.stdout.write(JSON.stringify(await main()) + '\n');
}
