import {test} from 'node:test';
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {safeEnv} from '../setup/config.mjs';

const windows = process.platform === 'win32';
const session = 'abcd'.repeat(8);
const isolated = "if (process.env.KIKU_STUDIO_SESSION || process.env.KIKU_STUDIO_PARENT) process.exit(90);";

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), 'Kiku start test '));
  t.after(() => rmSync(root, {recursive:true, force:true, maxRetries:10}));
  const setup = join(root, 'setup');
  mkdirSync(setup);
  copyFileSync(new URL('../setup/start.ps1', import.meta.url), join(setup, 'start.ps1'));
  const source = readFileSync(join(setup,'start.ps1'), 'utf8');
  // Fail the checksum locally if a fixture is ever missed. No download.
  mkdirSync(join(root,'vendor'));
  const archive = source.match(/\$archive = Join-Path \$root 'vendor\\(speech-[\w.-]+\.zip)'/)[1];
  writeFileSync(join(root,'vendor',archive), '');
  const tools = () => writeFileSync(join(setup, 'tools.json'), JSON.stringify({
    node:process.execPath, ffmpeg:process.execPath, ffprobe:process.execPath,
  }));
  const run = (managed, status) => {
    const result = spawnSync('powershell.exe', ['-NoProfile','-NonInteractive','-ExecutionPolicy','Bypass','-File','setup/start.ps1'], {
      cwd:root, windowsHide:true, encoding:'utf8', timeout:15000,
      env:{...safeEnv(), ...(managed && {KIKU_STUDIO_SESSION:session, KIKU_STUDIO_PARENT:String(process.pid)})},
    });
    assert.ok(!(result.stdout + result.stderr).includes(session));
    assert.equal(result.status, status, result.stdout + result.stderr);
    return {output:result.stdout, stages:Array.from(result.stdout.matchAll(/^KIKU_STUDIO_STATUS=([a-z]+)$/gm), m => m[1])};
  };
  return {root, setup, tools, run, source};
}

test('managed Windows startup distinguishes missing tools and invalid configuration', {skip:!windows}, t => {
  const f = fixture(t);
  assert.deepEqual(f.run(true, 1).stages, ['tools','failedtools']);
  f.tools();
  writeFileSync(join(f.setup,'config.mjs'), 'export function loadConfig() { process.exit(1); }');
  assert.deepEqual(f.run(true, 1).stages, ['tools','config','failedconfig']);
});

test('Windows startup confines Studio credentials to launch and preserves standalone output', {
  skip:!windows || !existsSync(join(process.env.SystemRoot, 'System32', 'vulkan-1.dll')),
}, t => {
  const f = fixture(t);
  f.tools();
  const vendor = join(f.root, 'vendor', f.source.match(/\$vendor = Join-Path \$root 'vendor\\(speech\.cpp-[\d.]+)'/)[1]);
  mkdirSync(vendor);
  writeFileSync(join(vendor,'.archive-verified'), f.source.match(/\$hash = '([a-f0-9]{64})'/)[1]);
  copyFileSync(process.execPath, join(vendor,'speech.exe'));
  writeFileSync(join(f.setup,'config.mjs'), 'export function loadConfig() { ' + isolated + ' }');
  writeFileSync(join(f.root,'devices'), isolated + `
    if (process.argv[2] !== '--json' || process.env.SPEECH_NO_UPDATE_CHECK !== '1') process.exit(91);
    console.log(JSON.stringify({devices:[{kind:'gpu',name:'VulkanMock',description:'Synthetic'}]}));`);
  writeFileSync(join(f.setup,'launch.mjs'), `
    if (process.env.HARU_MODEL_DEVICE !== 'VulkanMock' || !process.env.HARU_SPEECH_EXE.endsWith('speech.exe')) process.exit(92);
    const {KIKU_STUDIO_SESSION:key, KIKU_STUDIO_PARENT:parent} = process.env;
    console.log('launcher sample');
    if (key === '${session}' && parent === '${process.pid}') console.log('KIKU_STUDIO_STATUS=ready');
    else if (key || parent) process.exit(93);`);
  const standalone = f.run(false, 0);
  assert.deepEqual(standalone.stages, []);
  assert.match(standalone.output, /launcher sample/);
  const managed = f.run(true, 0);
  assert.deepEqual(managed.stages, ['tools','config','runtime','gpu','starting','ready']);
  assert.doesNotMatch(managed.output, /launcher sample/);
});
