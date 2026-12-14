import {test} from 'node:test';
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {loadConfig, safeEnv} from '../setup/config.mjs';
import {studioDiscord} from '../setup/studio-discord.mjs';

const script = fileURLToPath(new URL('../setup/studio-discord.mjs', import.meta.url));
const token = 'fixture.not.a.real.token';
const guildId = '123456789012345678';
const me = {id:'123456789012345679', bot:true};
const save = {action:'save', token, guildId, autoStart:true};
const success = {ok:true, mode:'existing', hasToken:true, guildId, autoStart:true, custom:false};
const error = code => ({ok:false, error:code});
const base = 'https://discord.com/api/v10';

// Each request runs exclusively against synthetic files. All calls to the
// Discord API go through this injected mock, including error cases.
function fixture(t, original) {
  const root = mkdtempSync(join(tmpdir(), 'kiku-discord-'));
  t.after(() => rmSync(root, {recursive:true, force:true}));
  const path = join(root, '.env');
  if (original !== undefined) writeFileSync(path, original);
  const calls = [];
  const run = (request, ...responses) => studioDiscord(request, {
    root, fetchImpl:async (url, options) => {
      calls.push({url, options});
      const item = responses.shift();
      if (typeof item === 'function') return item();
      if (item === undefined) throw new Error('Unexpected request');
      return item instanceof Response ? item : Response.json(item);
    },
  });
  const cli = input => {
    const result = spawnSync(process.execPath, [script], {
      input, cwd:root, env:safeEnv(), encoding:'utf8', windowsHide:true, timeout:5000,
    });
    assert.equal(result.status, 0);
    assert.equal(result.stderr, '');
    assert.equal(result.stdout.includes(token), false);
    return JSON.parse(result.stdout);
  };
  return {root, path, calls, run, cli, read:() => readFileSync(path, 'utf8')};
}

test('CLI only accepts stdin JSON and inspects a missing or existing .env without exposing secrets', async t => {
  const f = fixture(t);
  const inspect = '{"action":"inspect"}';
  assert.deepEqual(f.cli(inspect), {...success, mode:'missing', hasToken:false, guildId:''});
  assert.equal(existsSync(f.path), false);
  writeFileSync(f.path, '\uFEFFDISCORD_TOKEN="' + token + '"\r\nDISCORD_GUILD_ID=' + token +
    '\r\nKIKU_DISCORD_AUTOSTART=0\r\nBOT_ENTRY="my other bot.mjs"\r\n');
  assert.deepEqual(f.cli(inspect), {...success, guildId:'', autoStart:false, custom:true});
  assert.deepEqual(f.cli('{"action":"auto","autoStart":true}'), {...success, guildId:'', custom:true});
  assert.deepEqual(f.cli('{"token":"' + token), error('invalid-request'));
  assert.deepEqual(f.cli(token.repeat(800)), error('invalid-request'));
  writeFileSync(f.path, 'BOT_ENTRY=setup/../setup/studio-host.mjs\nDISCORD_TOKEN=YOUR_DISCORD_TOKEN\n');
  assert.deepEqual(await f.run({action:'inspect'}), {...success, guildId:'', hasToken:false});
  assert.equal(f.calls.length, 0);
});

test('auto only changes this preference, preserving mixed newlines, comments and quoted multiline settings', async t => {
  const original = '\uFEFF# comment\r\nNOTES="begin\nKIKU_DISCORD_AUTOSTART=1\nend"\n' +
    'DISCORD_TOKEN=\r\nexport KIKU_DISCORD_AUTOSTART = \'1\'  # keep\r\nHF_TOKEN="a # b"';
  const f = fixture(t, original);
  assert.deepEqual(await f.run({action:'auto',autoStart:false}), {...success, hasToken:false, guildId:'', autoStart:false});
  assert.equal(f.read(), original.replace("'1'  # keep", "'0'  # keep"));
  const fresh = fixture(t);
  assert.deepEqual(await fresh.run({action:'auto',autoStart:false}), {...success, hasToken:false, guildId:'', autoStart:false});
  assert.equal(fresh.read().trim(), 'KIKU_DISCORD_AUTOSTART=0');
  assert.equal(f.calls.length + fresh.calls.length, 0);
});

test('first save validates the bot and selected guild with bounded non-redirecting Discord calls, then creates .env from the template', async t => {
  const f = fixture(t);
  const template = '\uFEFF# Kiku · Beispiel\r\nDISCORD_TOKEN=\r\nDISCORD_GUILD_ID="" # server\r\nDISCORD_OPERATOR_IDS=\r\n';
  writeFileSync(f.path + '.example', template);
  assert.deepEqual(await f.run(save, me, {id:guildId}), success);
  assert.deepEqual(f.calls.map(c => c.url), [base + '/users/@me', base + '/guilds/' + guildId]);
  for (const {options} of f.calls) {
    assert.equal(options.headers.Authorization, 'Bot ' + token);
    assert.match(options.headers['User-Agent'], /^DiscordBot /);
    assert.equal(options.redirect, 'error');
    assert.equal(options.credentials, 'omit');
    assert.ok(options.signal instanceof AbortSignal);
  }
  assert.equal(f.calls[0].options.signal, f.calls[1].options.signal);
  assert.equal(f.read(), template.replace('DISCORD_TOKEN=', 'DISCORD_TOKEN=' + token).replace('""', '"' + guildId + '"') +
    'KIKU_DISCORD_AUTOSTART=1\r\n');
  assert.equal(readFileSync(f.path + '.example', 'utf8'), template);
  assert.deepEqual(readdirSync(f.root).sort(), ['.env', '.env.example']);
  mkdirSync(join(f.root,'setup'));
  writeFileSync(join(f.root,'setup','studio-host.mjs'), '');
  const config = loadConfig(f.root);
  assert.equal(config.token, token);
  assert.equal(config.guild, guildId);
});

test('the bundled template’s bare empty token and guild fields work on first save', async t => {
  const f = fixture(t);
  const template = readFileSync(new URL('../.env.example', import.meta.url), 'utf8');
  assert.match(template, /^DISCORD_TOKEN=\r?\n/m);
  assert.match(template, /^DISCORD_GUILD_ID=\r?\n/m);
  writeFileSync(f.path + '.example', template);
  assert.deepEqual(await f.run({...save, guildId:''}, me, [{id:guildId}]), success);
  const result = f.read();
  assert.match(result, /^DISCORD_TOKEN=fixture\.not\.a\.real\.token\r?\n/m);
  assert.match(result, /^DISCORD_GUILD_ID=123456789012345678\r?\n/m);
  assert.match(result, /^KIKU_DISCORD_AUTOSTART=1$/m);
  const unrelated = text => text.replace(/^(?:DISCORD_TOKEN|DISCORD_GUILD_ID|KIKU_DISCORD_AUTOSTART)=[^\r\n]*\r?\n?/gm, '');
  assert.equal(unrelated(result), unrelated(template));
});

test('an empty token reuses the saved token and an omitted guild discovers the only membership', async t => {
  const original = 'DISCORD_TOKEN = "' + token + '" # saved\n# DISCORD_GUILD_ID=old\nBOT_ENTRY=custom.mjs';
  const f = fixture(t, original);
  assert.deepEqual(await f.run({action:'save',token:'',autoStart:false}, me, [{id:guildId}]),
    {...success, custom:true, autoStart:false});
  assert.equal(f.calls[1].url, base + '/users/@me/guilds?limit=2');
  assert.equal(f.calls[1].options.headers.Authorization, 'Bot ' + token);
  assert.equal(f.read(), original + '\nDISCORD_GUILD_ID=' + guildId + '\nKIKU_DISCORD_AUTOSTART=0');
});

test('replacing a token updates active assignments while preserving commented and embedded examples', async t => {
  const original = '\uFEFF# DISCORD_TOKEN=example\r\nDISCORD_TOKEN=old.ignored.fixture\r\n' +
    'NOTES="example\r\nDISCORD_TOKEN=example\r\nend"\r\n' +
    '  export DISCORD_TOKEN = \'old.active.fixture\'    # Keep this comment\r\n' +
    'DISCORD_GUILD_ID=' + me.id + '\r\nKIKU_DISCORD_AUTOSTART=0';
  const f = fixture(t, original);
  assert.deepEqual(await f.run(save, me, {id:guildId}), success);
  assert.equal(f.read(), original.replace('old.ignored.fixture', token).replace('old.active.fixture', token)
    .replace(me.id, guildId).replace('AUTOSTART=0', 'AUTOSTART=1'));
  assert.equal(f.calls[0].options.headers.Authorization, 'Bot ' + token);
  assert.deepEqual(await f.run({action:'inspect'}), success);
});

test('resolve changes only a missing guild and stays offline for a selected server or disabled auto-start', async t => {
  const original = 'DISCORD_TOKEN=' + token + '\nDISCORD_GUILD_ID= # remembered\n';
  const f = fixture(t, original);
  assert.deepEqual(await f.run({action:'resolve'}, me, [{id:guildId}]), success);
  assert.equal(f.read(), original.replace('= #', '= ' + guildId + ' #'));
  assert.deepEqual(await f.run({action:'resolve'}), success);
  assert.equal(f.calls.length, 2);
  const off = fixture(t, original + 'KIKU_DISCORD_AUTOSTART=0\n');
  assert.deepEqual(await off.run({action:'resolve'}), {...success, guildId:'', autoStart:false});
  assert.equal(off.calls.length, 0);
});

test('malformed input and attempts to add dotenv keys or control characters never reach Discord', async t => {
  const f = fixture(t);
  for (const request of [null, [], {action:'constructor'}, {action:'save'}, {...save, autoStart:1}, {...save, token:null},
    {...save, guildId:1}, {action:'auto', autoStart:false, token}, {action:'resolve', token}]) {
    assert.deepEqual(await f.run(request), error('invalid-request'));
  }
  assert.deepEqual(await f.run({...save,token:''}), error('missing-token'));
  for (const value of ['short', 'YOUR_DISCORD_TOKEN', 'Bot ' + token, token + '\n', token + '\r\nBOT_ENTRY=x',
    token + '\0', token + '#', token + '"', token + '\u202E', 'a'.repeat(513)]) {
    assert.deepEqual(await f.run({...save, token:value}), error('invalid-token'));
  }
  for (const id of ['10', '18446744073709551616', token, guildId + '\nKIKU_DISCORD_AUTOSTART=0']) {
    assert.deepEqual(await f.run({...save, guildId:id}), error('invalid-guild'));
  }
  assert.equal(f.calls.length, 0);
  assert.equal(existsSync(f.path), false);
});

test('Discord errors are redacted and ambiguous membership never overwrites the local file', async t => {
  const original = '# unchanged\nDISCORD_TOKEN=' + token + '\n';
  const f = fixture(t, original);
  const http = status => new Response(token, {status});
  for (const [request, responses, code] of [
    [save, [http(401)], 'invalid-token'],
    [save, [{...me,bot:false}], 'invalid-token'],
    [save, [me,http(403)], 'guild-unavailable'],
    [save, [me,http(404)], 'guild-unavailable'],
    [save, [me,{id:me.id}], 'guild-unavailable'],
    [save, [http(429)], 'rate-limited'],
    [save, [http(503)], 'discord-unavailable'],
    [save, [http(302)], 'discord-unavailable'],
    [save, [http(200)], 'discord-unavailable'],
    [save, [() => { throw new Error(token); }], 'discord-unavailable'],
    [{...save,guildId:''}, [me,[]], 'no-guilds'],
    [{action:'resolve'}, [me,[{id:guildId},{id:me.id}]], 'multiple-guilds'],
    [{action:'resolve'}, [me,[{id:token}]], 'discord-unavailable'],
  ]) {
    assert.deepEqual(await f.run(request, ...responses), error(code));
    assert.equal(f.read(), original);
  }
});

test('concurrent edits, existing locks and invalid files are never clobbered', async t => {
  const f = fixture(t, '# initial');
  assert.deepEqual(await f.run(save, me, () => {
    writeFileSync(f.path, '# concurrent edit');
    return Response.json({id:guildId});
  }), error('config-changed'));
  assert.equal(f.read(), '# concurrent edit');
  assert.deepEqual(readdirSync(f.root), ['.env']);
  const created = fixture(t);
  assert.deepEqual(await created.run(save, me, () => {
    writeFileSync(created.path, '# created elsewhere');
    return Response.json({id:guildId});
  }), error('config-changed'));
  assert.equal(created.read(), '# created elsewhere');
  assert.deepEqual(readdirSync(created.root), ['.env']);
  writeFileSync(f.path + '.kiku.tmp', 'other writer');
  assert.deepEqual(await f.run({action:'auto',autoStart:false}), error('config-changed'));
  assert.equal(readFileSync(f.path + '.kiku.tmp','utf8'), 'other writer');
  assert.equal(f.read(), '# concurrent edit');
  const directory = fixture(t);
  mkdirSync(directory.path);
  assert.deepEqual(await directory.run({action:'inspect'}), error('config-error'));
  const broken = fixture(t, Buffer.from([255,254,0,1]));
  assert.deepEqual(await broken.run({action:'auto',autoStart:false}), error('config-error'));
  assert.deepEqual(readFileSync(broken.path), Buffer.from([255,254,0,1]));
});

test('speech key CLI preserves Discord settings and never returns a credential', t => {
  const prefix = '\uFEFFDISCORD_TOKEN="'+token+'"\r\n# comment\r\n';
  const suffix = '" # keep\r\nKIKU_ELEVENLABS_API_KEY=other\r\n';
  const f = fixture(t,prefix+'export KIKU_FISH_API_KEY="old'+suffix);
  const provider = 'api-fish';
  const inspect = saved => ({ok:true,providers:{
    [provider]:{saved,managed:false},'api-elevenlabs':{saved:true,managed:false},'api-openrouter':{saved:false,managed:false},
  }});
  assert.deepEqual(f.cli('{"action":"api-keys"}'),inspect(true));
  assert.deepEqual(f.cli(JSON.stringify({action:'save-api-key',provider,value:'sample_+/-='})),inspect(true));
  assert.equal(f.read(),prefix+'export KIKU_FISH_API_KEY="sample_+/-='+suffix);
  assert.deepEqual(f.cli(JSON.stringify({action:'remove-api-key',provider})),inspect(false));
  assert.equal(f.read(),prefix+'export KIKU_FISH_API_KEY="'+suffix);
});

test('speech keys reject unexpected fields, invalid values, managed keys and concurrent writes',async t=>{
  const original = 'DISCORD_TOKEN='+token;
  const f = fixture(t,original);
  const write = {action:'save-api-key',provider:'api-elevenlabs',value:'fixture'};
  const run = (request,environment={}) => studioDiscord(request,{root:f.root,environment});
  for (const value of ['',42,'new\nDISCORD_TOKEN=other','abc#def','a'.repeat(2049)])
    assert.deepEqual(await run({...write,value}),error('invalid-key'));
  for (const provider of ['__proto__','DISCORD_TOKEN','api-fake',['api-fish']])
    assert.deepEqual(await run({...write,provider}),error('invalid-request'));
  assert.deepEqual(await run({...write,path:'custom'}),error('invalid-request'));
  assert.deepEqual(await run({...write,action:'remove-api-key'}),error('invalid-request'));
  const external = {KIKU_ELEVENLABS_API_KEY:'managed-value'};
  assert.deepEqual((await run({action:'api-keys'},external)).providers[write.provider],{saved:false,managed:true});
  assert.deepEqual(await run(write,external),error('managed-key'));
  writeFileSync(f.path+'.kiku.tmp','busy');
  assert.deepEqual(await run(write),error('config-changed'));
  assert.equal(f.read(),original);
});
