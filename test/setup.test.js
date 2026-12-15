import test from 'node:test';
import assert from 'node:assert/strict';
import { copyFileSync, mkdtempSync, mkdirSync, writeFileSync, rmSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { loadConfig, loadTools, safeEnv } from '../setup/config.mjs';

test('Windows launchers handle a fresh checkout and start without a fixed quantization', {
  skip: process.platform !== 'win32',
}, t => {
  const root = mkdtempSync(join(tmpdir(), 'Kiku launcher test '));
  t.after(() => rmSync(root, {recursive: true, force: true}));
  for (const name of ['START.cmd', 'KIKU-CONTROL.cmd']) {
    copyFileSync(new URL('../' + name, import.meta.url), join(root, name));
  }
  const run = name => spawnSync('cmd.exe', ['/d', '/c', name], {
    cwd: root, input: '\r\n', encoding: 'utf8', windowsHide: true, timeout: 15000,
  });
  const bot = run('START.cmd');
  assert.equal(bot.status, 1);
  assert.match(bot.stdout, /INSTALL\.cmd/);
  const desktop = run('KIKU-CONTROL.cmd');
  assert.equal(desktop.status, 1);
  assert.match(desktop.stdout, /cargo build --locked --manifest-path control\/Cargo\.toml/);

  // Exercise the real batch entry point without loading a token or starting Discord.
  mkdirSync(join(root, 'setup'));
  writeFileSync(join(root, 'setup', 'tools.json'), '{}');
  writeFileSync(join(root, 'setup', 'start.ps1'), 'if ($args.Count) { exit 2 }\nWrite-Output "Launcher OK"\n');
  const started = run('START.cmd');
  assert.equal(started.status, 0, started.stderr);
  assert.match(started.stdout, /Launcher OK/);
});

const config='DISCORD_TOKEN=fixture.not.a.real.token\nDISCORD_GUILD_ID=123456789012345678\nDISCORD_OPERATOR_IDS=123456789012345679, 123456789012345680\n';
function fixture(t,content=config){const root=mkdtempSync(join(tmpdir(),'haru-config-test-'));t.after(()=>rmSync(root,{recursive:true,force:true}));mkdirSync(join(root,'setup'));writeFileSync(join(root,'setup','studio-host.mjs'),'');if(content!==null)writeFileSync(join(root,'.env'),content);return root;}
test('installer config: single .env supports BOM, quotes, spaces in paths and operator IDs',t=>{const root=fixture(t,'\uFEFF'+config+'HF_TOKEN="fixture-hf"\nBOT_ENTRY="my bot.mjs"\n');writeFileSync(join(root,'my bot.mjs'),'');const c=loadConfig(root);assert.equal(c.token,'fixture.not.a.real.token');assert.equal(c.hf,'fixture-hf');assert.equal(c.operators.length,2);assert.equal(c.entry,join(root,'my bot.mjs'));});
test('Rust gateway is limited to the bundled Discord host',t=>{
  const env=config+'KIKU_RUST_BOT=1\n';
  const root=fixture(t,env);
  assert.equal(loadConfig(root).cascadeOverrides.KIKU_RUST_BOT,'1');
  assert.equal(loadConfig(root,{local:true}).cascadeOverrides.KIKU_RUST_BOT,undefined);
  writeFileSync(join(root,'custom.mjs'),'');
  writeFileSync(join(root,'.env'),env+'BOT_ENTRY=custom.mjs\n');
  assert.equal(loadConfig(root).cascadeOverrides.KIKU_RUST_BOT,undefined);
});
test('installer config: default bundled host resolves without an entry setting',t=>{const root=fixture(t);assert.equal(loadConfig(root).entry,join(root,'setup','studio-host.mjs'));});
test('Discord options pass only the declared intent and local vision options to the host', t=>{
  const root=fixture(t,config+'KIKU_VISION_MODEL=demo\nKIKU_DISCORD_PRESENCES=1\nKIKU_DISCORD_CONTENT=0\nKIKU_VISION_URL=http://127.0.0.1:8089/v1/chat/completions\nKIKU_DISCORD_EXTRA=unused\n');
  const c=loadConfig(root);
  assert.deepEqual(Object.keys(c.discordOptions).sort(),['KIKU_DISCORD_CONTENT','KIKU_DISCORD_PRESENCES','KIKU_VISION_MODEL','KIKU_VISION_URL']);
  if(!process.env.KIKU_VISION_MODEL)assert.equal(c.discordOptions.KIKU_VISION_MODEL,'demo');
  if(process.env.KIKU_DISCORD_CONTENT===undefined)assert.throws(()=>loadConfig(fixture(t,config+'KIKU_DISCORD_CONTENT=maybe\n')),/KIKU_DISCORD_CONTENT/);
});
test('installer config: blank or missing token, bad server ID and bad operator ID rejected',t=>{const root=fixture(t,config.replace('fixture.not.a.real.token',''));assert.throws(()=>loadConfig(root),/DISCORD_TOKEN/);writeFileSync(join(root,'.env'),config.replace('123456789012345678','invalid'));assert.throws(()=>loadConfig(root),/DISCORD_GUILD_ID/);writeFileSync(join(root,'.env'),config.replace('123456789012345679','invalid'));assert.throws(()=>loadConfig(root),/DISCORD_OPERATOR_IDS/);});
test('installer config: missing env and missing bot entry fail early',t=>{const root=fixture(t,null);assert.throws(()=>loadConfig(root),/Missing .env/);writeFileSync(join(root,'.env'),config+'BOT_ENTRY=nope.mjs\n');assert.throws(()=>loadConfig(root),/BOT_ENTRY/);});
test('installer config: the continuation voice profile is optional and validated',t=>{
  assert.equal(loadConfig(fixture(t)).voiceEndpoint,'standard');
  assert.equal(loadConfig(fixture(t,config+'KIKU_VOICE_ENDPOINT=continuation\n')).voiceEndpoint,'continuation');
  assert.equal(loadConfig(fixture(t,config+'KIKU_VOICE_ENDPOINT=cohere\n')).voiceEndpoint,'cohere');
  const invalid=fixture(t,config+'KIKU_VOICE_ENDPOINT=unknown\n');
  assert.throws(()=>loadConfig(invalid),/KIKU_VOICE_ENDPOINT/);
});
test('installer config: the dialogue draft flag is off by default and opt-in',t=>{
  assert.equal(loadConfig(fixture(t)).voiceDialogDraft,'0');
  assert.equal(loadConfig(fixture(t,config+'KIKU_VOICE_DIALOG_DRAFT=1\n')).voiceDialogDraft,'1');
  assert.throws(()=>loadConfig(fixture(t,config+'KIKU_VOICE_DIALOG_DRAFT=unknown\n')),/KIKU_VOICE_DIALOG_DRAFT/);
});
test('installer config: multi-token prediction is opt-in and validated',t=>{
  assert.equal(loadConfig(fixture(t)).dialogMtp,'0');
  assert.equal(loadConfig(fixture(t,config+'KIKU_DIALOG_MTP=1\n')).dialogMtp,'1');
  assert.throws(()=>loadConfig(fixture(t,config+'KIKU_DIALOG_MTP=unknown\n')),/KIKU_DIALOG_MTP/);
});
test('installer config: clause playback is opt-in and validated',t=>{
  assert.equal(loadConfig(fixture(t)).voiceSentence,'sentence');
  assert.equal(loadConfig(fixture(t,config+'KIKU_VOICE_SENTENCE=clause\n')).voiceSentence,'clause');
  assert.throws(()=>loadConfig(fixture(t,config+'KIKU_VOICE_SENTENCE=unknown\n')),/KIKU_VOICE_SENTENCE/);
});
test('installer config: env text is never evaluated as shell code',t=>{const root=fixture(t,config+'HF_TOKEN="$(touch no-file)"\n');assert.equal(loadConfig(root).hf,'$(touch no-file)');});
test('installer config: child env strips unrelated secrets, tokens and injection variables',()=>{assert.deepEqual(safeEnv({Path:'path',SYSTEMROOT:'root',DISCORD_TOKEN:'secret',OPENAI_API_KEY:'secret',HF_TOKEN:'secret',NODE_OPTIONS:'--require malicious',PYTHONPATH:'malicious'}),{Path:'path',SYSTEMROOT:'root'});});
test('installer config: tool paths checked and UTF-8 BOM accepted',t=>{const root=fixture(t);assert.throws(()=>loadTools(root),/INSTALL/);const exe=join(root,'setup','studio-host.mjs');const tools={node:exe,python:exe,ffmpeg:exe,ffprobe:exe};writeFileSync(join(root,'setup','tools.json'),'\uFEFF'+JSON.stringify(tools));assert.deepEqual(loadTools(root),tools);rmSync(exe);assert.throws(()=>loadTools(root),/Missing node/);});

test('installer config: python is optional for the default GGUF backend',t=>{
  const root=fixture(t);
  const exe=join(root,'setup','studio-host.mjs');
  writeFileSync(exe,'');
  writeFileSync(join(root,'setup','tools.json'),JSON.stringify({node:exe,ffmpeg:exe,ffprobe:exe}));
  assert.deepEqual(loadTools(root),{node:exe,ffmpeg:exe,ffprobe:exe,python:''});
  writeFileSync(join(root,'setup','tools.json'),JSON.stringify({node:exe,python:join(root,'missing-python.exe'),ffmpeg:exe,ffprobe:exe}));
  assert.equal(loadTools(root).python,'');
});
