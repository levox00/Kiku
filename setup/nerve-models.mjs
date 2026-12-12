// Installer-only entry point. Starting Studio or switching models never invokes it.
import { parseEnv } from 'node:util';
import { existsSync, statSync, readFileSync } from 'node:fs';
import { statfs } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { ASR_MODELS } from '../src/models/asr-catalog.js';
import { NEMOTRON_ID } from '../src/nemotron.js';
import { TEXT_MODELS, DEFAULT_DIALOG_ID } from '../src/models/text-catalog.js';
import { VOXCPM2 } from '../src/models/voxcpm2-tts.js';
import { ModelManager } from '../src/models/manager.js';

export const nerveModels = Object.freeze([
  ASR_MODELS.find(m => m.id === NEMOTRON_ID),
  TEXT_MODELS.find(m => m.id === DEFAULT_DIALOG_ID),
  VOXCPM2,
]);

export function freshCascade(root, env = process.env) {
  const path = join(root, '.env');
  const config = existsSync(path) ? parseEnv(readFileSync(path, 'utf8').replace(/^\uFEFF/,'')) : {};
  if (['HARU_DIALOG_URL','HARU_ASR_MODEL','KIKU_SOV_OMNI_URL'].some(key => env[key]?.trim() || config[key]?.trim())) return false;
  const dir = join(root, 'data', 'companion-studio');
  // Do not turn an upgrade, an existing external endpoint or a duplex setup
  // into an unsolicited 10 GB download. Never change selection files here.
  const markers = ['tts-voices.json','asr-model.json','cascade-text-models.json',
    'model-state.json','control-settings.json','studio.sqlite'];
  return !markers.some(file => existsSync(join(dir, file))) && !existsSync(join(root,'setup','tools.json'));
}

export async function installNerve(manager, { log = console.log, signal, space = statfs } = {}) {
  let needed = 0;
  for (const model of nerveModels) {
    if (!model || !/^[a-f0-9]{40}$/.test(model.revision) || !model.files?.length)
      throw new Error('Missing pinned Nerve model manifest.');
    for (const file of model.files) {
      if (!Number.isSafeInteger(file.size) || file.size <= 0 || !/^[0-9a-f]{64}$/.test(file.sha256))
        throw new Error('Missing Nerve model file size or SHA-256 digest.');
      const path = join(manager.dirFor(model), file.name);
      if (!existsSync(path)) {
        const partial = existsSync(path + '.part') ? statSync(path + '.part').size : 0;
        needed += file.size - (partial < file.size ? partial : 0);
      }
    }
  }
  const disk = await space(manager.root);
  if (disk.bavail * disk.bsize < needed + 512 * 1024**2) throw new Error('Not enough disk space for the Nerve model files.');
  for (const model of nerveModels) {
    signal?.throwIfAborted();
    log('Preparing ' + model.label + ' from ' + model.repo + ' (' + model.license + ')');
    let last = -1;
    await manager.downloadFiles(model, { signal, onProgress(p) {
      const percent = Math.floor(100 * (p.percent || 0));
      if (percent > last) { last = percent; log(model.label + ' ' + percent + '%'); }
    }});
    if (!manager.installed(model)) throw new Error('Incomplete model files for ' + model.label);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const root = fileURLToPath(new URL('../', import.meta.url));
  if (process.argv[2] === '--fresh') {
    console.log(freshCascade(root) ? 'fresh' : 'existing');
  } else if (process.argv[2] === '--install') {
    const stop = new AbortController();
    process.once('SIGINT', () => stop.abort());
    await installNerve(new ModelManager({root}), {signal:stop.signal});
  } else throw new Error('Use --fresh to check setup or --install to download the three model filesets.');
}
