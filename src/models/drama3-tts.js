// Local inference is independent of the hosted Fish Audio API.
// The manifest contains only the assets read by the worker and the upstream license.
import {existsSync, readFileSync, statSync} from 'node:fs';
import {delimiter, isAbsolute, join} from 'node:path';
import {homedir} from 'node:os';
import {safeChildEnv} from '../safe-child-env.js';

export const DRAMA3 = {
  id:'tts-drama-3', voiceId:'drama-3', label:'Fish Audio Drama 3 · Local',
  role:'tts', component:true, backend:'drama-3', repo:'fishaudio/drama-3',
  revision:'78e5ab79e49aa9a25abe8799eff2c4d73a1c3216', dir:'tts/drama-3',
  quantization:'FP8 + BF16', languages:['en','de'], pipelines:['cascade'],
  license:'Fish Audio Community License 1.0', vramEstimateMb:9216, manualSelection:true,
  capabilities:{tts:true,voiceCloning:false,voiceDesign:false,streaming:false},
  support:{status:'experimental',reason:'Local CUDA · 40 layers · slower than real time. Allow about 9 GiB free VRAM. See VOICE-MODELS.md for Fish Speech setup.'},
  files:[
    {name:'LICENSE',size:19685,sha256:'733a32442087acbda12ecafe8e71eb8ee5890c89b50ce7ac4ea3777faa3c823e'},
    {name:'codec.pth',size:1871099728,sha256:'74fc41c5a7151c6f350af8bd7e5d6e3accfcc7f3dfbfac23afd35af07052bb2f'},
    {name:'config.json',size:5534,sha256:'aea53f0f2b9a15023fc0f8eb0f42360663671c99814037bada6867d508010111'},
    {name:'model-00001-of-00015.safetensors',size:2862881576,sha256:'a1b7af15210d2eda2d75a2cf976295f80e345855b745b109aa3ce49d26a44497'},
    {name:'model-00002-of-00015.safetensors',size:2628610248,sha256:'a95e113c6f32f8fcb23ecb618cd4384fad6358f3c0ac31cfbf352daf5370db94'},
    {name:'model-00003-of-00015.safetensors',size:2628610224,sha256:'a34d0952d6369f5c73e6ae06138ef96bc6a3af9bb259c4e41425a33706cf5b68'},
    {name:'model-00004-of-00015.safetensors',size:2628611792,sha256:'13ac368d87441a18752e424e485b711a115ea1084e3a18ab13276e73eedef8b4'},
    {name:'model-00005-of-00015.safetensors',size:2641525264,sha256:'c432fa0dac97471f0d625bc67eb94fe084ca2e5ecd8865f457b751479b50e363'},
    {name:'model-00006-of-00015.safetensors',size:2628614896,sha256:'661a31433747fa9d029632a61350ea9eb105bf7276d013ff0901b6a939fb2dcb'},
    {name:'model-00007-of-00015.safetensors',size:2628614880,sha256:'4a7574b5c238f424b37aa945a736da1994a26bd38b86bf3ec4abf524c0969cc8'},
    {name:'model-00008-of-00015.safetensors',size:2628614888,sha256:'7fac6d1e899939eb03c9cf28a33b0bfd9c7a599298662f26d9a59d64c96d007f'},
    {name:'model-00009-of-00015.safetensors',size:2641525264,sha256:'fcf1313744ea5978e363b2bb49c3b66748d886d79f3ec102f4346a462385de4b'},
    {name:'model-00010-of-00015.safetensors',size:2628614896,sha256:'6db3f7cd9d49806ae4f17b6f6d17a0c8dd9686aee57728da1b50ec0c6139a629'},
    {name:'model-00011-of-00015.safetensors',size:2628614880,sha256:'a9027ef4db30bb1875bd2bc93b80bae785c5943807efe63bf09834b66e49fc16'},
    {name:'model-00012-of-00015.safetensors',size:2628614888,sha256:'c16fea955e973010064ff7bc907a6fa67821956e0de23f74807c31fb48339f3a'},
    {name:'model-00013-of-00015.safetensors',size:2641525264,sha256:'64861c8e1ee13a0cbb5ec9431f402cee33edcbcbc744ff63091fe3a997f0da19'},
    {name:'model-00014-of-00015.safetensors',size:3749111392,sha256:'ba5319475a6258984143b69af8380f166df8179af90378f2f4e02694cad87baf'},
    {name:'model-00015-of-00015.safetensors',size:1409461016,sha256:'1e2ddf01c1be73fb19f3022c28e90d24e730c1bc759e5de78083afb39aab3fb7'},
    {name:'tokenizer.json',size:20791070,sha256:'0e9b9db76b2f0389b04b6ef057a2ac3b89100b7e96f2dd7034d19580a09654d6'},
  ],
};

export const DRAMA3_CONFIG = 'drama3-local.json';

export function dramaRuntime(root, dataDir) {
  let profile;
  try { profile = JSON.parse(readFileSync(join(dataDir, DRAMA3_CONFIG), 'utf8')); } catch {}
  const valid = value => typeof value === 'string' && isAbsolute(value);
  const defaults = join(root, 'models', DRAMA3.dir);
  const script = join(root, 'setup', 'drama3_worker.py');
  const weights = valid(profile?.weights) ? profile.weights : defaults;
  const python = profile?.python;
  const paths = profile?.paths;
  function runtimeReady() {
    return profile?.revision === DRAMA3.revision && valid(python) && existsSync(python) &&
      existsSync(script) && Array.isArray(paths) && paths.every(p=>valid(p) && existsSync(p)) &&
      paths.some(p=>existsSync(join(p,'fish_speech','models','text2semantic','fish_omni','generate.py')));
  }
  function installed() {
    return DRAMA3.files.every(f=>{
      try { const s = statSync(join(weights, f.name)); return s.isFile() && s.size === f.size; }
      catch { return false; }
    });
  }
  function issue() {
    if (!installed()) return weights === defaults ? 'Download the local Drama 3 files in Models.' :
      'Check the external Drama 3 files or reconfigure the weights directory. See VOICE-MODELS.md.';
    return runtimeReady() ? '' : 'Configure the Fish Speech CUDA runtime with setup/configure-drama3.mjs. See VOICE-MODELS.md.';
  }
  function view() {
    return {id:DRAMA3.voiceId, label:DRAMA3.label, detail:'CUDA · 40 layers · FP8 + BF16',
      languages:DRAMA3.languages, reference:false, prompt:false, downloadId:DRAMA3.id,
      installed:installed(), runtimeReady:runtimeReady()};
  }
  return {installed, runtimeReady, issue, view, weights, python, script, paths, external:weights!==defaults};
}

export function dramaEnv(paths) {
  const env = {...safeChildEnv(), PYTHONPATH:paths.join(delimiter), PYTHONIOENCODING:'utf-8',
    PYTHONNOUSERSITE:'1', HF_HUB_OFFLINE:'1', FISH_DRAMA3_CUDA_GRAPH:'0', OMP_NUM_THREADS:'4'};
  // An empty inherited variable disables Triton's default cache on Windows.
  env.TRITON_HOME ||= join(env.LOCALAPPDATA || homedir(), 'Kiku', 'Drama3');
  env.TRITON_CACHE_DIR ||= join(env.TRITON_HOME, 'cache');
  // triton-windows may include its own toolchain in a separate package directory.
  for (const dir of paths) {
    const cc = join(dir,'triton','runtime','tcc','tcc.exe');
    const cuda = join(dir,'triton','backends','nvidia');
    if (existsSync(cc) && existsSync(cuda)) {
      env.CC = cc;
      env.CUDA_PATH = cuda;
      break;
    }
  }
  return env;
}
